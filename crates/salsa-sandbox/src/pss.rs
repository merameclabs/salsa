//! A sandboxed process's own PSS, for the dev stats (`pss_kb`): the adapter's, and a desktop
//! session's `salsa frame`'s and `salsa encode`'s, with their CPU time (`cpu_ms`).
//! Their sandbox makes them non-dumpable, so no other process of their uid may read their
//! `/proc/PID/smaps_rollup`, and Landlock lets them open nothing there themselves. Each opens the
//! file before its sandbox ([`open`]) and keeps it: a proc file read through an fd opened earlier
//! keeps working.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::sync::{Mutex, OnceLock};

static ROLLUP: OnceLock<Mutex<File>> = OnceLock::new();

/// Opens `/proc/self/smaps_rollup`. Call it before the sandbox.
pub fn open() {
    if let Ok(file) = File::open("/proc/self/smaps_rollup") {
        let _ = ROLLUP.set(Mutex::new(file));
    }
}

/// The process's PSS in kB, now; `None` if [`open`] didn't open the file.
pub fn pss_kb() -> Option<u64> {
    let mut file = ROLLUP.get()?.lock().ok()?;
    file.seek(SeekFrom::Start(0)).ok()?;
    let mut text = String::new();
    file.read_to_string(&mut text).ok()?;
    text.lines()
        .find_map(|l| l.strip_prefix("Pss:"))
        .and_then(|v| v.split_whitespace().next())
        .and_then(|v| v.parse().ok())
}

/// This process's user and system CPU time, in ms.
pub fn cpu_ms() -> u64 {
    use nix::sys::resource::{UsageWho, getrusage};
    getrusage(UsageWho::RUSAGE_SELF).map_or(0, |u| {
        let ms = |t: nix::sys::time::TimeVal| t.tv_sec() as u64 * 1000 + t.tv_usec() as u64 / 1000;
        ms(u.user_time()) + ms(u.system_time())
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn pss_is_read_again_each_time() {
        assert_eq!(super::pss_kb(), None, "not opened yet");
        super::open();
        let first = super::pss_kb().unwrap();
        assert!(first > 0);
        // 4 MiB more, touched: the second reading sees it.
        let grown: Vec<u8> = vec![1; 4 * 1024 * 1024];
        let second = super::pss_kb().unwrap();
        assert!(second > first, "{first} kB, then {second} kB");
        drop(grown);
    }
}
