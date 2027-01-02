//! An rdp session's files: what the edge asks of them, on their way to the clipboard
//! ([`super::clip_files`]) and the drive ([`super::drive`]).

use std::time::Instant;

use salsa_ipc::{
    FileAnswer, FileBytes, FileStep, FileWay, FromAdapter, JobError, JobErrorCode, OfferedFile,
    ToAdapter,
};

use super::Serve;
use super::clip::Did;
use super::clip_files::Ending;
use super::drive;
use super::offered::Reader;
use super::stage::{Step, Writer};
use crate::files::mark;

/// The edge's messages about files.
#[derive(Debug)]
pub enum FileEvent {
    Offer {
        offer: u64,
        clipboard: bool,
        files: Vec<OfferedFile>,
    },
    OfferEnd(u64),
    Bytes {
        id: u64,
        answer: Result<FileBytes, JobError>,
    },
    CopiedEnd(u64),
    Step {
        id: u64,
        transfer: u64,
        step: FileStep,
    },
    /// A transfer's end, for the recording.
    Mark {
        way: FileWay,
        upload: bool,
        path: String,
        bytes: u64,
        outcome: String,
    },
}

impl FileEvent {
    pub fn from_edge(m: ToAdapter) -> Option<Self> {
        Some(match m {
            ToAdapter::FileOffer {
                offer,
                clipboard,
                files,
            } => Self::Offer {
                offer,
                clipboard,
                files,
            },
            ToAdapter::FileOfferEnd { offer } => Self::OfferEnd(offer),
            ToAdapter::FileBytes { id, answer } => Self::Bytes { id, answer },
            ToAdapter::CopiedEnd { offer } => Self::CopiedEnd(offer),
            ToAdapter::File { id, transfer, step } => Self::Step { id, transfer, step },
            ToAdapter::FileMark {
                way,
                upload,
                path,
                bytes,
                outcome,
            } => Self::Mark {
                way,
                upload,
                path,
                bytes,
                outcome,
            },
            _ => return None,
        })
    }
}

impl Serve<'_> {
    pub(super) async fn file_event(&mut self, event: FileEvent, writer: &mut Writer) -> Step {
        let now = Instant::now();
        let mut did = Did::default();
        match event {
            FileEvent::Offer {
                offer,
                clipboard,
                files,
            } => {
                let placed = self.offers.offer(offer, &files).files.clone();
                if let Some(drive) = &mut self.drive {
                    let files: Vec<OfferedFile> = placed
                        .iter()
                        .map(|f| OfferedFile {
                            path: f.there.clone().unwrap_or_default(),
                            folder: f.folder,
                            size: f.size,
                            modified_at: f.modified_at,
                        })
                        .collect();
                    let did = drive.offered(offer, &files);
                    self.drive_did(did, writer).await?;
                }
                if clipboard {
                    did = self
                        .clip
                        .offer(self.stage.cliprdr(), &self.offers, offer, now);
                }
            }
            FileEvent::OfferEnd(offer) => {
                self.offers.end(offer);
                did = self.clip.offer_ended(self.stage.cliprdr(), offer);
                if let Some(drive) = &mut self.drive {
                    let did = drive.withdrawn(offer);
                    self.drive_did(did, writer).await?;
                }
            }
            FileEvent::Bytes { id, answer } => self.offers.bytes(id, answer, now),
            FileEvent::CopiedEnd(offer) => {
                self.clip.files().copied_end(offer, &mut did);
                if let Some(drive) = &mut self.drive {
                    let did = drive.declined(offer);
                    self.drive_did(did, writer).await?;
                }
            }
            FileEvent::Step { id, transfer, step } => {
                if self.clip.files().is_ours(transfer, &step) {
                    let cliprdr = self.stage.cliprdr();
                    self.clip
                        .files()
                        .step(cliprdr, (id, transfer), step, &mut did, now);
                } else if let Some(did) = self
                    .drive
                    .as_mut()
                    .and_then(|d| d.step(id, transfer, &step, now))
                {
                    self.drive_did(did, writer).await?;
                } else {
                    did.edge.extend(not_ours(id, &step));
                }
            }
            FileEvent::Mark {
                way,
                upload,
                path,
                bytes,
                outcome,
            } => {
                if let Some(r) = &self.emit.recorder {
                    mark(r, way, upload, &path, bytes, &outcome);
                }
            }
        }
        self.clip_did(did, writer).await?;
        self.files_go(writer).await
    }

    /// Hands over the reads that ended, starts the ones there is room for, and asks the edge for
    /// what they need. After every step of the session that may have moved a file.
    pub(super) async fn files_go(&mut self, writer: &mut Writer) -> Step {
        loop {
            let now = Instant::now();
            let backlog = self.stage.backlog();
            self.clip.files().start(&mut self.offers, backlog, now);
            if let Some(drive) = &mut self.drive {
                let did = drive.start(backlog);
                self.drive_did(did, writer).await?;
            }
            let done = self.offers.done();
            if done.is_empty() {
                break;
            }
            let mut did = Did::default();
            for (reader, result) in done {
                match reader {
                    Reader::Clip(token) => {
                        let cliprdr = self.stage.cliprdr();
                        self.clip.files().read(cliprdr, token, result, &mut did);
                    }
                    Reader::Drive(read) => {
                        if let Some(drive) = &mut self.drive {
                            let did = drive.read_done(read, result.ok());
                            self.drive_did(did, writer).await?;
                        }
                    }
                }
            }
            self.clip_send(did, writer).await?;
        }
        for end in self.clip.files().ends() {
            if let Some(r) = &self.emit.recorder {
                mark(
                    r,
                    FileWay::Clipboard,
                    false,
                    &end.path,
                    end.bytes,
                    end.outcome,
                );
            }
        }
        for message in self.offers.out() {
            let _ = self.emit.out.send(message);
        }
        Ok(())
    }

    /// Does what the drive decided.
    pub(super) async fn drive_did(&mut self, did: drive::Did, writer: &mut Writer) -> Step {
        let now = Instant::now();
        if !did.server.is_empty() {
            self.stage.send_drive(did.server, writer).await?;
        }
        self.drive_told(did.edge, did.ends);
        if !did.forget.is_empty() {
            let gone = |r| matches!(r, Reader::Drive(read) if did.forget.contains(&read));
            self.offers.forget(gone, now);
        }
        for a in did.asks {
            let reader = Reader::Drive(a.read);
            self.offers
                .read(reader, a.offer, a.file, a.offset, a.len, now);
        }
        Ok(())
    }

    fn drive_told(&self, edge: Vec<FromAdapter>, ends: Vec<Ending>) {
        for message in edge {
            let _ = self.emit.out.send(message);
        }
        for end in ends {
            if let Some(r) = &self.emit.recorder {
                mark(r, FileWay::Drive, false, &end.path, end.bytes, end.outcome);
            }
        }
    }

    /// The connection is being made again: what the host had open on the drive is gone.
    pub(super) fn drive_reconnects(&mut self) {
        let Some(drive) = &mut self.drive else {
            return;
        };
        let did = drive.reconnected();
        self.offers
            .forget(|r| matches!(r, Reader::Drive(_)), Instant::now());
        self.drive_told(did.edge, did.ends);
    }

    /// When the files' next timer is due, if any.
    pub(super) fn files_deadline(&mut self) -> Option<tokio::time::Instant> {
        let drive = self.drive.as_ref().and_then(drive::Drive::deadline);
        [self.offers.deadline(), self.clip.files().deadline(), drive]
            .into_iter()
            .flatten()
            .min()
            .map(tokio::time::Instant::from_std)
    }

    pub(super) async fn files_timers(&mut self, writer: &mut Writer) -> Step {
        let now = Instant::now();
        self.offers.tick(now);
        let did = self
            .clip
            .files_tick(self.stage.cliprdr(), &self.offers, now);
        self.clip_did(did, writer).await?;
        if let Some(drive) = &mut self.drive {
            let did = drive.tick(now);
            self.drive_did(did, writer).await?;
        }
        self.files_go(writer).await
    }
}

/// The answer to a step of a transfer no way of this session's has.
fn not_ours(id: u64, step: &FileStep) -> Option<FromAdapter> {
    let answer = match step {
        FileStep::Cancel if id == 0 => return None,
        FileStep::Cancel => Ok(FileAnswer::Cancelled),
        _ => Err(JobError {
            code: JobErrorCode::NotFound,
            message: "the transfer has ended".to_owned(),
        }),
    };
    Some(FromAdapter::File { id, answer })
}
