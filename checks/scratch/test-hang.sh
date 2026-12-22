#!/usr/bin/env bash
# One Rust test that hangs is ended and fails by its name: .config/nextest.toml's slow-timeout.
# Nothing else ends a single test (`00.rust.test`'s `--timeout 2400` is the whole workspace's: a
# deadlocked test would hold it for those 40 minutes).
#
#   test-hang.sh [CONFIG]      CONFIG is .config/nextest.toml (another one, to see this fail)
#
# - The default profile ends a test, at 180 s or sooner (its period times its terminate-after).
#   A slow test gets an override of its own in the file, never a higher default: an override that
#   sets a slow-timeout names its one test (`test(=NAME)` in its filter).
# - nextest does with that what the file says: a scratch crate with a test that sleeps for ever
#   and one that passes, run as `00.rust.test` runs the workspace's, under the default profile's
#   slow-timeout with its period made 1 s (so 3 s here for the file's 180; the overrides name
#   packages the crate hasn't). The run exits 100, the sleeping test is ended at the
#   terminate-after and fails as TIMEOUT by its name, and the other test passes.
# The crate has no dependency and a target/ of its own in the scratch: it waits for no build lock.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
config=${1:-${REPO_ROOT:?}/.config/nextest.toml}
[[ -f $config ]] || fail "$config isn't there: nothing ends a Rust test that hangs"
W=$(mktemp -d "${GATE_TMP:?}/test-hang.XXXXXX")
mkdir -p "$W/hang/src" "$W/hang/.config"

# The limit as written, and the same with a period of 1 s for the crate. Prints `PERIOD_S AFTER`.
read -r period after < <(python3 -I - "$config" "$W/hang/.config/nextest.toml" <<'PY' || echo "- -"
import re
import sys
import tomllib

LIMIT_S = 180
UNITS = {"ms": 0.001, "s": 1, "m": 60, "h": 3600}
source, scaled = sys.argv[1:3]
text = open(source).read()
try:
    default = tomllib.loads(text).get("profile", {}).get("default", {})
except tomllib.TOMLDecodeError as e:
    sys.exit(f"FAIL: {source}: {e}")
slow = default.get("slow-timeout")
if not isinstance(slow, dict) or "terminate-after" not in slow or "period" not in slow:
    sys.exit(f"FAIL: {source}: [profile.default] has no `slow-timeout = {{ period = …, terminate-after = N }}` "
             f"(it has {slow!r}): a test that hangs would run until its line's timeout")
parts = re.findall(r"(\d+)\s*(ms|s|m|h)", str(slow["period"]))
if not parts or re.sub(r"(\d+)\s*(ms|s|m|h)|\s", "", str(slow["period"])):
    sys.exit(f"FAIL: {source}: the default slow-timeout's period {slow['period']!r} isn't a time like \"60s\"")
period = sum(int(n) * UNITS[unit] for n, unit in parts)
after = slow["terminate-after"]
if not isinstance(after, int) or after < 1:
    sys.exit(f"FAIL: {source}: the default slow-timeout's terminate-after is {after!r}, not a count of periods")
if period * after > LIMIT_S:
    sys.exit(f"FAIL: {source}: the default profile ends a test at {period * after:g} s, over {LIMIT_S} s. Don't "
             f"raise the default for a slow test: give that test an override with its reason")
for override in default.get("overrides", []):
    if "slow-timeout" in override and not re.search(r"\btest\(=[^)]+\)", str(override.get("filter", ""))):
        sys.exit(f"FAIL: {source}: an override with a slow-timeout has the filter {override.get('filter')!r}, which "
                 f"names no one test (`test(=NAME)`): a longer time is one slow test's, with its reason")
open(scaled, "w").write(f'[profile.default]\nslow-timeout = {{ period = "1s", terminate-after = {after} }}\n')
print(f"{period:g} {after}")
PY
)
[[ $after != - ]] || exit 1

cat >"$W/hang/Cargo.toml" <<'EOF'
[package]
name = "hang"
version = "0.0.0"
edition = "2021"

[workspace]
EOF
cat >"$W/hang/src/lib.rs" <<'EOF'
#[cfg(test)]
mod tests {
    #[test]
    fn sleeps_for_ever() {
        loop {
            std::thread::sleep(std::time::Duration::from_secs(3600));
        }
    }

    #[test]
    fn passes() {}
}
EOF

code=0
(cd "$W/hang" && env -u NEXTEST_PROFILE CARGO_TARGET_DIR="$W/target" CARGO_PROFILE_TEST_DEBUG=0 \
  cargo nextest run --offline --no-fail-fast --retries 0) >"$W/run.log" 2>&1 || code=$?
said() { grep -Eq -- "$1" "$W/run.log"; }
show() { sed 's/^/  | /' "$W/run.log" >&2; }
if [[ $code != 100 ]]; then
  show
  fail "cargo nextest run exited $code with a test that sleeps for ever, not 100 (a test failed)"
fi
if ! said "^ *TERMINATING \[> *$after\.000s\] .* hang tests::sleeps_for_ever\$"; then
  show
  fail "the test that sleeps for ever wasn't ended after $after periods"
fi
if ! said '^ *TIMEOUT \[[^]]*\] .* hang tests::sleeps_for_ever$'; then
  show
  fail "the test that sleeps for ever didn't fail as TIMEOUT by its name"
fi
if ! said '^ *PASS \[[^]]*\] .* hang tests::passes$' || ! said ' 2 tests run: 1 passed, 1 timed out, 0 skipped$'; then
  show
  fail "the test beside the one that sleeps didn't pass, or the run's summary isn't 1 passed, 1 timed out"
fi
total=$(python3 -I -c 'import sys; print(f"{float(sys.argv[1]) * int(sys.argv[2]):g}")' "$period" "$after")
echo "ok: a Rust test that hangs fails as TIMEOUT by its name at $total s (${period} s × $after)"
