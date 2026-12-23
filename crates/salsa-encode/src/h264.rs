//! OpenH264, as Salsa configures it, and the codec string from an SPS. Built only with the
//! crate's `h264` feature, which no build Salsa ships has: its streams are AV1 ([`crate::av1`]).

use openh264::encoder::{
    BitRate, Complexity, Encoder, EncoderConfig, FrameRate, FrameType, IntraFramePeriod,
    MatrixCoefficients, QpRange, RateControlMode, UsageType, VuiConfig,
};
use openh264::{OpenH264API, Timestamp};
use salsa_ipc::encode::VideoColor;

pub use crate::backend::AccessUnit;
use crate::backend::Settings;
use crate::picture::I420;

/// An OpenH264 encoder for one geometry.
pub struct H264 {
    encoder: Encoder,
    /// The bitrate it targets now.
    bitrate: u32,
    /// The QP it codes at with its rate control off, if it is.
    qp: Option<u8>,
}

impl H264 {
    /// Camera real-time, bitrate mode at `bitrate`, `max_fps`, no frame skipping, one thread, an
    /// infinite GOP, `Complexity::Low`, QP from `qp_floor` to 51, no background or scene-change
    /// detection, `layers` temporal layers (1 on the native rung; 3 on the watch rung,
    /// whose top layer OpenH264 writes with `nal_ref_idc` 0, and whose middle layer is a reference
    /// layer that a decoder can go without, the SPS allowing gaps in `frame_num`), and the VUI of
    /// `color` ([`vui`]);
    /// with the rate control off at the settings' QP, if they have one.
    pub fn new(settings: &Settings, color: VideoColor) -> Result<Self, String> {
        let config = EncoderConfig::new()
            .usage_type(UsageType::CameraVideoRealTime)
            .rate_control_mode(RateControlMode::Bitrate)
            .bitrate(BitRate::from_bps(settings.bitrate))
            .max_frame_rate(FrameRate::from_hz(settings.max_fps))
            .temporal_layers(settings.layers)
            .skip_frames(false)
            .num_threads(1)
            .intra_frame_period(IntraFramePeriod::from_num_frames(0))
            .complexity(Complexity::Low)
            .qp(QpRange::new(settings.qp_floor, 51))
            .fixed_qp(settings.qp)
            .background_detection(false)
            .scene_change_detect(false)
            .vui(vui(color));
        let encoder = Encoder::with_api_config(OpenH264API::from_source(), config)
            .map_err(|e| format!("creating the encoder: {e}"))?;
        Ok(Self {
            encoder,
            bitrate: settings.bitrate,
            qp: settings.qp,
        })
    }

    /// Retargets it to `bitrate` (the edge's rate control) and `qp` (the stream's own,
    /// [`crate::cbr`]) as it goes, with no IDR.
    pub fn retarget(&mut self, bitrate: u32, qp: Option<u8>) -> Result<(), String> {
        if bitrate != self.bitrate {
            self.encoder
                .set_bitrate(BitRate::from_bps(bitrate))
                .map_err(|e| format!("setting the bitrate: {e}"))?;
            self.bitrate = bitrate;
        }
        if qp != self.qp {
            self.encoder
                .set_fixed_qp(qp)
                .map_err(|e| format!("setting the QP: {e}"))?;
            self.qp = qp;
        }
        Ok(())
    }

    /// Encodes `picture` at `at_ms`: an IDR if `key`, or if the encoder decides to. `None` if it
    /// produced nothing.
    pub fn encode(
        &mut self,
        picture: &I420,
        at_ms: u64,
        key: bool,
    ) -> Result<Option<AccessUnit>, String> {
        if key {
            self.encoder.force_intra_frame();
        }
        let stream = self
            .encoder
            .encode_at(picture, Timestamp::from_millis(at_ms))
            .map_err(|e| format!("encoding: {e}"))?;
        let key = matches!(stream.frame_type(), FrameType::IDR);
        // Its temporal id: the SPS and PPS have their own layer, at 0.
        let layer = (0..stream.num_layers())
            .filter_map(|i| stream.layer(i))
            .map(|l| l.raw_info().uiTemporalId)
            .max()
            .unwrap_or(0);
        let data = stream.to_vec();
        if data.is_empty() {
            return Ok(None);
        }
        let qp = self
            .encoder
            .average_qp()
            .map_err(|e| format!("reading the QP: {e}"))?;
        Ok(Some(AccessUnit {
            codec: key.then(|| codec_string(&data)).flatten(),
            droppable: !key && salsa_h264::nal::droppable(&data),
            data,
            key,
            layer,
            qp: Some(qp),
        }))
    }
}

/// The VUI of a stream at `color`: sRGB's (primaries BT.709, transfer sRGB, matrix BT.709, full
/// range) for `bt709-full`; for `bt601-limited` the same primaries and
/// transfer, matrix SMPTE 170M and limited range.
pub fn vui(color: VideoColor) -> VuiConfig {
    match color {
        VideoColor::Bt709Full => VuiConfig::srgb(),
        VideoColor::Bt601Limited => VuiConfig::srgb()
            .matrix_coefficients(MatrixCoefficients::Smpte170M)
            .full_range(false),
    }
}

pub use salsa_h264::nal::codec_string;
