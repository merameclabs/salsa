//! A passthrough probe's picture, drawn on a thread of its own, as a page's display and codec
//! workers draw theirs: the task that reads the connection decodes no pixels, so its `Received`
//! goes as a frame arrives, however long the picture before it takes. (Tight's JPEG starts threads
//! and waits for them, some for each rectangle: beside a build, a probe that drew in its reading
//! task answered each frame a frame interval late, and measured the machine.)

use std::sync::{Arc, Mutex, mpsc};

use anyhow::{Result, anyhow, bail};
use salsa_frame::model::Model;
use salsa_proto::display::DisplayMessage;
use tokio::sync::mpsc as answers;

/// What the thread is given: a message to apply, or a mark to answer once those before it are.
enum Work {
    Apply(DisplayMessage),
    Mark,
}

/// The thread's answers: a frame drawn, the mark, or the display rule a message broke.
pub enum Drawn {
    Frame(u64),
    Mark,
    Broken(String),
}

pub struct Drawing {
    work: mpsc::Sender<Work>,
    drawn: answers::UnboundedReceiver<Drawn>,
    model: Arc<Mutex<Model>>,
}

impl Default for Drawing {
    fn default() -> Self {
        let (work, queued) = mpsc::channel();
        let (answer, drawn) = answers::unbounded_channel();
        let model = Arc::new(Mutex::new(Model::default()));
        let of_thread = model.clone();
        std::thread::spawn(move || {
            for work in queued {
                let said = match work {
                    Work::Mark => Drawn::Mark,
                    Work::Apply(m) => {
                        let applied = of_thread.lock().expect("not poisoned").apply(&m);
                        match (applied, m) {
                            (Err(e), _) => Drawn::Broken(e.to_string()),
                            (Ok(_), DisplayMessage::FrameEnd { frame }) => Drawn::Frame(frame),
                            (Ok(_), _) => continue,
                        }
                    }
                };
                let broken = matches!(said, Drawn::Broken(_));
                if answer.send(said).is_err() || broken {
                    return;
                }
            }
        });
        Self { work, drawn, model }
    }
}

impl Drawing {
    /// Queues `m` behind the messages before it. One that breaks a display rule is heard of from
    /// [`Self::next`].
    pub fn apply(&self, m: DisplayMessage) {
        // The thread ends only once it said what broke.
        let _ = self.work.send(Work::Apply(m));
    }

    /// The next frame drawn. Cancel safe.
    pub async fn next(&mut self) -> Result<u64> {
        loop {
            match self.answer().await? {
                Drawn::Frame(frame) => return Ok(frame),
                Drawn::Mark | Drawn::Broken(_) => {}
            }
        }
    }

    /// Waits until every message queued is applied; the frames drawn meanwhile.
    pub async fn settle(&mut self) -> Result<Vec<u64>> {
        let _ = self.work.send(Work::Mark);
        let mut frames = Vec::new();
        loop {
            match self.answer().await? {
                Drawn::Frame(frame) => frames.push(frame),
                Drawn::Mark | Drawn::Broken(_) => return Ok(frames),
            }
        }
    }

    async fn answer(&mut self) -> Result<Drawn> {
        match self.drawn.recv().await {
            Some(Drawn::Broken(e)) => bail!("bad display stream: {e}"),
            Some(drawn) => Ok(drawn),
            None => Err(anyhow!("the probe's drawing thread is gone")),
        }
    }

    /// The picture as far as it is drawn, for the report.
    pub fn json(&self) -> serde_json::Value {
        salsa_frame::picture_json(&self.model.lock().expect("not poisoned"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use salsa_proto::display::EpochReason;

    /// Frames come back in order once drawn, the mark after them all, and a message that breaks
    /// a rule is an error that names it, not a frame.
    #[tokio::test]
    async fn frames_are_answered_once_drawn_and_a_broken_rule_is_an_error() {
        let mut d = Drawing::default();
        d.apply(DisplayMessage::Epoch {
            epoch: 1,
            reason: EpochReason::Start,
        });
        d.apply(DisplayMessage::Layout {
            width: 64,
            height: 64,
        });
        for frame in 1..=3 {
            d.apply(DisplayMessage::FrameBegin { frame });
            d.apply(DisplayMessage::FrameEnd { frame });
        }
        assert_eq!(d.next().await.unwrap(), 1);
        assert_eq!(d.settle().await.unwrap(), [2, 3]);
        d.apply(DisplayMessage::FrameEnd { frame: 9 });
        let e = d.settle().await.unwrap_err().to_string();
        assert!(e.starts_with("bad display stream: "), "{e}");
    }
}
