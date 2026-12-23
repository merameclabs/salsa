//! rav1e, low latency. rav1enc IN.yuv W H OUT.ivf OUT.csv speed=10 [q=N | bitrate=BPS] threads=1
use codec_spike::*;
use rav1e::prelude::*;
use std::io::Write;
use std::time::Instant;

fn main() {
    let (pos, kv) = args();
    let (w, h): (usize, usize) = (pos[1].parse().unwrap(), pos[2].parse().unwrap());
    let get = |k: &str, d: usize| kv.get(k).map(|v| v.parse().unwrap()).unwrap_or(d);
    let mut enc = EncoderConfig::with_speed_preset(get("speed", 10) as u8);
    enc.width = w;
    enc.height = h;
    enc.time_base = Rational::new(1, 30);
    enc.bit_depth = 8;
    enc.chroma_sampling = ChromaSampling::Cs420;
    enc.pixel_range = PixelRange::Full;
    enc.low_latency = true;
    enc.min_key_frame_interval = 0;
    enc.max_key_frame_interval = 1 << 20;
    enc.switch_frame_interval = 0;
    enc.speed_settings.rdo_lookahead_frames = 1;
    enc.speed_settings.scene_detection_mode = SceneDetectionSpeed::None;
    enc.quantizer = get("q", 100);
    enc.bitrate = get("bitrate", 0) as i32;
    if enc.bitrate > 0 {
        enc.reservoir_frame_delay = Some(12);
    }
    let cfg = Config::new().with_encoder_config(enc).with_threads(get("threads", 1));
    let t_init = Instant::now();
    let mut ctx: Context<u8> = cfg.new_context().unwrap();
    let init_us = t_init.elapsed().as_micros();
    let mut input = std::io::BufReader::new(std::fs::File::open(&pos[0]).unwrap());
    let mut out = std::io::BufWriter::new(std::fs::File::create(&pos[3]).unwrap());
    let mut csv = std::io::BufWriter::new(std::fs::File::create(&pos[4]).unwrap());
    ivf_header(&mut out, b"AV01", w as u16, h as u16, 0);
    let mut buf = vec![0u8; w * h * 3 / 2];
    writeln!(csv, "frame,bytes,us,key,qp").unwrap();
    let (mut n, mut got) = (0u64, 0u64);
    let mut times = vec![];
    let mut pkts: Vec<(usize, bool)> = vec![];
    let mut drain = |ctx: &mut Context<u8>, out: &mut std::io::BufWriter<std::fs::File>, pkts: &mut Vec<(usize, bool)>, got: &mut u64| loop {
        match ctx.receive_packet() {
            Ok(p) => {
                ivf_frame(out, p.input_frameno, &p.data);
                pkts.push((p.data.len(), p.frame_type == FrameType::KEY));
                *got += 1;
            }
            Err(EncoderStatus::Encoded) => continue,
            Err(_) => break,
        }
    };
    let mut max_lag = 0;
    while read_exact_or_eof(&mut input, &mut buf) {
        let t = Instant::now();
        let mut f = ctx.new_frame();
        f.planes[0].copy_from_raw_u8(&buf[..w * h], w, 1);
        f.planes[1].copy_from_raw_u8(&buf[w * h..w * h * 5 / 4], w / 2, 1);
        f.planes[2].copy_from_raw_u8(&buf[w * h * 5 / 4..], w / 2, 1);
        ctx.send_frame(f).unwrap();
        n += 1;
        drain(&mut ctx, &mut out, &mut pkts, &mut got);
        times.push(t.elapsed().as_micros());
        max_lag = max_lag.max(n - got);
    }
    ctx.flush();
    drain(&mut ctx, &mut out, &mut pkts, &mut got);
    for (i, (bytes, key)) in pkts.iter().enumerate() {
        writeln!(csv, "{i},{bytes},{},{},0", times.get(i).copied().unwrap_or(0), *key as u8).unwrap();
    }
    eprintln!("init_us={init_us} frames={n} packets={got} max_lag_frames={max_lag} cpu_ms={:.0} maxrss_kb={}", cpu_ms(), max_rss_kb());
}
