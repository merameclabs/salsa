#!/usr/bin/env bash
# container.publish: tools/container/publish, the steps .github/workflows/image.yml runs, against a
# registry of the line's own (crane registry serve), with no Docker. Two runs' images, each two
# architectures of a small image in `just image`'s format: after the second, the first's pinned
# tags still name its image, both architectures are under each run's one tag, and latest has moved
# only when asked. A pinned tag that would move to another image, and a published version run
# again, are refused. Then the version (the commits counted, a shallow clone refused) and the
# release (gh, recorded by a stand-in): the release binary's files, the SDKs' and the page's packages, and their SHA256SUMS, latest
# only when asked, and a release of the same version with other files refused. About 3 s.
set -euo pipefail
PUBLISH=$REPO_ROOT/tools/container/publish
WORKFLOW=$REPO_ROOT/.github/workflows/image.yml
T=$GATE_TMP/publish
mkdir -p "$T"
export TMPDIR=$T LC_ALL=C
fail() {
  echo "container.publish: $*" >&2
  exit 1
}
# Runs publish, which must exit 2 saying MESSAGE.
refused() {
  local message=$1 code=0
  shift
  "$PUBLISH" "$@" >"$T/out" 2>&1 || code=$?
  ((code == 2)) || fail "publish $* exited $code, not 2: $(cat "$T/out")"
  grep -qF -- "$message" "$T/out" || fail "publish $* didn't say '$message': $(cat "$T/out")"
}

# The workflow runs these steps, and no other push: what this line proves is what it does.
for step in version preflight arch tags release; do
  grep -qE "tools/container/publish $step([ )]|$)" "$WORKFLOW" || fail "image.yml doesn't run publish $step"
done
grep -qE 'docker (push|tag)|imagetools' "$WORKFLOW" && fail "image.yml pushes or tags other than with tools/container/publish"

: >"$T/registry.log"  # there before the background shell makes it: the loop below reads it at once
crane registry serve --address 127.0.0.1:0 2>>"$T/registry.log" &
REGISTRY=$!
trap 'kill $REGISTRY 2>/dev/null || true' EXIT
for _ in $(seq 100); do
  port=$(sed -n 's/.*serving on port \([0-9]*\).*/\1/p' "$T/registry.log")
  [[ -n $port ]] && break
  sleep 0.05
done
[[ -n $port ]] || fail "crane registry serve didn't start: $(cat "$T/registry.log")"
REPO=localhost:$port/merameclabs/salsa

# An image file as `just image` writes it (tools/container/image.py): `docker save`'s manifest.json
# and blobs, gzipped, with the os, the architecture and the labels publish reads. CONTENT makes
# two builds of the same commit differ.
image() { # OUT VERSION ARCH COMMIT CONTENT
  python3 -I - "$@" <<'PY'
import gzip, hashlib, io, json, sys, tarfile
out, version, arch, commit, content = sys.argv[1:]
def tar(files):
    buf = io.BytesIO()
    with tarfile.open(fileobj=buf, mode="w", format=tarfile.PAX_FORMAT) as t:
        for name, data in files.items():
            info = tarfile.TarInfo(name)
            info.size = len(data)
            t.addfile(info, io.BytesIO(data))
    return buf.getvalue()
layer = tar({"salsa": content.encode()})
diff = "sha256:" + hashlib.sha256(layer).hexdigest()
config = json.dumps({
    "architecture": arch, "os": "linux",
    "config": {"Labels": {"org.opencontainers.image.version": version,
                          "org.opencontainers.image.revision": commit}},
    "rootfs": {"type": "layers", "diff_ids": [diff]},
}).encode()
cfg = "blobs/sha256/" + hashlib.sha256(config).hexdigest()
lay = "blobs/sha256/" + diff.split(":")[1]
manifest = [{"Config": cfg, "RepoTags": [f"merameclabs/salsa:{version}"], "Layers": [lay]}]
outer = tar({cfg: config, lay: layer, "manifest.json": json.dumps(manifest).encode()})
with open(out, "wb") as f:
    f.write(gzip.compress(outer, mtime=0))
PY
}
digest() { crane digest "$REPO:$1" 2>/dev/null; }
platforms() { # TAG: the list's os/arch and digests, one line each
  crane manifest "$REPO:$1" | jq -r '.manifests[] | "\(.platform.os)/\(.platform.architecture) \(.digest)"' | sort
}
A=$(printf a%.0s {1..40}) B=$(printf b%.0s {1..40})
V1=0.1.0-dev.10 V2=0.1.0-dev.11
mkdir -p "$T/run1" "$T/run2"
for arch in amd64 arm64; do
  image "$T/run1/salsa-$V1-linux-$arch.tar.gz" "$V1" "$arch" "$A" "run 1 $arch"
  image "$T/run2/salsa-$V2-linux-$arch.tar.gz" "$V2" "$arch" "$B" "run 2 $arch"
done

# The first run, with latest: as image.yml's jobs run it.
"$PUBLISH" preflight "$REPO" "$V1" >/dev/null
for arch in amd64 arm64; do "$PUBLISH" arch "$REPO" "$T/run1/salsa-$V1-linux-$arch.tar.gz" "$V1" "$A" >/dev/null; done
"$PUBLISH" tags "$REPO" "$V1" "$A" --latest >/dev/null
one=$(digest "sha-${A::12}")
[[ -n $one && $(digest "$V1") == "$one" && $(digest latest) == "$one" ]] ||
  fail "after the first run, sha-${A::12} ($one), $V1 ($(digest "$V1")) and latest ($(digest latest)) aren't one image"
expected="linux/amd64 $(digest "sha-${A::12}-amd64")
linux/arm64 $(digest "sha-${A::12}-arm64")"
[[ $(platforms "$V1") == "$expected" ]] || fail "$V1 isn't both architectures: $(platforms "$V1")"
[[ $(crane config "$REPO:sha-${A::12}-arm64" | jq -r .architecture) == arm64 ]] || fail "sha-${A::12}-arm64 isn't arm64's image"

# The first run's version again is refused before its build, and a build of it that differs
# doesn't move its tags.
refused "is already published" preflight "$REPO" "$V1"
image "$T/other.tar.gz" "$V1" amd64 "$A" "another build"
mv "$T/other.tar.gz" "$T/salsa-$V1-linux-amd64.tar.gz"
refused "a pinned tag doesn't move" arch "$REPO" "$T/salsa-$V1-linux-amd64.tar.gz" "$V1" "$A"
# A rerun of the same build (a failed job's rerun) leaves its tags as they are.
"$PUBLISH" arch "$REPO" "$T/run1/salsa-$V1-linux-amd64.tar.gz" "$V1" "$A" | grep -q "was already" ||
  fail "a rerun of the first run's amd64 push didn't find it there"
"$PUBLISH" tags "$REPO" "$V1" "$A" >/dev/null
# An image whose labels name another commit or version isn't pushed as this one's.
mkdir -p "$T/renamed"
cp "$T/run1/salsa-$V1-linux-arm64.tar.gz" "$T/renamed/salsa-$V2-linux-arm64.tar.gz"
refused "isn't linux/arm64, version $V2, commit $B" arch "$REPO" "$T/renamed/salsa-$V2-linux-arm64.tar.gz" "$V2" "$B"
cp "$T/run1/salsa-$V1-linux-arm64.tar.gz" "$T/renamed/salsa-$V1-linux-amd64.tar.gz"
refused "isn't linux/amd64" arch "$REPO" "$T/renamed/salsa-$V1-linux-amd64.tar.gz" "$V1" "$A"
refused "isn't version $V1's" arch "$REPO" "$T/run2/salsa-$V2-linux-arm64.tar.gz" "$V1" "$A"

# The second run, without latest.
"$PUBLISH" preflight "$REPO" "$V2" >/dev/null
"$PUBLISH" arch "$REPO" "$T/run2/salsa-$V2-linux-amd64.tar.gz" "$V2" "$B" >/dev/null
refused "has no sha-${B::12}-arm64" tags "$REPO" "$V2" "$B"
"$PUBLISH" arch "$REPO" "$T/run2/salsa-$V2-linux-arm64.tar.gz" "$V2" "$B" >/dev/null
"$PUBLISH" tags "$REPO" "$V2" "$B" >/dev/null
two=$(digest "sha-${B::12}")
[[ -n $two && $two != "$one" && $(digest "$V2") == "$two" ]] || fail "the second run's sha-${B::12} ($two) and $V2 ($(digest "$V2")) aren't its own image"
[[ $(digest "sha-${A::12}") == "$one" && $(digest "$V1") == "$one" ]] || fail "the second run moved the first's pinned tags"
[[ $(platforms "$V1") == "$expected" ]] || fail "the second run changed $V1's images: $(platforms "$V1")"
[[ $(digest latest) == "$one" ]] || fail "latest moved on a run that didn't ask for it"
[[ $(platforms "$V2") == "linux/amd64 $(digest "sha-${B::12}-amd64")
linux/arm64 $(digest "sha-${B::12}-arm64")" ]] || fail "$V2 isn't both architectures: $(platforms "$V2")"
# A person's run of it with latest moves latest, and nothing pinned.
"$PUBLISH" tags "$REPO" "$V2" "$B" --latest >/dev/null
[[ $(digest latest) == "$two" ]] || fail "latest didn't move when asked"
[[ $(digest "$V1") == "$one" && $(digest "sha-${A::12}") == "$one" ]] || fail "latest's move moved $V1"
# A version tag isn't moved to another run's list.
refused "a pinned tag doesn't move" tags "$REPO" "$V1" "$B"

# The version: the workspace's, and the commits counted, in a repository of the line's own.
repo=$T/version-repo
mkdir -p "$repo/tools/container"
cp "$PUBLISH" "$repo/tools/container/publish"
printf '[workspace]\n\n[workspace.package]\nversion = "0.4.2"\n\n[dependencies]\nversion = "9.9.9"\n' >"$repo/Cargo.toml"
git -C "$repo" init -q
for n in 1 2 3; do git -C "$repo" -c user.name=check -c user.email=check@example.test commit -q --allow-empty -m "$n"; done
git -C "$repo" add -A
git -C "$repo" -c user.name=check -c user.email=check@example.test commit -qm files
[[ $("$repo/tools/container/publish" version) == 0.4.2-dev.4 ]] || fail "version in a repository of 4 commits of 0.4.2: $("$repo/tools/container/publish" version)"
git clone -q --depth 1 "file://$repo" "$T/shallow"
code=0
"$T/shallow/tools/container/publish" version >"$T/out" 2>&1 || code=$?
if ((code != 2)) || ! grep -q "shallow" "$T/out"; then fail "a shallow clone's version wasn't refused: $(cat "$T/out")"; fi

# The release: gh is a stand-in that records its calls, and has the releases in $T/releases.
mkdir -p "$T/bin" "$T/releases" "$T/dist"
cat >"$T/bin/gh" <<EOF
#!/usr/bin/env bash
printf '%q ' "\$@" >>"$T/gh-calls"   # one line a call: the notes have newlines
echo >>"$T/gh-calls"
case \$1-\$2 in
  release-view) [[ -d $T/releases/\$3 ]] ;;
  release-download) cp "$T/releases/\$3/SHA256SUMS" "\$7/" ;;
  release-create) mkdir -p "$T/releases/\$3"; for f in "\$@"; do [[ -f \$f ]] && cp "\$f" "$T/releases/\$3/"; done; true ;;
  *) exit 1 ;;
esac
EOF
chmod +x "$T/bin/gh"
export PATH=$T/bin:$PATH
for arch in aarch64 x86_64; do echo "salsa for $arch" >"$T/dist/salsa-linux-$arch.tar.gz"; done
PACKAGES=(salsa-api-0.2.0.tgz salsa-client-0.2.0.tgz salsa-elements-0.2.0.tgz salsa-sdk-0.2.0-dev.1.tgz salsa_sdk-0.2.0.dev1-py3-none-any.whl)
FILES="salsa-linux-aarch64.tar.gz salsa-linux-x86_64.tar.gz ${PACKAGES[*]} "
for f in "${PACKAGES[@]}"; do echo "$f" >"$T/dist/$f"; done
echo 'DOWNLOAD=${SALSA_DOWNLOAD:-https://github.com/merameclabs/salsa/releases/latest/download}' >"$T/dist/quick-start.sh"
refused "doesn't download from release v$V2" release "$REPO" "$V2" "$B" "$T/dist"
echo "DOWNLOAD=\${SALSA_DOWNLOAD:-https://github.com/merameclabs/salsa/releases/download/v$V2}" >"$T/dist/quick-start.sh"
"$PUBLISH" release "$REPO" "$V2" "$B" "$T/dist" >/dev/null
(cd "$T/dist" && sha256sum -c --quiet SHA256SUMS) || fail "SHA256SUMS doesn't check the tarballs"
[[ $(awk '{print $2}' "$T/dist/SHA256SUMS" | tr '\n' ' ') == "$FILES" ]] ||
  fail "SHA256SUMS isn't the two tarballs' and the packages': $(cat "$T/dist/SHA256SUMS")"
# What `attest` writes again from the same files.
cp "$T/dist/SHA256SUMS" "$T/sums"
"$PUBLISH" sums "$T/dist"
cmp -s "$T/sums" "$T/dist/SHA256SUMS" || fail "publish sums wrote another SHA256SUMS than the release's"
create=$(grep '^release create' "$T/gh-calls")
[[ $create == "release create v$V2 --target $B "*"--latest=false"* ]] || fail "the release wasn't v$V2 at $B, not latest: $create"
# shellcheck disable=SC2086  # FILES is the names, a word each
[[ $(ls "$T/releases/v$V2") == "$(printf '%s\n' SHA256SUMS quick-start.sh $FILES | sort)" ]] ||
  fail "release v$V2 has $(ls "$T/releases/v$V2" | tr '\n' ' ')"
# Its rerun finds the same files there; other files under that version are refused.
"$PUBLISH" release "$REPO" "$V2" "$B" "$T/dist" | grep -q "was already" || fail "a rerun of the release didn't find it there"
echo "salsa for x86_64, rebuilt" >"$T/dist/salsa-linux-x86_64.tar.gz"
refused "exists with other files" release "$REPO" "$V2" "$B" "$T/dist"
echo "DOWNLOAD=\${SALSA_DOWNLOAD:-https://github.com/merameclabs/salsa/releases/download/v$V1}" >"$T/dist/quick-start.sh"
"$PUBLISH" release "$REPO" "$V1" "$A" "$T/dist" --latest >/dev/null
# A release without one of the packages, or with two builds of one, isn't made.
mv "$T/dist/salsa_sdk-0.2.0.dev1-py3-none-any.whl" "$T/wheel"
refused "0 files for one salsa_sdk-*-py3-none-any.whl" release "$REPO" "$V1" "$A" "$T/dist"
mv "$T/wheel" "$T/dist/salsa_sdk-0.2.0.dev1-py3-none-any.whl"
echo two >"$T/dist/salsa-sdk-0.2.0-dev.2.tgz"
refused "2 files for one salsa-sdk-*.tgz" release "$REPO" "$V1" "$A" "$T/dist"
rm "$T/dist/salsa-sdk-0.2.0-dev.2.tgz"
[[ $(grep "^release create v$V1 " "$T/gh-calls") == *"--latest=true"* ]] || fail "a release asked to be latest wasn't made latest"

echo "container.publish: ok: two runs, $V1 ($one) and $V2 ($two), each both architectures under one tag; pinned tags kept, latest moved only when asked; the version; the release"
