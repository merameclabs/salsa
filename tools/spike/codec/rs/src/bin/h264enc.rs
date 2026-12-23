//! OpenH264 as `salsa encode` configures it (crates/salsa-encode/src/h264.rs), frame in, access unit out.
//! h264enc IN.yuv W H OUT.h264 OUT.csv [bitrate=BPS] [qp=N] [layers=N] [floor=N]
use codec_spike::*;
use openh264::encoder::{
    BitRate, Complexity, Encoder, EncoderConfig, FrameRate, FrameType, IntraFramePeriod, QpRange,
    RateControlMode, UsageType, VuiConfig,
};
use openh264::formats::YUVSlices;
use openh264::{OpenH264API, Timestamp};
use std::io::Write;
use std::time::Instant;

fn main() {
    let (pos, kv) = args();
    let (w, h): (usize, usize) = (pos[1].parse().unwrap(), pos[2].parse().unwrap());
    let bitrate: u32 = kv.get("bitrate").map(|v| v.parse().unwrap()).unwrap_or(3_950_617);
    let qp: Option<u8> = kv.get("qp").map(|v| v.parse().unwrap());
    let layers: u8 = kv.get("layers").map(|v| v.parse().unwrap()).unwrap_or(1);
    let floor: u8 = kv.get("floor").map(|v| v.parse().unwrap()).unwrap_or(0);
    let config = EncoderConfig::new()
        .usage_type(UsageType::CameraVideoRealTime)
        .rate_control_mode(RateControlMode::Bitrate)
        .bitrate(BitRate::from_bps(bitrate))
        .max_frame_rate(FrameRate::from_hz(30.0))
        .temporal_layers(layers)
        .skip_frames(false)
        .num_threads(1)
        .intra_frame_period(IntraFramePeriod::from_num_frames(0))
        .complexity(Complexity::Low)
        .qp(QpRange::new(floor, 51))
        .fixed_qp(qp)
        .background_detection(false)
        .scene_change_detect(false)
        .vui(VuiConfig::srgb());
    let mut input = std::io::BufReader::new(std::fs::File::open(&pos[0]).unwrap());
    let mut out = std::io::BufWriter::new(std::fs::File::create(&pos[3]).unwrap());
    let mut csv = std::io::BufWriter::new(std::fs::File::create(&pos[4]).unwrap());
    let mut buf = vec![0u8; w * h * 3 / 2];
    let t_init = Instant::now();
    let mut enc = Encoder::with_api_config(OpenH264API::from_source(), config).unwrap();
    let init_us = t_init.elapsed().as_micros();
    let mut n = 0u64;
    writeln!(csv, "frame,bytes,us,key,qp").unwrap();
    while read_exact_or_eof(&mut input, &mut buf) {
        let (y, uv) = buf.split_at(w * h);
        let (u, v) = uv.split_at(w * h / 4);
        let src = YUVSlices::new((y, u, v), (w, h), (w, w / 2, w / 2));
        let t = Instant::now();
        let stream = enc.encode_at(&src, Timestamp::from_millis(n * 1000 / 30)).unwrap();
        let key = matches!(stream.frame_type(), FrameType::IDR);
        let data = stream.to_vec();
        let us = t.elapsed().as_micros();
        let q = enc.average_qp().unwrap_or(0);
        out.write_all(&data).unwrap();
        writeln!(csv, "{n},{},{us},{},{q}", data.len(), key as u8).unwrap();
        n += 1;
    }
    eprintln!("init_us={init_us} frames={n} cpu_ms={:.0} maxrss_kb={}", cpu_ms(), max_rss_kb());
}
