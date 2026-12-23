//! The software stand-in: the same broker, with each rung encoded by
//! `salsa encode`'s own software encoder exactly as it configures it, except that the picture is converted to I420
//! at BT.601 limited range, as NVENC converts RGB, and tagged so. Its surfaces are host memory in
//! the same classes and pool as NVENC's. It exists so that a machine with no GPU runs the
//! broker end to end; `salsa serve` takes it only with `--dev`.

use std::sync::Arc;

use salsa_encode::backend::{
    AccessUnit, Backend, Coder, DEFAULT_CODEC, Picture, Settings, encode_i420,
};
use salsa_encode::picture::{Geometry, I420, Memfd, RgbSource, Scratch, damage_area, scale_into};
use salsa_encode::stream::StreamError;
use salsa_ipc::encode::{Rung, VideoCodec, VideoColor};
use salsa_ipc::picture::Rect;

use crate::pool::{Class, HostSurface, Pool, surface_class};
use crate::{Device, DeviceInfo, Shared};

/// The software stand-in's device: a pool of host surfaces.
pub struct Software {
    pool: Pool<HostSurface>,
}

impl Software {
    pub fn new() -> Self {
        Self {
            pool: Pool::new(()),
        }
    }

    pub fn pool(&self) -> &Pool<HostSurface> {
        &self.pool
    }
}

impl Default for Software {
    fn default() -> Self {
        Self::new()
    }
}

impl Device for Software {
    type Session = SoftwareSession;

    fn info(&self) -> DeviceInfo {
        DeviceInfo {
            backend: "software",
            device: 0,
            name: "software".into(),
            // The library that encodes for it: `salsa encode`'s own.
            driver: match DEFAULT_CODEC {
                VideoCodec::Av1 => "libaom",
                VideoCodec::H264 => "openh264",
            }
            .into(),
            preset: None,
        }
    }

    fn session(self: &Arc<Self>, shared: Arc<Shared>) -> SoftwareSession {
        SoftwareSession {
            device: self.clone(),
            shared,
            codec: DEFAULT_CODEC,
        }
    }

    fn surfaces(&self) -> crate::pool::PoolStats {
        self.pool.stats()
    }
}

/// One session's backend on the software stand-in.
pub struct SoftwareSession {
    device: Arc<Software>,
    shared: Arc<Shared>,
    /// The codec its next pictures' streams are made in: `salsa encode`'s own choice, or the
    /// one its edge names.
    codec: VideoCodec,
}

impl crate::SessionBackend for SoftwareSession {
    fn shared(&self) -> &Arc<Shared> {
        &self.shared
    }
}

impl Backend for SoftwareSession {
    type Picture = SoftwarePicture;

    fn color(&self) -> VideoColor {
        VideoColor::Bt601Limited
    }

    fn codec(&self) -> VideoCodec {
        self.codec
    }

    fn set_codec(&mut self, codec: VideoCodec) -> Result<(), StreamError> {
        self.codec = codec;
        Ok(())
    }

    fn picture(&mut self, _rung: Rung, geometry: Geometry) -> Result<SoftwarePicture, StreamError> {
        SoftwarePicture::new(self.device.clone(), geometry, self.codec)
    }

    fn encoder(&self) -> serde_json::Value {
        self.shared.encoder_json()
    }

    /// NVENC's ([`crate::nvenc::MAX_LAYERS`]), which it stands in for.
    fn max_layers(&self) -> u8 {
        crate::nvenc::MAX_LAYERS
    }
}

/// A rung's picture on the software stand-in: its surface (host memory, from the pool), the I420
/// picture converted from it at BT.601 limited range, and its software encoder.
pub struct SoftwarePicture {
    device: Arc<Software>,
    class: Class,
    /// Always Some until dropped, when it goes back to the pool.
    surface: Option<HostSurface>,
    i420: I420,
    codec: VideoCodec,
    coder: Option<Coder>,
    scratch: Scratch,
}

impl SoftwarePicture {
    /// A picture of `geometry`, on a surface from `device`'s pool (zeroed).
    pub fn new(
        device: Arc<Software>,
        geometry: Geometry,
        codec: VideoCodec,
    ) -> Result<Self, StreamError> {
        let class = surface_class(&geometry, (16, 16))?;
        let surface = device.pool.take(class).map_err(StreamError::Encoder)?;
        Ok(Self {
            device,
            class,
            surface: Some(surface),
            i420: I420::with_color(geometry, VideoColor::Bt601Limited, false),
            codec,
            coder: None,
            scratch: Scratch::default(),
        })
    }

    /// The surface's bytes: class width × 4 a row, the picture at its top left.
    pub fn surface(&self) -> &[u8] {
        &self.surface.as_ref().expect("held until dropped").0
    }

    pub fn class(&self) -> Class {
        self.class
    }

    /// The I420 picture the encoder takes.
    pub fn i420(&self) -> &I420 {
        &self.i420
    }
}

impl Drop for SoftwarePicture {
    fn drop(&mut self) {
        if let Some(s) = self.surface.take() {
            self.device.pool.give(self.class, s);
        }
    }
}

impl Picture for SoftwarePicture {
    fn geometry(&self) -> Geometry {
        self.i420.geometry
    }

    /// Each damaged rect, widened as `salsa encode` widens it, is read from the memfd with `pread`
    /// into the surface (each pixel the mean of its f × f block on a scaled rung), then converted
    /// from the surface into I420.
    fn update(&mut self, memfd: &Memfd, damage: &[Rect]) -> Result<(), StreamError> {
        let g = self.i420.geometry;
        let pitch = self.class.pitch();
        let surface = &mut self.surface.as_mut().expect("held until dropped").0;
        for rect in damage {
            let area = damage_area(&g, *rect);
            scale_into(memfd, &g, area, surface, pitch, 4, &mut self.scratch)?;
            self.i420.convert_from(
                RgbSource {
                    data: surface,
                    pitch,
                    bpp: 4,
                },
                area,
            );
        }
        Ok(())
    }

    fn has_encoder(&self) -> bool {
        self.coder.is_some()
    }

    /// As `salsa encode`'s of the codec, refined whole: no access unit here is given only what
    /// changed.
    fn model(&self) -> salsa_encode::cbr::Model {
        match self.codec {
            VideoCodec::Av1 => salsa_encode::cbr::Model::AV1_LAYERS,
            VideoCodec::H264 => salsa_encode::cbr::Model::H264,
        }
    }

    fn rate_control(&self) -> bool {
        self.codec == VideoCodec::H264
    }

    fn drop_encoder(&mut self) {
        self.coder = None;
    }

    fn encode(
        &mut self,
        settings: &Settings,
        at_ms: u64,
        key: bool,
    ) -> Result<Option<AccessUnit>, StreamError> {
        encode_i420(
            &mut self.coder,
            self.codec,
            &self.i420,
            settings,
            at_ms,
            key,
        )
    }
}
