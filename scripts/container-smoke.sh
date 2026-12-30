#!/usr/bin/env bash
# Run a built anytopdf container image and check that it converts files.
#
#   scripts/container-smoke.sh IMAGE ARCH
#
# ARCH is the machine the image must run as (x86_64 or aarch64), checked inside
# the container, so an image that only runs under emulation, or the wrong
# architecture's binary, fails. Run it on a machine of that architecture.
set -euo pipefail

usage() { echo "usage: $0 IMAGE x86_64|aarch64" >&2; exit 2; }
fail() { echo "error: $*" >&2; exit 1; }

[[ $# -eq 2 ]] || usage
image=$1 arch=$2
[[ $arch == x86_64 || $arch == aarch64 ]] || usage
docker=${DOCKER:-docker}
python=${PYTHON:-python3}

machine=$("$docker" run --rm --entrypoint uname "$image" -m)
[[ $machine == "$arch" ]] || fail "$image runs as $machine, expected $arch"
[[ $(uname -m) == "$arch" ]] || fail "this machine is $(uname -m); run the $arch check on $arch so it is not emulated"

"$docker" run --rm "$image" --version
for plugin in audio-events clip face-id faces objects sentiment tika vlm whisper; do
  "$docker" run --rm --entrypoint "/opt/anytopdf/plugins/anytopdf-plugin-$plugin" "$image" --anytopdf-manifest >/dev/null \
    || fail "plugin $plugin does not start in $image"
done

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
chmod 0777 "$work"   # the image runs as uid 1000
printf 'Container smoke test\nThe quick brown fox.\n' > "$work/notes.txt"
"$python" - "$work/photo.png" <<'PYTHON'
import struct, sys, zlib
def chunk(kind, data):
    return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
width, height = 200, 100
rows = b"".join(b"\0" + bytes((230, 240, 250)) * width for _ in range(height))
with open(sys.argv[1], "wb") as out:
    out.write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
              + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b""))
PYTHON
"$docker" run --rm -v "$work:/work" "$image" notes.txt photo.png -o out.pdf
[[ -s $work/out.pdf ]] || fail "$image wrote no PDF"
# The image's own user owns out.pdf and may leave it unreadable here, so
# read its first bytes from inside the container.
magic=$("$docker" run --rm -v "$work:/work" --entrypoint head "$image" -c 5 /work/out.pdf) ||
  fail "$image could not read back out.pdf"
[[ $magic == %PDF- ]] || fail "$image wrote something that is not a PDF"
"$docker" run --rm --entrypoint sh "$image" -c 'command -v tesseract && command -v ffmpeg && command -v exiftool' >/dev/null \
  || fail "$image is missing tesseract, ffmpeg or exiftool"
echo "ok: $image runs natively on $arch and converted text and an image to a PDF"
