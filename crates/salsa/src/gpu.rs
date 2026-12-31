//! `salsa gpu check` and `salsa gpu bench`: whether an operator's GPU works
//! with the GPU encode broker and what it produces, and how many streams it carries, for `[gpu]
//! sessions`. Both run the broker's own backends in this process, unsandboxed, with no server.

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use salsa_broker::bench::{self, Content, Params};
use salsa_broker::check;
use salsa_broker::nvenc;
use salsa_broker::software::Software;

#[derive(clap::Args, Debug)]
pub struct GpuArgs {
    #[command(subcommand)]
    command: GpuCommand,
}

#[derive(clap::Subcommand, Debug)]
enum GpuCommand {
    /// Check that the GPU encodes as the broker needs: it loads, its capabilities, surface zeroing,
    /// the stream's colour, its shape, key frames, temporal layers, the access-unit cap and
    /// refinement.
    ///
    /// Exits 0 when every check passes, 1 when one fails, and 2 when the backend is unavailable (no
    /// NVIDIA driver, or no such device).
    Check(Common),
    /// Measure how many streams the GPU encodes at once: N encoders for S seconds, each fed from 30
    /// frames held on the GPU.
    ///
    /// Set [gpu] sessions from the largest N that keeps up.
    Bench(BenchArgs),
}

#[derive(clap::Args, Debug)]
struct Common {
    /// nvenc, or software (the broker's stand-in, libaom).
    #[arg(long, default_value = "nvenc", value_parser = ["nvenc", "software"])]
    backend: String,
    /// The CUDA device, 0 to 15 ([gpu] device's range).
    #[arg(long, default_value_t = 0, value_parser = clap::value_parser!(u32).range(0..=15))]
    device: u32,
    /// The directory of the NVIDIA driver's libraries ([gpu] driver_dir): absolute, holding
    /// libcuda.so.1 and no libc.so.6. salsa runs itself again with it as LD_LIBRARY_PATH, as
    /// salsa serve starts the broker.
    #[arg(long, value_name = "DIR")]
    driver_dir: Option<PathBuf>,
    /// NVENC's preset, p1 (fastest) to p7 (best quality); nvenc only.
    #[arg(long, default_value = salsa_ipc::control::GPU_PRESET, value_parser = ["p1", "p2", "p3", "p4", "p5", "p6", "p7"])]
    preset: String,
    /// Print JSON.
    #[arg(long)]
    json: bool,
}

#[derive(clap::Args, Debug)]
struct BenchArgs {
    /// Streams encoded at once, at least 1.
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..))]
    streams: u32,
    /// Each stream's picture, WxH.
    #[arg(long, default_value = "1920x1080", value_parser = size)]
    size: (u16, u16),
    /// Frames a second each stream is fed.
    #[arg(long, default_value_t = 30, value_parser = clap::value_parser!(u32).range(1..=240))]
    fps: u32,
    /// How long it runs.
    #[arg(long, default_value_t = 20, value_parser = clap::value_parser!(u32).range(1..=3600))]
    seconds: u32,
    /// motion (the whole frame changes) or office (a typed line, and a scroll every 75th frame).
    #[arg(long, default_value = "motion", value_parser = ["motion", "office"])]
    content: String,
    /// An IDR every K frames; 0 for none but each stream's first.
    #[arg(long, default_value_t = 0)]
    idr_every: u32,
    #[command(flatten)]
    common: Common,
}

fn size(s: &str) -> Result<(u16, u16), String> {
    let (w, h) = s.split_once('x').ok_or("WxH, as 1920x1080")?;
    let side = |v: &str| {
        v.parse::<u16>()
            .ok()
            .filter(|n| (16..=8192).contains(n))
            .ok_or_else(|| format!("{v}: a side from 16 to 8192"))
    };
    Ok((side(w)?, side(h)?))
}

pub fn gpu(args: GpuArgs, matches: &clap::ArgMatches) -> ExitCode {
    let common = match &args.command {
        GpuCommand::Check(c) => c,
        GpuCommand::Bench(b) => &b.common,
    };
    // As [gpu] refuses preset and driver_dir with backend = "software", so do the tools, rather
    // than ignore them. --preset has a default, so only one given on the command line counts.
    if common.backend == "software" {
        let given = matches
            .subcommand_matches("gpu")
            .and_then(|m| m.subcommand())
            .is_some_and(|(_, m)| {
                m.value_source("preset") == Some(clap::parser::ValueSource::CommandLine)
            });
        if given || common.driver_dir.is_some() {
            eprintln!("salsa gpu: --preset and --driver-dir apply to --backend nvenc");
            return ExitCode::from(2);
        }
    }
    // The driver's directory is the process's LD_LIBRARY_PATH, as the broker's is: the loader
    // reads it at the start, so salsa runs itself again with it. First it is checked as [gpu]
    // driver_dir is: a directory holding libc.so.6, as Ubuntu's
    // /usr/lib/x86_64-linux-gnu does, would load another glibc into this one and crash the loader.
    if let Some(dir) = &common.driver_dir
        && let Err(refusal) =
            salsa_edge::config::serve::check_driver_dir("salsa gpu: --driver-dir", dir)
    {
        eprintln!("{refusal}");
        return ExitCode::from(2);
    }
    if let Some(dir) = &common.driver_dir
        && std::env::var_os("LD_LIBRARY_PATH").as_deref() != Some(dir.as_os_str())
    {
        use std::os::unix::process::CommandExt;
        let e = std::process::Command::new("/proc/self/exe")
            .args(std::env::args_os().skip(1))
            .env("LD_LIBRARY_PATH", dir)
            .exec();
        eprintln!("salsa gpu: running itself with LD_LIBRARY_PATH: {e}");
        return ExitCode::FAILURE;
    }
    match args.command {
        GpuCommand::Check(c) => match c.backend.as_str() {
            "software" => check_on(Arc::new(Software::new()), c.json, "loaded".into()),
            _ => match nvenc::load(c.device, c.driver_dir.as_deref(), &c.preset) {
                Ok(n) => {
                    let loaded = format!("{} (device {}), driver {}", n.name, n.device, n.driver);
                    check_on(Arc::new(n), c.json, loaded)
                }
                Err(reason) => unavailable(&reason, c.json),
            },
        },
        GpuCommand::Bench(b) => {
            let params = Params {
                streams: b.streams,
                size: b.size,
                fps: b.fps,
                seconds: b.seconds,
                content: if b.content == "office" {
                    Content::Office
                } else {
                    Content::Motion
                },
                idr_every: b.idr_every,
            };
            match b.common.backend.as_str() {
                "software" => bench_on(Arc::new(Software::new()), params),
                _ => match nvenc::load(
                    b.common.device,
                    b.common.driver_dir.as_deref(),
                    &b.common.preset,
                ) {
                    Ok(n) => bench_on(Arc::new(n), params),
                    Err(reason) => unavailable(&reason, b.common.json),
                },
            }
        }
    }
}

fn unavailable(reason: &str, json: bool) -> ExitCode {
    if json {
        println!(
            "{}",
            serde_json::json!({"ok": false, "unavailable": reason})
        );
    } else {
        eprintln!("salsa gpu: unavailable: {reason}");
    }
    ExitCode::from(2)
}

fn check_on<D: check::Tool>(device: Arc<D>, json: bool, loaded: String) -> ExitCode {
    let info = device.info();
    let report = check::run(device, loaded);
    if json {
        let mut out = info.json();
        out.remove("preset");
        if let serde_json::Value::Object(r) = report.json() {
            out.extend(r);
        }
        println!("{}", serde_json::Value::Object(out));
    } else {
        for c in &report.checks {
            println!(
                "{} {}: {}",
                if c.ok { "ok" } else { "FAIL" },
                c.name,
                c.detail
            );
        }
        println!(
            "{} {} (device {}), driver {}: colour {}, {} layer(s) on the watch rung",
            info.backend, info.name, info.device, info.driver, report.color, report.layers
        );
    }
    if report.ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn bench_on<D: bench::Bench>(device: Arc<D>, params: Params) -> ExitCode {
    let info = device.info();
    match bench::run(device, params) {
        Ok(serde_json::Value::Object(result)) => {
            let mut out = info.json();
            out.extend(result);
            // One shape, with or without --json: the operator reads kept_up and units.
            println!("{}", serde_json::Value::Object(out));
            ExitCode::SUCCESS
        }
        Ok(_) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("salsa gpu bench: {e}");
            ExitCode::FAILURE
        }
    }
}
