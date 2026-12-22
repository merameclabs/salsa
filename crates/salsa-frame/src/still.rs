//! Stills: the whole picture fitted into [`STILL_BOX`] (720 × 1280 when
//! upright) with the observation's fit and resampling, as a baseline JPEG, 4:2:0, at
//! quality 75. They mask a joiner's wait for its key frame, catch a slow watcher up, and serve
//! `stills` watchers and watchers over the frame budget.
//!
//! The JPEG is made here, inside `salsa frame`'s sandbox, by [`crate::jpeg`] (pure Rust). One over
//! [`MAX_STILL_BYTES`] is left out. The edge asks for at most one at a time, and at most two a
//! second.

use std::collections::VecDeque;

use salsa_ipc::frame::{MAX_STILL_BYTES, STILL_BOX, Still, fit};

use crate::model::Surface;
use crate::observe::scale;

/// The JPEG quality.
pub const QUALITY: u8 = 75;

/// The size of a still of a `width` × `height` picture: fitted into [`STILL_BOX`], turned for an
/// upright picture.
pub fn still_size(width: u16, height: u16) -> (u16, u16) {
    let (long, short) = (u32::from(STILL_BOX.0), u32::from(STILL_BOX.1));
    let (bw, bh) = if width >= height {
        (long, short)
    } else {
        (short, long)
    };
    let (w, h) = fit(width.into(), height.into(), bw, bh);
    (w as u16, h as u16)
}

/// The still of `picture`, the newest composed frame `frame`. No JPEG before there is a picture
/// (0 × 0), or over [`MAX_STILL_BYTES`].
pub fn still(picture: Option<&Surface>, frame: u64, id: u64) -> Still {
    let mut answer = Still {
        id,
        frame,
        surface: (0, 0),
        width: 0,
        height: 0,
        jpeg: None,
    };
    let Some(picture) = picture.filter(|p| p.width > 0 && p.height > 0) else {
        return answer;
    };
    let (width, height) = still_size(picture.width, picture.height);
    answer.surface = (picture.width, picture.height);
    answer.width = width;
    answer.height = height;
    let rgb = scale(picture, picture.rect(), width.into(), height.into());
    let Some(jpeg) = crate::jpeg::encode(&rgb, width, height, QUALITY) else {
        tracing::warn!(width, height, "a still didn't encode");
        return answer;
    };
    if jpeg.len() > MAX_STILL_BYTES {
        tracing::warn!(bytes = jpeg.len(), "a still over 2 MiB, left out");
        return answer;
    }
    answer.jpeg = Some(jpeg);
    answer
}

/// The stills' stats: how many were made, their sizes and times, over the last 1,000.
#[derive(Debug, Default)]
pub struct StillStats {
    pub made: u64,
    bytes: VecDeque<u64>,
    us: VecDeque<u64>,
}

const SAMPLES: usize = 1000;

impl StillStats {
    /// A still was answered `us` after its request, with a JPEG of `bytes` (none: 0).
    pub fn record(&mut self, bytes: Option<usize>, us: u64) {
        if let Some(bytes) = bytes {
            self.made += 1;
            if self.bytes.len() == SAMPLES {
                self.bytes.pop_front();
            }
            self.bytes.push_back(bytes as u64);
        }
        if self.us.len() == SAMPLES {
            self.us.pop_front();
        }
        self.us.push_back(us);
    }

    /// `{"made", "bytes": {"p50", "max"}, "us": {"n", "p50", "p95"}}`.
    pub fn json(&self) -> serde_json::Value {
        let sorted = |v: &VecDeque<u64>| {
            let mut v: Vec<u64> = v.iter().copied().collect();
            v.sort_unstable();
            v
        };
        let pct = |v: &[u64], p: usize| (!v.is_empty()).then(|| v[(v.len() - 1) * p / 100]);
        let (bytes, us) = (sorted(&self.bytes), sorted(&self.us));
        serde_json::json!({
            "made": self.made,
            "bytes": {"p50": pct(&bytes, 50), "max": bytes.last()},
            "us": {"n": us.len(), "p50": pct(&us, 50), "p95": pct(&us, 95)},
        })
    }
}
