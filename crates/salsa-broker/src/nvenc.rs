//! The NVENC backend: one CUDA context per broker, one NVENC session per
//! started rung, and each rung's picture in a surface of device memory that NVENC encodes from.
//!
//! - **Loading** ([`load`]): the driver (`libcuda.so.1`, through `driver_dir` when it is set, then
//!   `libnvidia-encode.so.1`), the device, and NVENC's capabilities: H.264 with the High profile,
//!   ABGR input, its minimum and maximum sides, and temporal SVC. Anything missing is the broker's
//!   `Unavailable` reason. cudarc panics without `libcuda`, so it is checked first.
//! - **Surfaces** ([`GpuSurface`]): zeroed `cuMemAlloc` device memory (moq-nvenc's patch: NVENC
//!   refuses cudarc's stream-ordered pools) in the pool's classes, class width
//!   × 4 bytes a row, zeroed with `memset_zeros` when taken from a free list. A started rung's
//!   surface is registered with its NVENC session at that pitch.
//! - **Uploads**: each damaged rect's rows, read from the memfd with `pread` (at the rung's scale,
//!   the mean of each block, on the CPU), copied into the surface with one `memcpy_htod` a row, on
//!   the picture's own stream, which is synchronized before NVENC reads it.
//! - **NVENC** ([`config`]): H.264 High, CABAC, the preset, ultra-low-latency tuning, ABGR input
//!   converted on the GPU (BT.601 at limited range), no B-frames, an infinite GOP, CBR
//!   at the rung's bitrate with a one-frame VBV and the QP floor, the SPS and PPS before each IDR,
//!   no AUD, no SEI, one slice; two temporal layers on the watch rung where the GPU can.

use std::path::Path;
use std::sync::Arc;

use cudarc::driver::{CudaContext, CudaSlice, CudaStream, CudaViewMut};
use moq_nvenc::sys::nvEncodeAPI::{
    GUID, NV_ENC_BUFFER_FORMAT, NV_ENC_CAPS, NV_ENC_CODEC_H264_GUID, NV_ENC_CONFIG,
    NV_ENC_CONFIG_H264, NV_ENC_CONFIG_H264_VUI_PARAMETERS, NV_ENC_H264_ENTROPY_CODING_MODE,
    NV_ENC_H264_PROFILE_HIGH_GUID, NV_ENC_LEVEL, NV_ENC_PARAMS_RC_MODE, NV_ENC_PRESET_P1_GUID,
    NV_ENC_PRESET_P2_GUID, NV_ENC_PRESET_P3_GUID, NV_ENC_PRESET_P4_GUID, NV_ENC_PRESET_P5_GUID,
    NV_ENC_PRESET_P6_GUID, NV_ENC_PRESET_P7_GUID, NV_ENC_QP, NV_ENC_RC_PARAMS_VER,
    NV_ENC_TUNING_INFO, NV_ENC_VUI_COLOR_PRIMARIES, NV_ENC_VUI_MATRIX_COEFFS,
    NV_ENC_VUI_TRANSFER_CHARACTERISTIC, NV_ENC_VUI_VIDEO_FORMAT, NVENC_INFINITE_GOPLENGTH,
};
use moq_nvenc::{
    Bitstream, EncodePictureParams, Encoder, EncoderInitParams, RegisteredResource, Session,
};
use salsa_encode::backend::{AccessUnit, Backend, Picture, Settings};
use salsa_encode::picture::{Geometry, Memfd, Scratch, damage_area, scale_rows};
use salsa_encode::stream::StreamError;
use salsa_ipc::encode::{Rung, VideoColor};
use salsa_ipc::picture::Rect;

use crate::pool::{Class, Pool, PoolStats, Surface, padded, surface_class};
use crate::{Device, DeviceInfo, SessionBackend, Shared};

/// NVENC's input: `salsa frame`'s RGBA bytes are NVENC's ABGR, R in the lowest byte.
pub const INPUT: NV_ENC_BUFFER_FORMAT = NV_ENC_BUFFER_FORMAT::NV_ENC_BUFFER_FORMAT_ABGR;

/// The presets, `p1` (fastest) to `p7` (best quality).
pub fn preset_guid(name: &str) -> Option<GUID> {
    Some(match name {
        "p1" => NV_ENC_PRESET_P1_GUID,
        "p2" => NV_ENC_PRESET_P2_GUID,
        "p3" => NV_ENC_PRESET_P3_GUID,
        "p4" => NV_ENC_PRESET_P4_GUID,
        "p5" => NV_ENC_PRESET_P5_GUID,
        "p6" => NV_ENC_PRESET_P6_GUID,
        "p7" => NV_ENC_PRESET_P7_GUID,
        _ => return None,
    })
}

/// The most temporal layers NVENC's watch rung gets, and its software stand-in's: L1T2, whose
/// upper layer is its droppable access units. `salsa encode`'s third layer
/// waits for a GPU to show NVENC's: which access
/// units it makes references, and their temporal ids, which its encode doesn't yet return.
pub const MAX_LAYERS: u8 = 2;

/// The colour NVENC's conversion of ABGR gives (confirmed on an NVIDIA L4).
pub const COLOR: VideoColor = VideoColor::Bt601Limited;

/// The H.264 codec config, with `layers` temporal layers when above 1 (the caller
/// passes 1 where the GPU has no temporal SVC). Built as a local value and written whole into
/// [`config`]'s union.
pub fn h264_config(layers: u8) -> NV_ENC_CONFIG_H264 {
    let mut h264 = NV_ENC_CONFIG_H264 {
        level: NV_ENC_LEVEL::NV_ENC_LEVEL_AUTOSELECT as u32,
        idrPeriod: NVENC_INFINITE_GOPLENGTH,
        entropyCodingMode: NV_ENC_H264_ENTROPY_CODING_MODE::NV_ENC_H264_ENTROPY_CODING_MODE_CABAC,
        // One slice a picture.
        sliceMode: 3,
        sliceModeData: 1,
        chromaFormatIDC: 1,
        h264VUIParameters: NV_ENC_CONFIG_H264_VUI_PARAMETERS {
            videoSignalTypePresentFlag: 1,
            videoFormat: NV_ENC_VUI_VIDEO_FORMAT::NV_ENC_VUI_VIDEO_FORMAT_UNSPECIFIED,
            videoFullRangeFlag: 0,
            colourDescriptionPresentFlag: 1,
            colourPrimaries: NV_ENC_VUI_COLOR_PRIMARIES::NV_ENC_VUI_COLOR_PRIMARIES_BT709,
            transferCharacteristics:
                NV_ENC_VUI_TRANSFER_CHARACTERISTIC::NV_ENC_VUI_TRANSFER_CHARACTERISTIC_SRGB,
            colourMatrix: NV_ENC_VUI_MATRIX_COEFFS::NV_ENC_VUI_MATRIX_COEFFS_SMPTE170M,
            ..Default::default()
        },
        ..Default::default()
    };
    h264.set_repeatSPSPPS(1);
    h264.set_disableSPSPPS(0);
    h264.set_outputAUD(0);
    h264.set_outputBufferingPeriodSEI(0);
    h264.set_outputPictureTimingSEI(0);
    h264.set_outputRecoveryPointSEI(0);
    h264.set_enableScalabilityInfoSEI(0);
    h264.set_outputFramePackingSEI(0);
    h264.set_enableTimeCode(0);
    if layers > 1 {
        h264.set_enableTemporalSVC(1);
        h264.numTemporalLayers = u32::from(layers);
        h264.maxTemporalLayers = u32::from(layers);
        // No prefix NAL units (type 14): the stream's types stay 1, 5, 7 and 8.
        h264.set_disableSVCPrefixNalu(1);
    } else {
        h264.numTemporalLayers = 1;
        h264.maxTemporalLayers = 1;
    }
    h264
}

/// The `NV_ENC_CONFIG` for a rung's `settings`, from `base` (the preset's, as NVENC
/// gives it; the default in tests): the High profile, no B-frames, an infinite GOP, CBR at the
/// bitrate with a one-frame VBV, the QP floor for every picture type, and [`h264_config`].
pub fn config(base: NV_ENC_CONFIG, settings: &Settings, layers: u8) -> NV_ENC_CONFIG {
    let mut c = base;
    c.profileGUID = NV_ENC_H264_PROFILE_HIGH_GUID;
    c.gopLength = NVENC_INFINITE_GOPLENGTH;
    c.frameIntervalP = 1;
    let rc = &mut c.rcParams;
    rc.version = NV_ENC_RC_PARAMS_VER;
    rc.rateControlMode = NV_ENC_PARAMS_RC_MODE::NV_ENC_PARAMS_RC_CBR;
    rc.averageBitRate = settings.bitrate;
    rc.maxBitRate = settings.bitrate;
    // One frame at 30 frames a second.
    rc.vbvBufferSize = settings.bitrate / 30;
    rc.vbvInitialDelay = settings.bitrate / 30;
    rc.set_enableMinQP(1);
    let floor = u32::from(settings.qp_floor);
    rc.minQP = NV_ENC_QP {
        qpInterP: floor,
        qpInterB: floor,
        qpIntra: floor,
    };
    rc.set_enableLookahead(0);
    c.encodeCodecConfig.h264Config = h264_config(layers);
    c
}

/// A surface in device memory.
pub struct GpuSurface(pub CudaSlice<u8>);

impl Surface for GpuSurface {
    type Device = Arc<CudaStream>;

    fn alloc(stream: &Arc<CudaStream>, class: Class) -> Result<Self, String> {
        // cuMemAlloc's memory, not cudarc's alloc_zeros: on a device with memory pools (the L4)
        // that is cuMemAllocAsync's, which NVENC refuses to register.
        let slice = moq_nvenc::cuda_alloc_zeros(stream, class.bytes())
            .map_err(|e| format!("cuMemAlloc: {e:?}"))?;
        Ok(Self(slice))
    }

    fn zero(&mut self, stream: &Arc<CudaStream>) -> Result<(), String> {
        stream
            .memset_zeros(&mut self.0)
            .map_err(|e| format!("cuMemsetD8: {e:?}"))?;
        stream.synchronize().map_err(|e| format!("{e:?}"))
    }
}

/// NVENC's sides and features, as its capabilities give them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Caps {
    /// The smallest encode sides.
    pub min: (u16, u16),
    /// The largest.
    pub max: (u32, u32),
    /// Temporal SVC: the watch rung's two layers.
    pub temporal_svc: bool,
}

/// One GPU, loaded: its CUDA context, NVENC's capabilities, and the surface pool.
pub struct Nvenc {
    pub ctx: Arc<CudaContext>,
    pub device: u32,
    pub name: String,
    pub driver: String,
    pub preset: String,
    preset_guid: GUID,
    pub caps: Caps,
    pool: Pool<GpuSurface>,
    /// NVML on this device, for the telemetry: None when it didn't load.
    gpu: Option<crate::nvml::Gpu>,
}

/// The driver's version, from `/proc/driver/nvidia/version` (its kernel module's line).
fn driver_version() -> String {
    std::fs::read_to_string("/proc/driver/nvidia/version")
        .ok()
        .and_then(|text| {
            text.lines()
                .find(|l| l.contains("Kernel Module"))
                .and_then(|l| {
                    l.split_whitespace()
                        .find(|w| {
                            w.chars().next().is_some_and(|c| c.is_ascii_digit()) && w.contains('.')
                        })
                        .map(str::to_owned)
                })
        })
        .unwrap_or_else(|| "unknown".into())
}

/// Loads NVENC on CUDA device `device` with `preset`: the error is the broker's `Unavailable`
/// reason. With `driver_dir`, the driver's libraries must be there (the broker's
/// `LD_LIBRARY_PATH`).
pub fn load(device: u32, driver_dir: Option<&Path>, preset: &str) -> Result<Nvenc, String> {
    let preset_guid = preset_guid(preset).ok_or_else(|| format!("no preset {preset}: p1 to p7"))?;
    if let Some(dir) = driver_dir
        && !dir.join("libcuda.so.1").exists()
    {
        return Err(format!(
            "no NVIDIA driver: {} holds no libcuda.so.1",
            dir.display()
        ));
    }
    if !moq_nvenc::cuda_present() {
        return Err("no NVIDIA driver: libcuda.so.1 can't be loaded".into());
    }
    Encoder::load().map_err(|e| format!("no NVIDIA driver: {e}"))?;
    let count = CudaContext::device_count().map_err(|e| format!("CUDA: {e:?}"))?;
    if i64::from(device) >= i64::from(count) {
        return Err(format!("no CUDA device {device} ({count} present)"));
    }
    let ctx =
        CudaContext::new(device as usize).map_err(|e| format!("no CUDA device {device}: {e:?}"))?;
    let name = ctx.name().unwrap_or_else(|_| "unknown".into());
    let probe = Encoder::initialize_with_cuda(ctx.clone())
        .map_err(|e| format!("NVENC on device {device}: {e}"))?;
    let nvenc = |e: moq_nvenc::EncodeError| format!("NVENC on device {device}: {e}");
    if !probe
        .get_encode_guids()
        .map_err(nvenc)?
        .contains(&NV_ENC_CODEC_H264_GUID)
    {
        return Err(format!("device {device} has no H.264 encoding"));
    }
    if !probe
        .get_profile_guids(NV_ENC_CODEC_H264_GUID)
        .map_err(nvenc)?
        .contains(&NV_ENC_H264_PROFILE_HIGH_GUID)
    {
        return Err(format!("device {device} has no H.264 High profile"));
    }
    if !probe
        .get_supported_input_formats(NV_ENC_CODEC_H264_GUID)
        .map_err(nvenc)?
        .contains(&INPUT)
    {
        return Err(format!("device {device} takes no ABGR input"));
    }
    let cap = |c: NV_ENC_CAPS| {
        probe
            .get_encode_caps(NV_ENC_CODEC_H264_GUID, c)
            .map_err(nvenc)
    };
    let side = |v: i32| u16::try_from(v.max(1)).unwrap_or(u16::MAX);
    let caps = Caps {
        min: (
            side(cap(NV_ENC_CAPS::NV_ENC_CAPS_WIDTH_MIN)?),
            side(cap(NV_ENC_CAPS::NV_ENC_CAPS_HEIGHT_MIN)?),
        ),
        max: (
            cap(NV_ENC_CAPS::NV_ENC_CAPS_WIDTH_MAX)?.max(0) as u32,
            cap(NV_ENC_CAPS::NV_ENC_CAPS_HEIGHT_MAX)?.max(0) as u32,
        ),
        temporal_svc: cap(NV_ENC_CAPS::NV_ENC_CAPS_SUPPORT_TEMPORAL_SVC)? != 0,
    };
    drop(probe);
    let gpu = ctx
        .uuid()
        .map_err(|e| format!("CUDA has no UUID for device {device}: {e:?}"))
        .and_then(|uuid| crate::nvml::Gpu::open(uuid.bytes.map(|b| b.to_ne_bytes()[0])))
        .inspect_err(|e| tracing::warn!("no GPU telemetry: {e}"))
        .ok();
    let pool = Pool::new(ctx.default_stream());
    Ok(Nvenc {
        ctx,
        device,
        name,
        driver: driver_version(),
        preset: preset.to_owned(),
        preset_guid,
        caps,
        pool,
        gpu,
    })
}

impl Nvenc {
    pub fn pool(&self) -> &Pool<GpuSurface> {
        &self.pool
    }

    /// The temporal layers a rung of `settings` gets: its own (at most [`MAX_LAYERS`]), or 1
    /// without temporal SVC.
    pub fn layers(&self, settings: &Settings) -> u8 {
        if self.caps.temporal_svc {
            settings.layers
        } else {
            1
        }
    }
}

impl Device for Nvenc {
    type Session = NvencSession;

    fn info(&self) -> DeviceInfo {
        DeviceInfo {
            backend: "nvenc",
            device: self.device,
            name: self.name.clone(),
            driver: self.driver.clone(),
            preset: Some(self.preset.clone()),
        }
    }

    fn session(self: &Arc<Self>, shared: Arc<Shared>) -> NvencSession {
        NvencSession {
            nvenc: self.clone(),
            shared,
        }
    }

    fn surfaces(&self) -> PoolStats {
        self.pool.stats()
    }

    fn usage(&self) -> Option<salsa_ipc::broker::GpuUsage> {
        self.gpu.as_ref().map(crate::nvml::Gpu::usage)
    }
}

/// One session's backend on NVENC.
pub struct NvencSession {
    nvenc: Arc<Nvenc>,
    shared: Arc<Shared>,
}

impl SessionBackend for NvencSession {
    fn shared(&self) -> &Arc<Shared> {
        &self.shared
    }
}

impl Backend for NvencSession {
    type Picture = NvencPicture;

    fn color(&self) -> VideoColor {
        COLOR
    }

    fn codec(&self) -> salsa_ipc::encode::VideoCodec {
        salsa_ipc::encode::VideoCodec::H264
    }

    fn picture(&mut self, _rung: Rung, geometry: Geometry) -> Result<NvencPicture, StreamError> {
        NvencPicture::new(self.nvenc.clone(), geometry)
    }

    fn encoder(&self) -> serde_json::Value {
        self.shared.encoder_json()
    }

    fn max_layers(&self) -> u8 {
        MAX_LAYERS
    }
}

/// Where a picture's surface is.
enum Held {
    /// Not registered: no NVENC session yet, or between sessions.
    Free(CudaSlice<u8>),
    /// Registered with the session and mapped.
    Registered(RegisteredResource<CudaSlice<u8>>),
    /// NVENC failed to let go of it: it is leaked, as it may still refer to it.
    Lost,
}

impl Held {
    /// The whole surface, to copy into; an error once it is lost.
    fn view_mut(&mut self) -> Result<CudaViewMut<'_, u8>, StreamError> {
        match self {
            Held::Free(slice) => Ok(slice.as_view_mut()),
            Held::Registered(r) => Ok(r.slice_mut()),
            Held::Lost => Err(StreamError::Encoder("the surface is lost".into())),
        }
    }
}

/// A started rung's NVENC session.
struct Live {
    session: Session,
    bitstream: Option<Bitstream>,
    settings: Settings,
}

/// A rung's picture on NVENC: its surface, its NVENC session, and its own CUDA stream.
pub struct NvencPicture {
    nvenc: Arc<Nvenc>,
    geometry: Geometry,
    class: Class,
    /// The encode sides: the coded picture's, padded up to NVENC's minimum.
    encode: (u32, u32),
    held: Held,
    live: Option<Live>,
    /// The Stream dropped the encoder: the next encode reconfigures or rebuilds it.
    stale: bool,
    stream: Arc<CudaStream>,
    scratch: Scratch,
}

fn encoder_error(what: &str) -> impl Fn(moq_nvenc::EncodeError) -> StreamError + '_ {
    move |e| StreamError::Encoder(format!("NVENC {what}: {e}"))
}

impl NvencPicture {
    fn new(nvenc: Arc<Nvenc>, geometry: Geometry) -> Result<Self, StreamError> {
        let min = nvenc.caps.min;
        let class = surface_class(&geometry, min)?;
        let (w, h) = padded(geometry.coded_width, geometry.coded_height, min);
        let encode = (u32::from(w), u32::from(h));
        let stream = nvenc
            .ctx
            .new_stream()
            .map_err(|e| StreamError::Encoder(format!("a CUDA stream: {e:?}")))?;
        let surface = nvenc.pool.take(class).map_err(StreamError::Encoder)?;
        Ok(Self {
            nvenc,
            geometry,
            class,
            encode,
            held: Held::Free(surface.0),
            live: None,
            stale: false,
            stream,
            scratch: Scratch::default(),
        })
    }

    /// Ends the NVENC session, unregistering the surface first.
    fn teardown(&mut self) -> Result<(), StreamError> {
        let held = std::mem::replace(&mut self.held, Held::Lost);
        self.held = match held {
            Held::Registered(r) => match r.into_slice() {
                Ok(slice) => Held::Free(slice),
                Err(e) => {
                    self.nvenc.pool.lost();
                    self.live = None;
                    return Err(StreamError::Encoder(format!(
                        "NVENC unregistering a surface: {e}"
                    )));
                }
            },
            other => other,
        };
        self.live = None;
        Ok(())
    }

    /// A new NVENC session for `settings`, with the surface registered.
    fn build(&mut self, settings: &Settings) -> Result<(), StreamError> {
        let nvenc = &self.nvenc;
        let encoder = Encoder::initialize_with_cuda(nvenc.ctx.clone())
            .map_err(|e| StreamError::Encoder(format!("NVENC: {e}")))?;
        let tuning = NV_ENC_TUNING_INFO::NV_ENC_TUNING_INFO_ULTRA_LOW_LATENCY;
        let base = encoder
            .get_preset_config(NV_ENC_CODEC_H264_GUID, nvenc.preset_guid, tuning)
            .map_err(encoder_error("preset"))?
            .presetCfg;
        let mut params =
            EncoderInitParams::new(NV_ENC_CODEC_H264_GUID, self.encode.0, self.encode.1);
        params
            .preset_guid(nvenc.preset_guid)
            .tuning_info(tuning)
            .framerate(30, 1)
            .enable_picture_type_decision()
            .config(config(base, settings, nvenc.layers(settings)));
        let session = encoder
            .start_session(INPUT, params)
            .map_err(encoder_error("session"))?;
        let Held::Free(slice) = std::mem::replace(&mut self.held, Held::Lost) else {
            return Err(StreamError::Encoder("the surface is lost".into()));
        };
        let pitch = self.class.pitch() as u32;
        match session.register_cuda_slice(pitch, slice) {
            Ok(r) => self.held = Held::Registered(r),
            Err(e) => {
                // The slice went with the failed registration.
                self.nvenc.pool.lost();
                return Err(StreamError::Encoder(format!(
                    "NVENC registering a surface: {e}"
                )));
            }
        }
        let bitstream = session
            .create_output_bitstream()
            .map_err(encoder_error("bitstream"))?;
        self.live = Some(Live {
            session,
            bitstream: Some(bitstream),
            settings: *settings,
        });
        self.stale = false;
        Ok(())
    }
}

impl NvencPicture {
    /// Copies rows `y0..y1` of `src`, a surface of this picture's class held on the GPU, into the
    /// surface (one `memcpy_dtod`: whole rows at the same pitch are contiguous). For `salsa gpu
    /// bench`, whose frames are prepared on the GPU.
    pub fn copy_rows(&mut self, src: &CudaSlice<u8>, y0: u32, y1: u32) -> Result<(), StreamError> {
        let pitch = self.class.pitch();
        let range = y0 as usize * pitch..y1 as usize * pitch;
        let from = src.slice(range.clone());
        self.stream
            .memcpy_dtod(&from, &mut self.held.view_mut()?.slice_mut(range))
            .map_err(|e| StreamError::Encoder(format!("cuMemcpyDtoD: {e:?}")))
    }

    pub fn class(&self) -> Class {
        self.class
    }
}

impl Drop for NvencPicture {
    fn drop(&mut self) {
        let _ = self.teardown();
        if let Held::Free(slice) = std::mem::replace(&mut self.held, Held::Lost) {
            self.nvenc.pool.give(self.class, GpuSurface(slice));
        }
    }
}

impl Picture for NvencPicture {
    fn geometry(&self) -> Geometry {
        self.geometry
    }

    /// Each damaged rect, widened as `salsa encode` widens it, is read from the memfd with
    /// `pread` (each pixel the mean of its f × f block on a scaled rung) and copied into the
    /// surface a row at a time.
    fn update(&mut self, memfd: &Memfd, damage: &[Rect]) -> Result<(), StreamError> {
        let g = self.geometry;
        let pitch = self.class.pitch();
        let stream = self.stream.clone();
        for rect in damage {
            let area = damage_area(&g, *rect);
            let x0 = area.0 as usize * 4;
            let held = &mut self.held;
            scale_rows(memfd, &g, area, &mut self.scratch, |py, rgba: &[u8]| {
                let at = py as usize * pitch + x0;
                stream
                    .memcpy_htod(rgba, &mut held.view_mut()?.slice_mut(at..at + rgba.len()))
                    .map_err(|e| StreamError::Encoder(format!("cuMemcpyHtoD: {e:?}")))
            })?;
        }
        Ok(())
    }

    fn has_encoder(&self) -> bool {
        self.live.is_some() && !self.stale
    }

    fn drop_encoder(&mut self) {
        self.stale = true;
    }

    fn encode(
        &mut self,
        settings: &Settings,
        at_ms: u64,
        key: bool,
    ) -> Result<Option<AccessUnit>, StreamError> {
        let mut force_idr = key;
        if self.stale
            && let Some(live) = self.live.as_mut()
        {
            // A level change: the same layers and QP floor at another bitrate is a
            // reconfigure and an IDR; anything else (the QP floor's rebuild) a new session.
            let same = live.settings.layers == settings.layers
                && live.settings.qp_floor == settings.qp_floor;
            if same && live.session.reconfigure(settings.bitrate).is_ok() {
                live.settings = *settings;
                self.stale = false;
                force_idr = true;
            } else {
                self.teardown()?;
            }
        } else if let Some(live) = self.live.as_mut()
            && live.settings.bitrate != settings.bitrate
        {
            // The edge's rate control: the same session retuned in place, with no IDR.
            // One NVENC refuses is rebuilt, as a level change's.
            if live.session.reconfigure(settings.bitrate).is_ok() {
                live.settings.bitrate = settings.bitrate;
            } else {
                self.teardown()?;
            }
        }
        if self.live.is_none() {
            self.build(settings)?;
            force_idr = true;
        }
        // The uploads are done before NVENC reads the surface.
        self.stream
            .synchronize()
            .map_err(|e| StreamError::Encoder(format!("CUDA: {e:?}")))?;
        let Held::Registered(input) = std::mem::replace(&mut self.held, Held::Lost) else {
            return Err(StreamError::Encoder("the surface isn't registered".into()));
        };
        let live = self.live.as_mut().expect("built above");
        let bitstream = live.bitstream.take().expect("returned after each encode");
        let submission = live
            .session
            .encode_picture(
                input,
                bitstream,
                EncodePictureParams {
                    input_timestamp: at_ms,
                    force_idr,
                },
            )
            .map_err(encoder_error("encoding"))?;
        let (data, input, bitstream) = submission.finish().map_err(encoder_error("encoding"))?;
        self.held = Held::Registered(input);
        live.bitstream = Some(bitstream);
        if data.is_empty() {
            return Ok(None);
        }
        let key = salsa_h264::nal::split(&data)
            .map(|nals| nals.iter().any(|n| n.kind() == salsa_h264::nal::kind::IDR))
            .unwrap_or(false);
        // At most two layers: the upper one is the droppable access units.
        let droppable = !key && salsa_h264::nal::droppable(&data);
        Ok(Some(AccessUnit {
            codec: key
                .then(|| salsa_encode::h264::codec_string(&data))
                .flatten(),
            droppable,
            data,
            key,
            layer: u8::from(droppable),
            qp: None,
        }))
    }
}
