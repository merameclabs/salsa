"""Gate 09: the kernel offers what the sandbox checks need: Landlock ABI 6 or later,
seccomp, and unprivileged user and network namespaces. Run with `python3 -I`."""

import ctypes
import os
import sys

libc = ctypes.CDLL(None, use_errno=True)
# landlock_create_ruleset(NULL, 0, LANDLOCK_CREATE_RULESET_VERSION) returns the ABI version. The
# syscall is 444 on every architecture.
abi = libc.syscall(444, None, 0, 1)
if abi < 6:
    sys.exit(f"FAIL: the Landlock ABI is {abi} (errno {ctypes.get_errno()}); the checks need 6 or later")

with open("/proc/self/status") as f:
    if not any(line.startswith("Seccomp:") for line in f):
        sys.exit("FAIL: /proc/self/status has no Seccomp field: the kernel lacks seccomp")

pid = os.fork()
if pid == 0:
    try:
        os.unshare(os.CLONE_NEWUSER | os.CLONE_NEWNET)
        os._exit(0)
    except OSError as e:
        print(f"unshare: {e}", file=sys.stderr)
        os._exit(1)
_, status = os.waitpid(pid, 0)
if status != 0:
    sys.exit("FAIL: an unprivileged process can't create user and network namespaces")
print(f"ok: Landlock ABI {abi}, seccomp, unprivileged user and network namespaces")
