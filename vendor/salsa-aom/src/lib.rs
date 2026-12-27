//! A safe encoder over libaom's real-time AV1 encoder, as `salsa encode` uses it: one picture in,
//! one temporal unit out, no lookahead; screen-content tools (palette); a bitrate retargeted as it
//! goes or a quantizer set for each picture; key frames only when asked; one to three temporal
//! layers (L1T1, L1T2, L1T3); and what each temporal unit decodes to, from the encoder's own
//! reconstruction.
//!
//! Every `unsafe` block is a call into libaom (`libaom-sys`'s bindings) on a context this crate
//! made and owns, with pointers that live for the call. `SALSA.md` says why the crate is here.

use std::ffi::CStr;
use std::os::raw::{c_int, c_uint, c_ulong};

use libaom_sys as aom;

/// How the stream's YUV maps to RGB, written in its sequence header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Color {
    /// Primaries BT.709, transfer sRGB, matrix BT.709, full range.
    Bt709Full,
    /// Primaries BT.709, transfer sRGB, matrix BT.601 (SMPTE 170M), limited range.
    Bt601Limited,
}

/// What an encoder is made with.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Config {
    /// The picture: even sides, at least 16.
    pub width: u32,
    pub height: u32,
    /// The pictures a second at most: the rate control's frame budget.
    pub fps: f32,
    /// The target, in bits a second.
    pub bitrate: u32,
    /// Temporal layers, 1 to 3.
    pub layers: u8,
    /// Worker threads, at least 1 (row multithreading).
    pub threads: u32,
    /// libaom's `cpu-used`, 7 to 11: faster and coarser as it rises.
    pub speed: u8,
    /// The rate control's quantizer range, each 0 to 63 ([`QUANTIZERS`]).
    pub min_quantizer: u8,
    pub max_quantizer: u8,
    pub color: Color,
}

/// One temporal unit: its OBUs in the low-overhead format, as a WebCodecs AV1 decoder takes them.
#[derive(Debug)]
pub struct TemporalUnit {
    pub data: Vec<u8>,
    pub key: bool,
    /// Its temporal layer, 0 for a key frame and the base layer.
    pub layer: u8,
    /// No later temporal unit refers to it: the top layer of a stream with layers.
    pub droppable: bool,
    /// The `qindex` it was coded at, 0 to 255 ([`step`]).
    pub qindex: u8,
}

/// The planes of a 4:2:0 picture, each row `stride` bytes apart.
#[derive(Clone, Copy)]
pub struct Planes<'a> {
    pub y: &'a [u8],
    pub u: &'a [u8],
    pub v: &'a [u8],
    /// The rows' strides: Y's, U's and V's.
    pub strides: (usize, usize, usize),
    pub width: usize,
    pub height: usize,
}

/// libaom's 64 quantizers (`rc_min_quantizer`, the per-picture quantizer): the `qindex` of each.
pub const QUANTIZERS: [u8; 64] = [
    0, 4, 8, 12, 16, 20, 24, 28, 32, 36, 40, 44, 48, 52, 56, 60, 64, 68, 72, 76, 80, 84, 88, 92,
    96, 100, 104, 108, 112, 116, 120, 124, 128, 132, 136, 140, 144, 148, 152, 156, 160, 164, 168,
    172, 176, 180, 184, 188, 192, 196, 200, 204, 208, 212, 216, 220, 224, 228, 232, 236, 240, 244,
    249, 255,
];

/// AV1's AC quantizer for 8-bit pictures at each `qindex` (the specification's `Ac_Qlookup`), in
/// eighths of a sample: [`step`] is this over 8.
const AC_Q: [u16; 256] = [
    4, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30,
    31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54,
    55, 56, 57, 58, 59, 60, 61, 62, 63, 64, 65, 66, 67, 68, 69, 70, 71, 72, 73, 74, 75, 76, 77, 78,
    79, 80, 81, 82, 83, 84, 85, 86, 87, 88, 89, 90, 91, 92, 93, 94, 95, 96, 97, 98, 99, 100, 101,
    102, 104, 106, 108, 110, 112, 114, 116, 118, 120, 122, 124, 126, 128, 130, 132, 134, 136, 138,
    140, 142, 144, 146, 148, 150, 152, 155, 158, 161, 164, 167, 170, 173, 176, 179, 182, 185, 188,
    191, 194, 197, 200, 203, 207, 211, 215, 219, 223, 227, 231, 235, 239, 243, 247, 251, 255, 260,
    265, 270, 275, 280, 285, 290, 295, 300, 305, 311, 317, 323, 329, 335, 341, 347, 353, 359, 366,
    373, 380, 387, 394, 401, 408, 416, 424, 432, 440, 448, 456, 465, 474, 483, 492, 501, 510, 520,
    530, 540, 550, 560, 571, 582, 593, 604, 615, 627, 639, 651, 663, 676, 689, 702, 715, 729, 743,
    757, 771, 786, 801, 816, 832, 848, 864, 881, 898, 915, 933, 951, 969, 988, 1007, 1026, 1046,
    1066, 1087, 1108, 1129, 1151, 1173, 1196, 1219, 1243, 1267, 1292, 1317, 1343, 1369, 1396, 1423,
    1451, 1479, 1508, 1537, 1567, 1597, 1628, 1660, 1692, 1725, 1759, 1793, 1828,
];

/// The quantizer's step at `qindex`, in samples.
pub fn step(qindex: u8) -> f64 {
    f64::from(AC_Q[usize::from(qindex)]) / 8.0
}

/// The stream's `seq_level_idx` for a `width` × `height` picture at up to 30 a second: the least
/// level of the AV1 specification's Annex A whose picture size and display rate hold it, as the
/// codec string names it (`av01.0.<idx>M.08`).
pub fn level_index(width: u32, height: u32) -> u8 {
    // (seq_level_idx, MaxPicSize, MaxHSize, MaxVSize, MaxDisplayRate)
    const LEVELS: [(u8, u64, u32, u32, u64); 10] = [
        (0, 147_456, 2048, 1152, 4_423_680),
        (1, 278_784, 2816, 1584, 8_363_520),
        (4, 665_856, 4352, 2448, 19_975_680),
        (5, 1_065_024, 5504, 3096, 31_950_720),
        (8, 2_359_296, 6144, 3456, 70_778_880),
        (9, 2_359_296, 6144, 3456, 141_557_760),
        (12, 8_912_896, 8192, 4352, 267_386_880),
        (13, 8_912_896, 8192, 4352, 534_773_760),
        (16, 35_651_584, 16384, 8704, 1_069_547_520),
        (17, 35_651_584, 16384, 8704, 2_139_095_040),
    ];
    let pixels = u64::from(width) * u64::from(height);
    LEVELS
        .iter()
        .find(|(_, size, w, h, rate)| {
            pixels <= *size && width <= *w && height <= *h && pixels * 30 <= *rate
        })
        .map_or(19, |l| l.0)
}

/// A libaom real-time encoder of one stream.
pub struct Encoder {
    ctx: aom::aom_codec_ctx_t,
    cfg: aom::aom_codec_enc_cfg_t,
    config: Config,
    /// Where the next picture is in the layers' pattern: 0 after a key frame.
    phase: u32,
    /// The last picture's presentation time, in ms.
    last_pts: Option<i64>,
    /// libaom's `cpu-used` as it was last set ([`Encoder::speed`]).
    speed: u8,
    /// The active map, once one was set ([`Encoder::set_active`]).
    active: Option<Vec<u8>>,
    /// The quantizer set for each picture, once one was.
    quantizer: Option<u8>,
}

// SAFETY: the context is this encoder's alone, and libaom keeps no thread-local state for it: it
// may move to another thread between calls. Every call takes `&mut self`.
unsafe impl Send for Encoder {}

/// libaom's `cpu-used` for every picture that isn't a key frame, at most ([`Encoder::speed`]).
pub const INTER_SPEED: u8 = 9;

/// A control with one `int` argument.
fn set(ctx: &mut aom::aom_codec_ctx_t, id: u32, value: c_int) -> Result<(), String> {
    // SAFETY: `ctx` is an initialized encoder context, and every control this is called with
    // takes one `int`.
    let res = unsafe { aom::aom_codec_control(ctx, id as c_int, value) };
    check(ctx, res, "a control")
}

/// The context's error, if `res` is one.
fn check(ctx: &aom::aom_codec_ctx_t, res: aom::aom_codec_err_t, what: &str) -> Result<(), String> {
    if res == aom::AOM_CODEC_OK {
        return Ok(());
    }
    // SAFETY: `ctx` is a context libaom initialized (or zeroed, for which it returns its static
    // text for the code); the strings it returns are NUL-terminated and outlive this call.
    let text = unsafe {
        let detail = aom::aom_codec_error_detail(ctx);
        let s = if detail.is_null() {
            aom::aom_codec_error(ctx)
        } else {
            detail
        };
        if s.is_null() {
            String::new()
        } else {
            CStr::from_ptr(s).to_string_lossy().into_owned()
        }
    };
    Err(format!("libaom, {what}: {text} ({res})"))
}

impl Encoder {
    /// A real-time encoder of `config`'s stream: CBR at its bitrate, no lookahead, no frames
    /// dropped, key frames only when asked, screen-content tools, and the cuts of coding tools
    /// that libwebrtc's real-time AV1 encoder makes.
    pub fn new(config: &Config) -> Result<Self, String> {
        let c = *config;
        if c.width < 16 || c.height < 16 || c.width % 2 != 0 || c.height % 2 != 0 {
            return Err(format!("a {} x {} picture", c.width, c.height));
        }
        if !(1..=3).contains(&c.layers) || c.threads == 0 || c.min_quantizer > c.max_quantizer {
            return Err(format!("a bad configuration: {c:?}"));
        }
        // SAFETY: the interface pointer is libaom's static one; `cfg` is plain data that
        // `aom_codec_enc_config_default` fills, and a zeroed one is a valid start for it.
        let (iface, mut cfg) = unsafe {
            let iface = aom::aom_codec_av1_cx();
            let mut cfg: aom::aom_codec_enc_cfg_t = std::mem::zeroed();
            let res = aom::aom_codec_enc_config_default(iface, &mut cfg, aom::AOM_USAGE_REALTIME);
            if res != aom::AOM_CODEC_OK {
                return Err(format!("libaom has no real-time configuration ({res})"));
            }
            (iface, cfg)
        };
        cfg.g_w = c.width;
        cfg.g_h = c.height;
        cfg.g_threads = c.threads;
        // Times are in ms.
        cfg.g_timebase.num = 1;
        cfg.g_timebase.den = 1000;
        cfg.g_lag_in_frames = 0;
        cfg.g_error_resilient = 0;
        cfg.g_pass = aom::AOM_RC_ONE_PASS;
        cfg.g_bit_depth = aom::AOM_BITS_8;
        cfg.g_input_bit_depth = 8;
        cfg.g_profile = 0;
        cfg.rc_end_usage = aom::AOM_CBR;
        cfg.rc_dropframe_thresh = 0;
        cfg.rc_resize_mode = 0;
        cfg.rc_target_bitrate = kbps(c.bitrate);
        cfg.rc_min_quantizer = c_uint::from(c.min_quantizer.min(63));
        cfg.rc_max_quantizer = c_uint::from(c.max_quantizer.min(63));
        cfg.rc_undershoot_pct = 50;
        cfg.rc_overshoot_pct = 50;
        cfg.rc_buf_initial_sz = 600;
        cfg.rc_buf_optimal_sz = 600;
        cfg.rc_buf_sz = 1000;
        cfg.kf_mode = aom::AOM_KF_DISABLED;
        // SAFETY: a zeroed context is what `aom_codec_enc_init_ver` expects to fill; `iface` and
        // `cfg` are valid for the call, which copies the configuration.
        let mut ctx: aom::aom_codec_ctx_t = unsafe { std::mem::zeroed() };
        let res = unsafe {
            aom::aom_codec_enc_init_ver(
                &mut ctx,
                iface,
                &cfg,
                0,
                aom::AOM_ENCODER_ABI_VERSION as c_int,
            )
        };
        if let Err(e) = check(&ctx, res, "making the encoder") {
            // SAFETY: libaom leaves a context whose init failed safe to destroy.
            unsafe { aom::aom_codec_destroy(&mut ctx) };
            return Err(e);
        }
        let mut encoder = Self {
            ctx,
            cfg,
            config: c,
            phase: 0,
            last_pts: None,
            speed: c.speed,
            active: None,
            quantizer: None,
        };
        encoder.controls()?;
        if c.layers > 1 {
            encoder.layers()?;
        }
        Ok(encoder)
    }

    /// The stream's settings: what a real-time screen stream wants, and the coding tools it
    /// does without.
    fn controls(&mut self) -> Result<(), String> {
        let (primaries, transfer) = (aom::AOM_CICP_CP_BT_709, aom::AOM_CICP_TC_SRGB);
        let (matrix, full) = match self.config.color {
            Color::Bt709Full => (aom::AOM_CICP_MC_BT_709, 1),
            Color::Bt601Limited => (aom::AOM_CICP_MC_BT_601, 0),
        };
        let controls: [(u32, c_int); 41] = [
            (aom::AOME_SET_CPUUSED, c_int::from(self.config.speed)),
            (aom::AV1E_SET_TUNE_CONTENT, aom::AOM_CONTENT_SCREEN as c_int),
            (aom::AV1E_SET_ENABLE_PALETTE, 1),
            (aom::AV1E_SET_ENABLE_INTRABC, 0),
            // Cyclic refresh: a still area is sharpened a part at a time.
            (aom::AV1E_SET_AQ_MODE, 3),
            (aom::AV1E_SET_ROW_MT, 1),
            (aom::AV1E_SET_COLOR_PRIMARIES, primaries as c_int),
            (aom::AV1E_SET_TRANSFER_CHARACTERISTICS, transfer as c_int),
            (aom::AV1E_SET_MATRIX_COEFFICIENTS, matrix as c_int),
            (aom::AV1E_SET_COLOR_RANGE, full),
            (aom::AV1E_SET_ENABLE_CDEF, 1),
            (aom::AV1E_SET_ENABLE_TPL_MODEL, 0),
            (aom::AV1E_SET_DELTAQ_MODE, 0),
            (aom::AV1E_SET_ENABLE_ORDER_HINT, 0),
            (aom::AOME_SET_MAX_INTRA_BITRATE_PCT, 300),
            (aom::AV1E_SET_COEFF_COST_UPD_FREQ, 3),
            (aom::AV1E_SET_MODE_COST_UPD_FREQ, 3),
            (aom::AV1E_SET_MV_COST_UPD_FREQ, 3),
            (aom::AV1E_SET_ENABLE_OBMC, 0),
            (aom::AV1E_SET_NOISE_SENSITIVITY, 0),
            (aom::AV1E_SET_ENABLE_WARPED_MOTION, 0),
            (aom::AV1E_SET_ENABLE_GLOBAL_MOTION, 0),
            (aom::AV1E_SET_ENABLE_REF_FRAME_MVS, 0),
            (aom::AV1E_SET_ENABLE_CFL_INTRA, 0),
            (aom::AV1E_SET_ENABLE_SMOOTH_INTRA, 0),
            (aom::AV1E_SET_ENABLE_ANGLE_DELTA, 0),
            (aom::AV1E_SET_ENABLE_FILTER_INTRA, 0),
            (aom::AV1E_SET_INTRA_DEFAULT_TX_ONLY, 1),
            (aom::AV1E_SET_DISABLE_TRELLIS_QUANT, 1),
            (aom::AV1E_SET_ENABLE_DIST_WTD_COMP, 0),
            (aom::AV1E_SET_ENABLE_DIFF_WTD_COMP, 0),
            (aom::AV1E_SET_ENABLE_DUAL_FILTER, 0),
            (aom::AV1E_SET_ENABLE_INTERINTRA_COMP, 0),
            (aom::AV1E_SET_ENABLE_INTERINTRA_WEDGE, 0),
            (aom::AV1E_SET_ENABLE_INTRA_EDGE_FILTER, 0),
            (aom::AV1E_SET_ENABLE_MASKED_COMP, 0),
            (aom::AV1E_SET_ENABLE_PAETH_INTRA, 0),
            (aom::AV1E_SET_ENABLE_QM, 0),
            (aom::AV1E_SET_ENABLE_RECT_PARTITIONS, 0),
            (aom::AV1E_SET_ENABLE_RESTORATION, 0),
            (aom::AV1E_SET_ENABLE_TX64, 0),
        ];
        for (id, value) in controls {
            set(&mut self.ctx, id, value)?;
        }
        set(&mut self.ctx, aom::AV1E_SET_ENABLE_SMOOTH_INTERINTRA, 0)?;
        set(&mut self.ctx, aom::AV1E_SET_MAX_REFERENCE_FRAMES, 3)
    }

    /// The temporal layers' rates: each layer's share of the target, and of the pictures.
    fn layers(&mut self) -> Result<(), String> {
        let n = usize::from(self.config.layers);
        // SAFETY: plain data, for which zero is a valid value of every field.
        let mut params: aom::aom_svc_params_t = unsafe { std::mem::zeroed() };
        params.number_spatial_layers = 1;
        params.number_temporal_layers = n as c_int;
        params.scaling_factor_num[0] = 1;
        params.scaling_factor_den[0] = 1;
        let target = self.cfg.rc_target_bitrate as c_int;
        // Cumulative: the base layer's, the base and middle layers', all.
        let (shares, factors): (&[c_int], &[c_int]) = match n {
            2 => (&[60, 100], &[2, 1]),
            _ => (&[50, 70, 100], &[4, 2, 1]),
        };
        for i in 0..n {
            params.max_quantizers[i] = self.cfg.rc_max_quantizer as c_int;
            params.min_quantizers[i] = self.cfg.rc_min_quantizer as c_int;
            params.layer_target_bitrate[i] = (target * shares[i] / 100).max(1);
            params.framerate_factor[i] = factors[i];
        }
        // SAFETY: the control takes a pointer to an `aom_svc_params_t`, which it copies.
        let res = unsafe {
            aom::aom_codec_control(
                &mut self.ctx,
                aom::AV1E_SET_SVC_PARAMS as c_int,
                &mut params as *mut aom::aom_svc_params_t,
            )
        };
        check(&self.ctx, res, "setting the layers")
    }

    /// Retargets the rate control to `bitrate` bits a second from the next picture, with no key
    /// frame.
    pub fn set_bitrate(&mut self, bitrate: u32) -> Result<(), String> {
        if bitrate == self.config.bitrate {
            return Ok(());
        }
        self.cfg.rc_target_bitrate = kbps(bitrate);
        // SAFETY: the context is initialized, and the configuration is the one it was made
        // with but for the bitrate.
        let res = unsafe { aom::aom_codec_enc_config_set(&mut self.ctx, &self.cfg) };
        check(&self.ctx, res, "setting the bitrate")?;
        self.config.bitrate = bitrate;
        if self.config.layers > 1 {
            self.layers()?;
        }
        Ok(())
    }

    /// Codes the next pictures at `quantizer` (0 to 63, [`QUANTIZERS`]), whatever the rate
    /// control would pick. libaom keeps the last one set: there is no return to its rate control
    /// short of a new encoder.
    pub fn set_quantizer(&mut self, quantizer: u8) -> Result<(), String> {
        let quantizer = quantizer.min(63);
        if self.quantizer == Some(quantizer) {
            return Ok(());
        }
        set(
            &mut self.ctx,
            aom::AV1E_SET_QUANTIZER_ONE_PASS,
            c_int::from(quantizer),
        )?;
        self.quantizer = Some(quantizer);
        Ok(())
    }

    /// Sets libaom's `cpu-used` for the next picture: the configuration's for a key frame, and
    /// no more than [`INTER_SPEED`] for any other.
    ///
    /// From speed 10 libaom's real-time encoder ends its search of a block's modes at the
    /// first that its model says needs no residual, and codes the block with none
    /// (`nonrd_aggressive_skip`): a moving picture's block was then shown as the picture
    /// before had it, in a superblock where two blocks had swapped black and white (one access
    /// unit in a hundred of a video with a clock in it). Nothing sets that apart from the
    /// speed. A key frame has no such search, and at speed 10 its screen-content settings make
    /// it a third of the bytes that speed 9 does, in half the time: so the speed follows the
    /// picture's kind.
    fn speed(&mut self, key: bool) -> Result<(), String> {
        let speed = match key {
            true => self.config.speed,
            false => self.config.speed.min(INTER_SPEED),
        };
        if speed != self.speed {
            set(&mut self.ctx, aom::AOME_SET_CPUUSED, c_int::from(speed))?;
            self.speed = speed;
        }
        Ok(())
    }

    /// The threads the next pictures are coded on: 1 to the configuration's `threads` (more are
    /// that many). libaom takes the change as it goes, with no key frame, and keeps the
    /// workers it started.
    ///
    /// A second thread shortens a picture's coding and adds to its cost: libaom readies every
    /// worker for every picture, whatever the picture has to code. At 1280 × 800 a typed key's
    /// picture took 0.5 ms of one core and 1.0 ms of two, in the same 0.5 ms; a dragged
    /// window's 2.4 ms and 3.0 ms, in 2.2 ms and 2.0 ms. A key frame's 30 ms are 20 on two.
    pub fn set_threads(&mut self, threads: u32) -> Result<(), String> {
        let threads = threads.clamp(1, self.config.threads);
        if self.cfg.g_threads == threads {
            return Ok(());
        }
        self.cfg.g_threads = threads;
        // SAFETY: the context is initialized, and the configuration is the one it was made
        // with but for the threads (and the bitrate, if that was retargeted).
        let res = unsafe { aom::aom_codec_enc_config_set(&mut self.ctx, &self.cfg) };
        check(&self.ctx, res, "setting the threads")
    }

    /// The threads the next picture is coded on ([`Encoder::set_threads`]).
    pub fn threads(&self) -> u32 {
        self.cfg.g_threads
    }

    /// The picture's 16 × 16 blocks, across and down: the size of [`Encoder::set_active`]'s map.
    pub fn blocks(&self) -> (usize, usize) {
        // As libaom counts them, from the picture's sides aligned to 8.
        let blocks = |side: u32| ((side.next_multiple_of(8) / 4 + 2) >> 2) as usize;
        (blocks(self.config.width), blocks(self.config.height))
    }

    /// Which 16 × 16 blocks the next pictures code (libaom's active map), row by row: a block
    /// that isn't active is skipped, and shows what the picture it refers to shows there. With a
    /// map set, libaom also codes every active block that differs from its reference, where
    /// without one it skips a block whose source didn't change since the last picture, however
    /// coarsely the reference shows it. A key frame codes every block whatever the map.
    ///
    /// libaom is given the map before each picture ([`Encoder::encode`]), not here: it keeps the
    /// map in its segmentation, which a picture's skipped blocks are taken out of as it is
    /// coded (at [`INTER_SPEED`]; at speed 10 they stayed), so that the picture after it
    /// coded every block.
    pub fn set_active(&mut self, active: &[bool]) -> Result<(), String> {
        let (cols, rows) = self.blocks();
        if active.len() != cols * rows {
            return Err(format!(
                "an active map of {} blocks for {cols} x {rows}",
                active.len()
            ));
        }
        self.active = Some(active.iter().map(|a| u8::from(*a)).collect());
        Ok(())
    }

    /// Gives libaom the active map, if one was set.
    fn give_active(&mut self) -> Result<(), String> {
        let (cols, rows) = self.blocks();
        let Some(map) = self.active.as_mut() else {
            return Ok(());
        };
        let mut arg = aom::aom_active_map_t {
            active_map: map.as_mut_ptr(),
            rows: rows as c_uint,
            cols: cols as c_uint,
        };
        // SAFETY: the control takes a pointer to an `aom_active_map_t` whose map holds
        // `rows` × `cols` bytes, which it copies before it returns.
        let res = unsafe {
            aom::aom_codec_control(
                &mut self.ctx,
                aom::AOME_SET_ACTIVEMAP as c_int,
                &mut arg as *mut aom::aom_active_map_t,
            )
        };
        check(&self.ctx, res, "setting the active map")
    }

    /// The quantizer set for each picture, if one was ([`Encoder::set_quantizer`]).
    pub fn quantizer(&self) -> Option<u8> {
        self.quantizer
    }

    /// The configuration it runs with now.
    pub fn config(&self) -> &Config {
        &self.config
    }

    /// The layer of the next picture and what it refers to and refreshes, by its place in the
    /// pattern: L1T2 is 0 1 0 1, L1T3 is 0 2 1 2. Buffer 0 holds the base layer's last picture
    /// and buffer 1 the middle layer's; a top-layer picture refreshes nothing.
    fn place(&mut self, key: bool) -> Result<(u8, bool), String> {
        if self.config.layers == 1 {
            return Ok((0, false));
        }
        if key {
            self.phase = 0;
        }
        // SAFETY: plain data, for which zero is a valid value of every field.
        let mut refs: aom::aom_svc_ref_frame_config_t = unsafe { std::mem::zeroed() };
        // Only LAST is referred to, and it is buffer 0 unless said otherwise.
        refs.reference[0] = 1;
        let layer = if self.config.layers == 2 {
            (self.phase % 2) as u8
        } else {
            match self.phase % 4 {
                0 => 0,
                2 => 1,
                _ => 2,
            }
        };
        let top = self.config.layers - 1;
        if layer == 0 {
            refs.refresh[0] = 1;
        } else if layer < top {
            refs.refresh[1] = 1;
        } else if self.config.layers == 3 && self.phase % 4 == 3 {
            // The second top-layer picture follows the middle layer's.
            refs.ref_idx[0] = 1;
        }
        let mut id = aom::aom_svc_layer_id_t {
            spatial_layer_id: 0,
            temporal_layer_id: c_int::from(layer),
        };
        // SAFETY: each control takes a pointer to its struct, which it copies.
        let res = unsafe {
            aom::aom_codec_control(
                &mut self.ctx,
                aom::AV1E_SET_SVC_LAYER_ID as c_int,
                &mut id as *mut aom::aom_svc_layer_id_t,
            )
        };
        check(&self.ctx, res, "setting the layer")?;
        let res = unsafe {
            aom::aom_codec_control(
                &mut self.ctx,
                aom::AV1E_SET_SVC_REF_FRAME_CONFIG as c_int,
                &mut refs as *mut aom::aom_svc_ref_frame_config_t,
            )
        };
        check(&self.ctx, res, "setting the layer's references")?;
        Ok((layer, layer == top))
    }

    /// Encodes `picture` (4:2:0, the configuration's size) shown at `at_ms`: a key frame if
    /// `key`, and its first always.
    pub fn encode(
        &mut self,
        picture: Planes<'_>,
        at_ms: u64,
        key: bool,
    ) -> Result<TemporalUnit, String> {
        let (w, h) = (self.config.width as usize, self.config.height as usize);
        let (sy, su, sv) = picture.strides;
        let holds = |plane: &[u8], stride: usize, w: usize, h: usize| {
            stride >= w && plane.len() >= (h - 1) * stride + w
        };
        if (picture.width, picture.height) != (w, h)
            || !holds(picture.y, sy, w, h)
            || !holds(picture.u, su, w / 2, h / 2)
            || !holds(picture.v, sv, w / 2, h / 2)
        {
            return Err("a picture that isn't the encoder's size".into());
        }
        let key = key || self.last_pts.is_none();
        self.speed(key)?;
        self.give_active()?;
        let (layer, droppable) = self.place(key)?;
        // SAFETY: plain data, for which zero is a valid value of every field.
        let mut image: aom::aom_image_t = unsafe { std::mem::zeroed() };
        image.fmt = aom::AOM_IMG_FMT_I420;
        image.w = w as c_uint;
        image.h = h as c_uint;
        image.d_w = w as c_uint;
        image.d_h = h as c_uint;
        image.bit_depth = 8;
        image.x_chroma_shift = 1;
        image.y_chroma_shift = 1;
        image.bps = 12;
        // libaom reads the planes and never writes them: the pointers are `*mut` only in C.
        image.planes = [
            picture.y.as_ptr().cast_mut(),
            picture.u.as_ptr().cast_mut(),
            picture.v.as_ptr().cast_mut(),
        ];
        image.stride = [sy as c_int, su as c_int, sv as c_int];
        // Presentation times rise with each picture.
        let pts = (at_ms as i64).max(self.last_pts.map_or(0, |p| p + 1));
        let duration = (1000.0 / self.config.fps.max(1.0)).round().max(1.0) as c_ulong;
        let flags = if key { aom::AOM_EFLAG_FORCE_KF } else { 0 };
        // SAFETY: the context is initialized; `image` describes planes that hold `w` × `h`
        // samples at its strides (checked above) and outlive the call, which copies them.
        let res = unsafe {
            aom::aom_codec_encode(
                &mut self.ctx,
                &image,
                pts,
                duration,
                flags as aom::aom_enc_frame_flags_t,
            )
        };
        check(&self.ctx, res, "encoding")?;
        self.last_pts = Some(pts);
        let mut data = Vec::new();
        let mut is_key = false;
        let mut iter: aom::aom_codec_iter_t = std::ptr::null();
        loop {
            // SAFETY: the context is initialized and `iter` is the iterator libaom keeps for
            // this loop; a packet it returns is valid until the next call on the context.
            let packet = unsafe { aom::aom_codec_get_cx_data(&mut self.ctx, &mut iter) };
            if packet.is_null() {
                break;
            }
            // SAFETY: a non-null packet is a valid `aom_codec_cx_pkt_t`; a frame packet's
            // buffer holds `sz` bytes.
            unsafe {
                if (*packet).kind == aom::AOM_CODEC_CX_FRAME_PKT {
                    let frame = (*packet).data.frame;
                    data.extend_from_slice(std::slice::from_raw_parts(
                        frame.buf.cast::<u8>(),
                        frame.sz,
                    ));
                    is_key |= frame.flags & aom::AOM_FRAME_IS_KEY != 0;
                }
            }
        }
        if data.is_empty() {
            return Err("libaom made no temporal unit of a picture".into());
        }
        let mut qindex: c_int = 0;
        // SAFETY: the control takes a pointer to an `int`, which it writes.
        let res = unsafe {
            aom::aom_codec_control(
                &mut self.ctx,
                aom::AOME_GET_LAST_QUANTIZER as c_int,
                &mut qindex as *mut c_int,
            )
        };
        check(&self.ctx, res, "reading the quantizer")?;
        self.phase = self.phase.wrapping_add(1);
        Ok(TemporalUnit {
            data,
            key: is_key,
            layer: if is_key { 0 } else { layer },
            droppable: droppable && !is_key,
            qindex: qindex.clamp(0, 255) as u8,
        })
    }

    /// What the last temporal unit decodes to: the encoder's own reconstruction of it, which
    /// every decoder's is, sample for sample, when the temporal unit is one that later ones
    /// refer to. (Of a droppable one libaom keeps the picture before its loop filters, which no
    /// decoder shows.) None before the first.
    pub fn shown(&mut self) -> Option<Planes<'_>> {
        self.last_pts?;
        // SAFETY: plain data, for which zero is a valid value of every field.
        let mut image: aom::aom_image_t = unsafe { std::mem::zeroed() };
        // SAFETY: the control takes a pointer to an `aom_image_t` and fills it with pointers
        // into the encoder's own frame buffer.
        let res = unsafe {
            aom::aom_codec_control(
                &mut self.ctx,
                aom::AV1_GET_NEW_FRAME_IMAGE as c_int,
                &mut image as *mut aom::aom_image_t,
            )
        };
        if res != aom::AOM_CODEC_OK
            || image.fmt != aom::AOM_IMG_FMT_I420
            || image.planes.iter().any(|p| p.is_null())
            || image.stride.iter().any(|s| *s <= 0)
        {
            return None;
        }
        let (w, h) = (image.d_w as usize, image.d_h as usize);
        if w < 2 || h < 2 {
            return None;
        }
        let strides = (
            image.stride[0] as usize,
            image.stride[1] as usize,
            image.stride[2] as usize,
        );
        let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
        if strides.0 < w || strides.1 < cw || strides.2 < cw {
            return None;
        }
        // SAFETY: libaom's frame buffer holds `d_h` rows of `stride` bytes for the luma plane
        // and `⌈d_h / 2⌉` for each chroma plane, of which the last needs only its `width`
        // samples. The buffer lives until the next call on the context, which the returned
        // borrow of `self` forbids.
        let planes = unsafe {
            Planes {
                y: std::slice::from_raw_parts(image.planes[0], (h - 1) * strides.0 + w),
                u: std::slice::from_raw_parts(image.planes[1], (ch - 1) * strides.1 + cw),
                v: std::slice::from_raw_parts(image.planes[2], (ch - 1) * strides.2 + cw),
                strides,
                width: w,
                height: h,
            }
        };
        Some(planes)
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        // SAFETY: the context was initialized by `aom_codec_enc_init_ver` and is destroyed once.
        unsafe { aom::aom_codec_destroy(&mut self.ctx) };
    }
}

/// A decoded picture: 4:2:0, 8 bits, its planes packed (each row its width).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decoded {
    pub width: usize,
    pub height: usize,
    pub y: Vec<u8>,
    pub u: Vec<u8>,
    pub v: Vec<u8>,
    /// What its sequence header says of its colour, as CICP numbers: the primaries, the
    /// transfer and the matrix; and whether it is full range.
    pub primaries: u32,
    pub transfer: u32,
    pub matrix: u32,
    pub full_range: bool,
    /// Its temporal layer.
    pub layer: u8,
}

/// libaom's AV1 decoder, for checking a stream: Salsa's tests and its development tools decode
/// with it what the encoder made. `salsa encode` itself decodes nothing.
pub struct Decoder {
    ctx: aom::aom_codec_ctx_t,
}

// SAFETY: as [`Encoder`]'s: the context is the decoder's alone, and every call takes `&mut self`.
unsafe impl Send for Decoder {}

impl Decoder {
    pub fn new() -> Result<Self, String> {
        let cfg = aom::aom_codec_dec_cfg_t {
            threads: 1,
            w: 0,
            h: 0,
            allow_lowbitdepth: 1,
        };
        // SAFETY: a zeroed context is what `aom_codec_dec_init_ver` expects to fill; the
        // interface pointer is libaom's static one, and it copies the configuration.
        let mut ctx: aom::aom_codec_ctx_t = unsafe { std::mem::zeroed() };
        let res = unsafe {
            aom::aom_codec_dec_init_ver(
                &mut ctx,
                aom::aom_codec_av1_dx(),
                &cfg,
                0,
                aom::AOM_DECODER_ABI_VERSION as c_int,
            )
        };
        if let Err(e) = check(&ctx, res, "making the decoder") {
            // SAFETY: libaom leaves a context whose init failed safe to destroy.
            unsafe { aom::aom_codec_destroy(&mut ctx) };
            return Err(e);
        }
        Ok(Self { ctx })
    }

    /// Decodes one temporal unit: the picture it shows, or an error if it doesn't decode (a
    /// reference it needs was never decoded, or it isn't AV1).
    pub fn decode(&mut self, data: &[u8]) -> Result<Decoded, String> {
        // SAFETY: the context is initialized; `data` holds `data.len()` bytes for the call.
        let res = unsafe {
            aom::aom_codec_decode(
                &mut self.ctx,
                data.as_ptr(),
                data.len(),
                std::ptr::null_mut(),
            )
        };
        check(&self.ctx, res, "decoding")?;
        let mut iter: aom::aom_codec_iter_t = std::ptr::null();
        let mut shown = None;
        loop {
            // SAFETY: the context is initialized and `iter` is libaom's iterator for this loop.
            let image = unsafe { aom::aom_codec_get_frame(&mut self.ctx, &mut iter) };
            if image.is_null() {
                break;
            }
            // SAFETY: a non-null image is a valid `aom_image_t` until the next call on the
            // context.
            shown = Some(unsafe { *image });
        }
        let image = shown.ok_or("a temporal unit that shows no picture")?;
        if image.fmt != aom::AOM_IMG_FMT_I420 || image.bit_depth != 8 {
            return Err("a picture that isn't 8-bit 4:2:0".into());
        }
        let (w, h) = (image.d_w as usize, image.d_h as usize);
        let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
        let plane = |i: usize, w: usize, h: usize| -> Vec<u8> {
            let stride = image.stride[i] as usize;
            let mut out = Vec::with_capacity(w * h);
            for row in 0..h {
                // SAFETY: plane `i` of a decoded image holds `h` rows of `stride` bytes, of
                // which the first `w` are the picture's; the image is valid until the next
                // call on the context, after this function returns.
                out.extend_from_slice(unsafe {
                    std::slice::from_raw_parts(image.planes[i].add(row * stride), w)
                });
            }
            out
        };
        Ok(Decoded {
            width: w,
            height: h,
            y: plane(0, w, h),
            u: plane(1, cw, ch),
            v: plane(2, cw, ch),
            primaries: image.cp,
            transfer: image.tc,
            matrix: image.mc,
            full_range: image.range == aom::AOM_CR_FULL_RANGE,
            layer: image.temporal_id.clamp(0, 7) as u8,
        })
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        // SAFETY: the context was initialized by `aom_codec_dec_init_ver` and is destroyed once.
        unsafe { aom::aom_codec_destroy(&mut self.ctx) };
    }
}

/// libaom's bitrates are in kbit/s, at least 1.
fn kbps(bitrate: u32) -> c_uint {
    (bitrate / 1000).max(1)
}

/// libaom's version, as it names itself.
pub fn version() -> String {
    // SAFETY: a static NUL-terminated string.
    unsafe { CStr::from_ptr(aom::aom_codec_version_str()) }
        .to_string_lossy()
        .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(layers: u8) -> Config {
        Config {
            width: 320,
            height: 192,
            fps: 30.0,
            bitrate: 1_000_000,
            layers,
            threads: 1,
            speed: 10,
            min_quantizer: 0,
            max_quantizer: 63,
            color: Color::Bt709Full,
        }
    }

    /// A picture of text-like edges over noise, both new with each `n`: nothing in it is the
    /// last one moved.
    fn picture(n: usize) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        let (w, h) = (320, 192);
        let mut seed = 0x9e37_79b9_u32.wrapping_mul(n as u32 + 1);
        let y = (0..w * h)
            .map(|i| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let noise = (seed >> 24) as u8 / 4;
                if ((i % w) / 4 + (i / w) / 8 + n) % 3 == 0 {
                    190 + noise
                } else {
                    20 + noise
                }
            })
            .collect();
        (y, vec![128; w * h / 4], vec![128; w * h / 4])
    }

    fn planes<'a>(p: &'a (Vec<u8>, Vec<u8>, Vec<u8>)) -> Planes<'a> {
        Planes {
            y: &p.0,
            u: &p.1,
            v: &p.2,
            strides: (320, 160, 160),
            width: 320,
            height: 192,
        }
    }

    #[test]
    fn the_first_temporal_unit_is_a_key_frame_and_the_rest_arent_unless_asked() {
        let mut e = Encoder::new(&config(1)).unwrap();
        assert!(e.shown().is_none());
        let mut keys = Vec::new();
        for n in 0..6 {
            let p = picture(n);
            let tu = e.encode(planes(&p), n as u64 * 33, n == 4).unwrap();
            assert!(!tu.data.is_empty());
            assert_eq!((tu.layer, tu.droppable), (0, false));
            keys.push(tu.key);
            // A key frame begins with a temporal delimiter and the sequence header.
            if tu.key {
                assert_eq!(tu.data[0] >> 3 & 0xf, 2, "a temporal delimiter OBU");
                assert_eq!(tu.data[2] >> 3 & 0xf, 1, "a sequence header OBU");
            }
            let shown = e.shown().expect("its reconstruction");
            assert_eq!((shown.width, shown.height), (320, 192));
        }
        assert_eq!(keys, [true, false, false, false, true, false]);
    }

    #[test]
    fn the_reconstruction_is_close_to_the_picture() {
        let mut e = Encoder::new(&config(1)).unwrap();
        e.set_quantizer(8).unwrap();
        let p = picture(0);
        let tu = e.encode(planes(&p), 0, true).unwrap();
        assert_eq!(tu.qindex, QUANTIZERS[8]);
        let shown = e.shown().unwrap();
        let mut sse = 0u64;
        for y in 0..192 {
            for x in 0..320 {
                let d = i64::from(shown.y[y * shown.strides.0 + x]) - i64::from(p.0[y * 320 + x]);
                sse += (d * d) as u64;
            }
        }
        assert!(sse / (320 * 192) < 12, "MSE {}", sse / (320 * 192));
    }

    #[test]
    fn a_quantizer_set_is_the_one_each_picture_is_coded_at() {
        let mut e = Encoder::new(&config(1)).unwrap();
        let mut sizes = Vec::new();
        for (n, q) in [(0, 20u8), (1, 20), (2, 50), (3, 50), (4, 10)] {
            e.set_quantizer(q).unwrap();
            let p = picture(n);
            let tu = e.encode(planes(&p), n as u64 * 33, false).unwrap();
            assert_eq!(tu.qindex, QUANTIZERS[usize::from(q)]);
            sizes.push(tu.data.len());
        }
        assert!(sizes[2] < sizes[1], "coarser is smaller: {sizes:?}");
        assert!(sizes[4] > sizes[3], "finer is larger: {sizes:?}");
        assert_eq!(e.quantizer(), Some(10));
    }

    #[test]
    fn the_bitrate_is_retargeted_with_no_key_frame() {
        let mut e = Encoder::new(&config(1)).unwrap();
        let mut bytes = [0usize; 2];
        for n in 0..120 {
            if n == 60 {
                e.set_bitrate(100_000).unwrap();
                assert_eq!(e.config().bitrate, 100_000);
            }
            let p = picture(n * 7);
            let tu = e.encode(planes(&p), n as u64 * 33, false).unwrap();
            assert_eq!(tu.key, n == 0);
            if n >= 10 {
                bytes[n / 60] += tu.data.len();
            }
        }
        assert!(bytes[1] * 3 < bytes[0], "{bytes:?}");
    }

    #[test]
    fn three_layers_go_0_2_1_2_and_the_top_one_is_droppable() {
        let mut e = Encoder::new(&config(3)).unwrap();
        let mut got = Vec::new();
        for n in 0..9 {
            let p = picture(n);
            let tu = e.encode(planes(&p), n as u64 * 33, n == 6).unwrap();
            got.push((tu.layer, tu.droppable, tu.key));
        }
        let l = |layer, droppable| (layer, droppable, false);
        assert_eq!(
            got,
            [
                (0, false, true),
                l(2, true),
                l(1, false),
                l(2, true),
                l(0, false),
                l(2, true),
                // A key frame starts the pattern again.
                (0, false, true),
                l(2, true),
                l(1, false),
            ]
        );
        let mut e = Encoder::new(&config(2)).unwrap();
        let layers: Vec<u8> = (0..4)
            .map(|n| {
                let p = picture(n);
                e.encode(planes(&p), n as u64 * 33, false).unwrap().layer
            })
            .collect();
        assert_eq!(layers, [0, 1, 0, 1]);
    }

    /// What the encoder says a temporal unit decodes to is what a decoder decodes it to; and a
    /// stream of three layers decodes with its top layer missed, and with its middle one too.
    /// The threads change from one picture to the next, both ways, with no key frame, and a
    /// decoder shows each picture as the encoder's reconstruction has it; they are never more
    /// than the configuration's.
    #[test]
    fn the_threads_change_as_the_stream_goes() {
        let mut e = Encoder::new(&Config {
            threads: 2,
            ..config(1)
        })
        .unwrap();
        assert_eq!(e.threads(), 2);
        let mut d = Decoder::new().unwrap();
        for (n, threads) in [2, 1, 1, 2, 1, 2, 2, 1].into_iter().enumerate() {
            e.set_threads(threads).unwrap();
            assert_eq!(e.threads(), threads);
            let p = picture(n);
            // (A key frame in the middle, on two threads after one.)
            let tu = e.encode(planes(&p), n as u64 * 33, n == 5).unwrap();
            assert_eq!(tu.key, n == 0 || n == 5, "picture {n}");
            let decoded = d.decode(&tu.data).unwrap();
            let shown = e.shown().unwrap();
            for row in 0..192 {
                assert_eq!(
                    decoded.y[row * 320..(row + 1) * 320],
                    shown.y[row * shown.strides.0..row * shown.strides.0 + 320],
                    "picture {n} on {threads}, row {row}"
                );
            }
        }
        e.set_threads(8).unwrap();
        assert_eq!(e.threads(), 2);
        e.set_threads(0).unwrap();
        assert_eq!(e.threads(), 1);
    }

    #[test]
    fn a_decoder_shows_the_reconstruction_and_takes_missed_layers() {
        let mut e = Encoder::new(&config(3)).unwrap();
        let mut all = Decoder::new().unwrap();
        let mut units = Vec::new();
        for n in 0..12 {
            let p = picture(n);
            let tu = e.encode(planes(&p), n as u64 * 33, false).unwrap();
            let decoded = all.decode(&tu.data).unwrap();
            assert_eq!(decoded.layer, tu.layer);
            assert_eq!(
                (decoded.primaries, decoded.transfer, decoded.matrix),
                (1, 13, 1)
            );
            assert!(decoded.full_range);
            if tu.droppable {
                // libaom doesn't finish a picture nothing refers to (its loop filters): what it
                // holds of one is near what a decoder shows, not it.
                units.push((tu, decoded));
                continue;
            }
            let shown = e.shown().unwrap();
            for row in 0..192 {
                assert_eq!(
                    decoded.y[row * 320..(row + 1) * 320],
                    shown.y[row * shown.strides.0..row * shown.strides.0 + 320],
                    "picture {n}, row {row}"
                );
            }
            for row in 0..96 {
                assert_eq!(
                    decoded.u[row * 160..(row + 1) * 160],
                    shown.u[row * shown.strides.1..row * shown.strides.1 + 160]
                );
            }
            units.push((tu, decoded));
        }
        for top in [1u8, 0] {
            let mut d = Decoder::new().unwrap();
            for (tu, whole) in units.iter().filter(|(tu, _)| tu.layer <= top) {
                assert_eq!(&d.decode(&tu.data).unwrap(), whole, "layers up to {top}");
            }
        }
        // But not with a reference missed: the base layer's.
        let mut d = Decoder::new().unwrap();
        d.decode(&units[0].0.data).unwrap();
        let after_missed_base = &units[5];
        assert_eq!(after_missed_base.0.layer, 2);
        let got = d.decode(&after_missed_base.0.data);
        assert!(got.is_err() || got.as_ref() != Ok(&after_missed_base.1));
        // BT.601 at limited range is said too.
        let mut e = Encoder::new(&Config {
            color: Color::Bt601Limited,
            ..config(1)
        })
        .unwrap();
        let p = picture(0);
        let tu = e.encode(planes(&p), 0, true).unwrap();
        let decoded = Decoder::new().unwrap().decode(&tu.data).unwrap();
        assert_eq!((decoded.matrix, decoded.full_range), (6, false));
        assert!(Decoder::new().unwrap().decode(&[1, 2, 3]).is_err());
    }

    /// With an active map, a still picture coded again at a finer quantizer is sharpened in its
    /// active blocks and skipped in the others, a step of the quantizer at a time. (Steps of 16
    /// quantizers: at the speed of the pictures that aren't key frames, [`INTER_SPEED`], libaom
    /// codes nothing for a step of 12 from a coarse quantizer, 60 to 48, where at speed 10 it
    /// did.)
    #[test]
    fn an_active_map_says_which_blocks_a_picture_codes() {
        let p = picture(3);
        let mse = |shown: Planes<'_>, rows: std::ops::Range<usize>| {
            let mut sse = 0u64;
            for y in rows.clone() {
                for x in 0..320 {
                    let d =
                        i64::from(shown.y[y * shown.strides.0 + x]) - i64::from(p.0[y * 320 + x]);
                    sse += (d * d) as u64;
                }
            }
            sse as f64 / (rows.len() * 320) as f64
        };
        let halves = |e: &mut Encoder| {
            let shown = e.shown().unwrap();
            (mse(shown, 0..96), mse(shown, 96..192))
        };
        let mut e = Encoder::new(&config(1)).unwrap();
        assert_eq!(e.blocks(), (20, 12));
        e.set_quantizer(60).unwrap();
        e.encode(planes(&p), 0, true).unwrap();
        let mut last = halves(&mut e);
        // The top half's blocks alone.
        let active: Vec<bool> = (0..20 * 12).map(|i| i / 20 < 6).collect();
        e.set_active(&active).unwrap();
        let first = last;
        for (n, quantizer) in [44u8, 28, 12].into_iter().enumerate() {
            e.set_quantizer(quantizer).unwrap();
            let tu = e.encode(planes(&p), 33 * (n as u64 + 1), false).unwrap();
            assert!(!tu.key);
            let now = halves(&mut e);
            assert!(
                now.0 < last.0 * 0.8,
                "quantizer {quantizer}: the active half {last:?} to {now:?}"
            );
            // The other half is skipped: it shows what it showed, but for what the loop
            // filters do at its edge with the half that changed.
            assert!(
                (now.1 - first.1).abs() < first.1 * 0.05,
                "quantizer {quantizer}: the other half {first:?} to {now:?}"
            );
            last = now;
        }
        assert!(last.0 < 8.0, "{last:?}");
        // A key frame codes every block whatever the map.
        e.encode(planes(&p), 400, true).unwrap();
        let key = halves(&mut e);
        assert!(key.1 < 8.0 && key.0 < 8.0, "{key:?}");
        assert!(e.set_active(&[true; 7]).is_err());
    }

    #[test]
    fn bad_pictures_and_configurations_are_refused() {
        assert!(
            Encoder::new(&Config {
                width: 15,
                ..config(1)
            })
            .is_err()
        );
        assert!(
            Encoder::new(&Config {
                height: 191,
                ..config(1)
            })
            .is_err()
        );
        assert!(
            Encoder::new(&Config {
                layers: 4,
                ..config(1)
            })
            .is_err()
        );
        assert!(
            Encoder::new(&Config {
                threads: 0,
                ..config(1)
            })
            .is_err()
        );
        let mut e = Encoder::new(&config(1)).unwrap();
        let p = picture(0);
        let short = Planes {
            y: &p.0[..100],
            ..planes(&p)
        };
        assert!(e.encode(short, 0, true).is_err());
        let other = Planes {
            width: 318,
            ..planes(&p)
        };
        assert!(e.encode(other, 0, true).is_err());
    }

    #[test]
    fn steps_and_levels() {
        assert_eq!(step(0), 0.5);
        assert_eq!(step(255), 228.5);
        assert!((0..255u8).all(|q| step(q) < step(q + 1)));
        assert_eq!(QUANTIZERS.len(), 64);
        assert_eq!(level_index(1280, 800), 5);
        assert_eq!(level_index(1920, 1080), 8);
        assert_eq!(level_index(3840, 2160), 12);
        assert_eq!(level_index(640, 360), 1);
        assert_eq!(level_index(256, 144), 0);
        assert!(version().starts_with('v') || version().chars().next().unwrap().is_ascii_digit());
    }
}
