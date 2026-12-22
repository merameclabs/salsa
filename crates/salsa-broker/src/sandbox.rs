//! The broker's sandbox: the adapter's profile
//! ([`salsa_sandbox::contained`]) under its own name, plus, for NVENC only, what NVIDIA's driver
//! needs. It is applied on the main thread while that is the only thread: before the runtime
//! starts its threads, and before the driver loads and starts its own.
//!
//! The driver's rules, for `nvenc`:
//! - read (files and directories) on the directories of the driver's libraries: the resolved
//!   targets of `driver_dir`'s entries, or the loader's standard directories when it is unset;
//! - read, write and device ioctls on `/dev/nvidiactl`, `/dev/nvidia-uvm`, `/dev/nvidia-uvm-tools`
//!   and `/dev/nvidiaN` (N the device);
//! - read on `/proc/driver/nvidia`, and on the broker's own `/proc/self/maps` ([`OWN_PROC_READS`]);
//! - read on the running C library's `libdl.so.2`, `libpthread.so.0` and `librt.so.1`
//!   ([`GLIBC_STUBS`]): NVIDIA's libraries name them, `salsa` itself loads none of them, and the
//!   loader finds them beside the process's own `libc.so.6` (in a Nix-built `salsa`, its glibc's
//!   directory in `/nix/store`, which no other rule covers; seen on the L4).
//!
//! And the seccomp table's changes from the adapter's, for nvenc only (seen on the L4):
//! - `socket` kills unless the family is `AF_UNIX`, and `bind` and `listen` are allowed: when it
//!   makes a context, `libcuda` binds and listens on an abstract UNIX socket of its own
//!   (`@cuda-uvmfd-NS-PID`, for sharing its memory with other processes), and fails without it.
//!   The broker's network namespace is its own, and so is its abstract socket namespace: nothing
//!   outside it can reach that socket. Landlock still refuses socket files (no rule grants
//!   `MakeSock`) and TCP, and `accept` still kills.
//! - `connect` returns ENOSYS: `cuInit` connects to an MPS control daemon's socket
//!   (`/run/nvidia-mps/control`, `/tmp/nvidia-mps/control`), and goes on without one.
//! - `clone` that starts a process (not a thread) returns ENOSYS: inside the broker's user
//!   namespace the NVIDIA device nodes' owner (root) shows as the overflow uid, so `cuInit` tries
//!   to `chmod` them, and then `posix_spawn`s the setuid `nvidia-modprobe` to fix them; refused, it
//!   goes on with the nodes as they are (mode 0666).
//!
//! `execve`, `fork`, `vfork`, `accept`, `ptrace` and the mounts still kill.
//!
//! A path that doesn't exist gets no rule. The software stand-in needs none of them.

use std::path::{Path, PathBuf};

use salsa_ipc::control::GpuBackend;
use salsa_sandbox::seccomp::Action;
use salsa_sandbox::{AccessFs, BitFlags, Process, Profile};

/// The directories the dynamic loader searches by default, where a driver's libraries are when
/// `[gpu] driver_dir` is unset: NixOS's `/run/opengl-driver/lib`, then the usual system ones.
pub const LOADER_DIRS: [&str; 7] = [
    "/run/opengl-driver/lib",
    "/usr/lib/x86_64-linux-gnu",
    "/usr/lib/aarch64-linux-gnu",
    "/usr/lib64",
    "/usr/lib",
    "/lib64",
    "/lib",
];

/// The broker's own `/proc/self` files the driver needs (seen on the L4): `maps`, around whose
/// mappings it reserves its address ranges; without it the context's creation fails with
/// `CUDA_ERROR_OUT_OF_MEMORY`. (It also reads `/proc/self/status`, `/proc/stat`, `/proc/cpuinfo`,
/// `/proc/devices`, `/proc/sys/vm/mmap_min_addr`, `/sys/devices/system/cpu/online` and
/// `/sys/devices/system/memory/block_size_bytes`, and writes its threads' `comm`; refused, it goes
/// on, so they get no rule.)
pub const OWN_PROC_READS: [&str; 1] = ["maps"];

/// The C library's files that NVIDIA's driver libraries name and `salsa` doesn't load itself:
/// `libcuda.so.1` needs all three, `libnvidia-encode.so.1` and `libnvcuvid.so.1` `libdl.so.2`.
pub const GLIBC_STUBS: [&str; 3] = ["libdl.so.2", "libpthread.so.0", "librt.so.1"];

/// [`GLIBC_STUBS`] beside the `libc.so.6` this process runs on (from `/proc/self/maps`), those that
/// exist.
pub fn glibc_stubs() -> Vec<PathBuf> {
    let Ok(maps) = std::fs::read_to_string("/proc/self/maps") else {
        return Vec::new();
    };
    let Some(dir) = maps
        .lines()
        .filter_map(|l| l.split_whitespace().nth(5))
        .map(Path::new)
        .find(|p| p.file_name().is_some_and(|n| n == "libc.so.6"))
        .and_then(Path::parent)
    else {
        return Vec::new();
    };
    GLIBC_STUBS
        .iter()
        .map(|n| dir.join(n))
        .filter(|p| p.exists())
        .collect()
}

/// The broker's profile, for its backend, its device and `[gpu] driver_dir`.
pub fn profile(
    backend: GpuBackend,
    device: u32,
    driver_dir: Option<&Path>,
) -> Result<Profile, String> {
    let mut profile = salsa_sandbox::contained(Process::Broker)?;
    if backend == GpuBackend::Nvenc {
        let read: BitFlags<AccessFs> = AccessFs::ReadFile | AccessFs::ReadDir;
        let l = &mut profile.landlock;
        for dir in library_dirs(driver_dir) {
            l.allow(&dir, read);
        }
        let device_rw: BitFlags<AccessFs> =
            AccessFs::ReadFile | AccessFs::WriteFile | AccessFs::IoctlDev;
        for node in [
            "/dev/nvidiactl".to_string(),
            "/dev/nvidia-uvm".to_string(),
            "/dev/nvidia-uvm-tools".to_string(),
            format!("/dev/nvidia{device}"),
        ] {
            l.allow(Path::new(&node), device_rw);
        }
        l.allow(Path::new("/proc/driver/nvidia"), read);
        for file in OWN_PROC_READS {
            l.allow_own_proc(file, AccessFs::ReadFile.into());
        }
        for stub in glibc_stubs() {
            l.allow(&stub, AccessFs::ReadFile.into());
        }
        let table = std::mem::take(&mut profile.seccomp);
        profile.seccomp = table
            .into_iter()
            .filter_map(|(name, action)| match name {
                "socket" => Some((name, Action::KillUnlessUnix)),
                "bind" | "listen" => None,
                "connect" => Some((name, Action::Enosys)),
                "clone" => Some((name, Action::EnosysUnlessThread)),
                _ => Some((name, action)),
            })
            .collect();
    }
    Ok(profile)
}

/// The directories the driver's libraries are read from: the parent directories of the resolved
/// targets of `driver_dir`'s entries (the directory itself included), sorted and without
/// repeats; or [`LOADER_DIRS`] when it is unset.
pub fn library_dirs(driver_dir: Option<&Path>) -> Vec<PathBuf> {
    let Some(dir) = driver_dir else {
        return LOADER_DIRS.iter().map(PathBuf::from).collect();
    };
    let mut dirs = vec![dir.to_path_buf()];
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            if let Ok(target) = std::fs::canonicalize(entry.path())
                && let Some(parent) = target.parent()
            {
                dirs.push(parent.to_path_buf());
            }
        }
    }
    dirs.sort();
    dirs.dedup();
    dirs
}
