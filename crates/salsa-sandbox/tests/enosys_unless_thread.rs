//! `Action::EnosysUnlessThread` (the GPU broker's `clone`), applied for real: under the
//! adapter's table with `clone` changed to it, a thread starts, and starting a process fails with
//! ENOSYS instead of killing the process. The filters are applied in a child (this test binary
//! run again), since they can't be removed.

use std::process::Command;

use salsa_sandbox::seccomp::{Action, Arch, adapter_table, apply};

const CHILD: &str = "SALSA_TEST_ENOSYS_UNLESS_THREAD_CHILD";

fn child() {
    let mut table = adapter_table(Arch::required().unwrap());
    for entry in &mut table {
        if entry.0 == "clone" {
            assert_eq!(entry.1, Action::KillUnlessThread);
            entry.1 = Action::EnosysUnlessThread;
        }
    }
    apply(&table).unwrap();
    let joined = std::thread::spawn(|| 7).join().unwrap();
    assert_eq!(joined, 7, "a thread starts");
    let spawned = Command::new("/bin/sh").arg("-c").arg("exit 0").status();
    let errno = spawned
        .as_ref()
        .err()
        .and_then(std::io::Error::raw_os_error);
    println!("child: thread ok, process {spawned:?}");
    assert_eq!(errno, Some(libc::ENOSYS), "starting a process is ENOSYS");
    println!("child ok");
}

#[test]
fn enosys_unless_thread_lets_threads_start_and_refuses_processes() {
    if std::env::var_os(CHILD).is_some() {
        child();
        return;
    }
    let out = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "enosys_unless_thread_lets_threads_start_and_refuses_processes",
            "--nocapture",
            "--test-threads",
            "1",
        ])
        .env(CHILD, "1")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && stdout.contains("child ok"),
        "the child: {:?}\n{stdout}\n{}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
}
