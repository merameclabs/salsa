//! What the remote takes: a file the person offers, read from their page as fast as the remote
//! takes it.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use salsa_ipc::{FILE_PIECE, FILE_WINDOW, FromAdapter, OfferedFile};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use super::super::zip::{Names, Zip};
use super::{Link, MAX_READERS, Piece, Use};

/// How long the remote may take nothing of a file it reads. It asks for the rest again.
const STALLED: Duration = Duration::from_secs(5 * 60);

/// A file the remote can take.
#[derive(Debug, Clone)]
pub(super) struct Offered {
    pub(super) offer: u64,
    pub(super) index: u32,
    pub(super) file: OfferedFile,
}

impl Offered {
    /// Its part of the address.
    pub(super) fn id(&self) -> String {
        format!("{}-{}", self.offer, self.index)
    }

    /// The file never changes: the page reads the one that was chosen.
    pub(super) fn tag(&self) -> String {
        format!("\"{}-{:x}\"", self.id(), self.file.size)
    }
}

/// A read of a file from the person's page, a window of pieces ahead.
struct Reading {
    link: Arc<Link>,
    of: (u64, u32),
    number: u64,
    at: u64,
    end: u64,
    size: u64,
    asks: VecDeque<(u64, oneshot::Receiver<Piece>)>,
    /// Another read of the file began, or its offer ended.
    stop: CancellationToken,
}

impl Reading {
    /// The next piece; `None` at the end.
    async fn next(&mut self) -> Option<Result<Vec<u8>, String>> {
        while self.asks.len() < FILE_WINDOW && self.at < self.end {
            let len = (self.end - self.at).min(FILE_PIECE as u64);
            // The page counts a file as gone with its last piece, so that one is asked for once
            // the remote took those before it.
            if self.at + len == self.size && !self.asks.is_empty() {
                break;
            }
            let (answer, asked) = oneshot::channel();
            let id = {
                let mut inner = self.link.inner();
                let id = inner.next_ask;
                inner.next_ask += 1;
                inner.asks.insert(id, answer);
                id
            };
            self.link.say(FromAdapter::FileWanted {
                id,
                offer: self.of.0,
                file: self.of.1,
                offset: self.at,
                len: len as u32,
            });
            self.asks.push_back((id, asked));
            self.at += len;
        }
        let (_, asked) = self.asks.front_mut()?;
        let answer = tokio::select! {
            answer = asked => answer,
            () = self.stop.cancelled() => {
                return Some(Err("the file is read anew, or isn't offered any more".into()));
            }
        };
        self.asks.pop_front();
        Some(answer.unwrap_or_else(|_| Err("the session ended".into())))
    }
}

impl Drop for Reading {
    fn drop(&mut self) {
        let mut inner = self.link.inner();
        for (id, _) in &self.asks {
            if inner.asks.remove(id).is_some() {
                self.link.say(FromAdapter::FileUnwanted { id: *id });
            }
        }
        if inner
            .readers
            .get(&self.of)
            .is_some_and(|r| r.0 == self.number)
        {
            inner.readers.remove(&self.of);
        }
    }
}

type Pieces = mpsc::Sender<Result<Vec<u8>, std::io::Error>>;

/// Hands a piece to the remote; false when it is gone, stands still or its address closed.
async fn hand(tx: &Pieces, used: &Use, data: Vec<u8>) -> bool {
    if data.is_empty() {
        return true;
    }
    tokio::select! {
        sent = tokio::time::timeout(STALLED, tx.send(Ok(data))) => matches!(sent, Ok(Ok(()))),
        () = used.closed.cancelled() => false,
    }
}

/// As [`hand`]. `Err(None)`: nobody takes it.
async fn give(tx: &Pieces, used: &Use, data: Vec<u8>) -> Result<(), Option<String>> {
    hand(tx, used, data).await.then_some(()).ok_or(None)
}

async fn broken(tx: &Pieces, why: String) {
    // Nobody may be there to take it.
    let _ = tokio::time::timeout(
        Duration::from_secs(5),
        tx.send(Err(std::io::Error::other(why))),
    )
    .await;
}

#[cfg(test)]
impl super::super::SessionFiles {
    /// The count of changes of what the link offers, once it began: an offer that was made is on
    /// its way to it.
    pub(crate) fn link_offers(&self) -> Option<tokio::sync::watch::Receiver<u64>> {
        Some(self.link.get()?.offered.subscribe())
    }
}

impl Link {
    /// Every file offered now, oldest first, and no folder.
    pub(super) fn offered(&self) -> Vec<Offered> {
        (self.inner().offers.iter())
            .flat_map(|(offer, files)| {
                files.iter().enumerate().map(|(index, file)| Offered {
                    offer: *offer,
                    index: index as u32,
                    file: file.clone(),
                })
            })
            .filter(|o| !o.file.folder)
            .collect()
    }

    /// Starts reading `of`, from and to. A read of it that was going ends: a browser that goes on
    /// with a download has given up the connection before. `None` when too many files go already.
    fn reading(self: &Arc<Self>, of: &Offered, (at, end): (u64, u64)) -> Option<Reading> {
        let key = (of.offer, of.index);
        let mut inner = self.inner();
        if inner.readers.len() >= MAX_READERS && !inner.readers.contains_key(&key) {
            return None;
        }
        let number = inner.next_ask;
        inner.next_ask += 1;
        let stop = CancellationToken::new();
        if let Some((_, before)) = inner.readers.insert(key, (number, stop.clone())) {
            before.cancel();
        }
        Some(Reading {
            link: self.clone(),
            of: key,
            number,
            at,
            end,
            size: of.file.size,
            asks: VecDeque::new(),
            stop,
        })
    }

    /// A file's bytes, from and to, as a body.
    pub(super) fn give(
        self: &Arc<Self>,
        of: &Offered,
        range: (u64, u64),
        used: Use,
    ) -> Option<Body> {
        let mut reading = self.reading(of, range)?;
        let (tx, rx) = mpsc::channel(1);
        tokio::spawn(async move {
            loop {
                let piece = tokio::select! {
                    piece = reading.next() => piece,
                    () = tx.closed() => break,
                    () = used.closed.cancelled() => Some(Err("the address was closed".into())),
                };
                match piece {
                    Some(Ok(data)) => {
                        if !hand(&tx, &used, data).await {
                            break;
                        }
                    }
                    Some(Err(why)) => {
                        broken(&tx, why).await;
                        break;
                    }
                    None => break,
                }
            }
        });
        Some(super::super::download::body_of(rx))
    }

    /// `files` as one ZIP.
    pub(super) fn give_all(self: &Arc<Self>, files: Vec<Offered>, used: Use) -> Body {
        let (tx, rx) = mpsc::channel(1);
        let link = self.clone();
        tokio::spawn(async move {
            if let Err(Some(why)) = link.zip(files, &used, &tx).await {
                broken(&tx, why).await;
            }
        });
        super::super::download::body_of(rx)
    }

    /// Writes the archive. `Err(None)`: nobody takes it any more.
    async fn zip(
        self: &Arc<Self>,
        files: Vec<Offered>,
        used: &Use,
        tx: &Pieces,
    ) -> Result<(), Option<String>> {
        let (mut zip, mut names) = (Zip::default(), Names::default());
        for of in files {
            if !zip.has_room() {
                return Err(Some("the archive is full".into()));
            }
            let name = names.take(&of.file.path, false);
            give(
                tx,
                used,
                zip.start(name, false, Some(of.file.size), of.file.modified_at),
            )
            .await?;
            let mut reading = (self.reading(&of, (0, of.file.size)))
                .ok_or_else(|| Some("too many files are read at once".to_owned()))?;
            loop {
                let piece = tokio::select! {
                    piece = reading.next() => piece,
                    () = tx.closed() => return Err(None),
                    () = used.closed.cancelled() => Some(Err("the address was closed".into())),
                };
                let Some(data) = piece.transpose().map_err(Some)? else {
                    break;
                };
                zip.data(&data);
                give(tx, used, data).await?;
            }
            give(tx, used, zip.end()).await?;
        }
        give(tx, used, zip.finish()).await
    }
}
