#!/usr/bin/env bash
# Check a packaged aarch64-apple-darwin archive.
#
# Without --run it needs only macOS's developer tools, so it also works on an
# Intel Mac, which cannot run arm64 code: the archive matches its checksum,
# every binary is arm64-only, carries a valid code signature (Apple Silicon
# refuses to start one without), links only libraries every Mac has, and asks
# for no newer macOS than MAX_MACOS_VERSION (default 11.0, Rust's default).
# With --run, on Apple Silicon, it also starts every plugin and converts files
# with scripts/smoke.py.
set -euo pipefail

usage() { echo "usage: $0 ARCHIVE.tar.gz [--run]" >&2; exit 2; }
fail() { echo "error: $*" >&2; exit 1; }

[[ $# -ge 1 && $# -le 2 ]] || usage
archive=$1
run=false
if [[ $# -eq 2 ]]; then
  [[ $2 == --run ]] || usage
  run=true
fi
[[ -f $archive && $archive == *-aarch64-apple-darwin.tar.gz ]] || fail "not an aarch64-apple-darwin archive: $archive"

python=${PYTHON:-python3}
max_minos=${MAX_MACOS_VERSION:-11.0}
smoke="$(cd "$(dirname "$0")" && pwd)/smoke.py"
name=$(basename "$archive")
cd "$(dirname "$archive")"
shasum -a 256 -c "$name.sha256"

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
tar -xzf "$name" -C "$work"
folder="$work/${name%.tar.gz}"
[[ -f $folder/anytopdf ]] || fail "$name has no anytopdf binary"

# Prints 1 when version $1 is newer than version $2.
newer() {
  awk -v a="$1" -v b="$2" 'BEGIN {
    n = split(a, x, "."); m = split(b, y, ".")
    for (i = 1; i <= (n > m ? n : m); i++) {
      if (x[i] + 0 > y[i] + 0) { print 1; exit }
      if (x[i] + 0 < y[i] + 0) { print 0; exit }
    }
    print 0
  }'
}

binaries=("$folder/anytopdf")
for plugin in "$folder"/plugins/anytopdf-plugin-*; do
  [[ -f $plugin ]] && binaries+=("$plugin")
done
for binary in "${binaries[@]}"; do
  label=${binary#"$folder/"}
  [[ -x $binary ]] || fail "$label is not executable"
  archs=$(lipo -archs "$binary")
  [[ $archs == arm64 ]] || fail "$label is built for '$archs', not arm64"
  codesign --verify --strict "$binary" || fail "$label has no valid code signature, so Apple Silicon would refuse to start it"
  while read -r library; do
    case $library in
      /usr/lib/* | /System/Library/*) ;;
      @rpath/* | @loader_path/* | @executable_path/*)
        [[ -n $(find "$folder" -name "$(basename "$library")" -print -quit) ]] \
          || fail "$label needs $library, which the archive does not include" ;;
      *) fail "$label links $library, which a user's Mac may not have" ;;
    esac
  done < <(otool -L "$binary" | tail -n +2 | awk '{ print $1 }')
  minos=$(vtool -show-build "$binary" | awk '$1 == "minos" { print $2; exit }')
  [[ -n $minos ]] || fail "$label does not say which macOS it needs"
  [[ $(newer "$minos" "$max_minos") == 0 ]] || fail "$label needs macOS $minos, newer than $max_minos"
  echo "ok: $label (arm64, signed, system libraries only, macOS $minos+)"
done

if [[ $run == true ]]; then
  [[ $(uname -m) == arm64 ]] || fail "--run needs Apple Silicon, this is $(uname -m)"
  for plugin in "${binaries[@]:1}"; do
    "$plugin" --anytopdf-manifest >/dev/null || fail "${plugin#"$folder/"} did not start"
  done
  "$python" "$smoke" --binary "$folder/anytopdf"
  echo "ran ${#binaries[@]} binaries and converted files on Apple Silicon"
fi
