#!/usr/bin/env bash
# Copy the smoke-tested musl release binaries to dist/docker/<arch>/ for the
# Dockerfile's BINARY=prebuilt stage, after checking each archive's checksum.
#
#   scripts/stage-container-binaries.sh ARCHIVES_DIR amd64|arm64 ...
set -euo pipefail
[[ $# -ge 2 ]] || { echo "usage: $0 ARCHIVES_DIR amd64|arm64 ..." >&2; exit 2; }
archives=$1
shift
for arch in "$@"; do
  case $arch in
    amd64) target=x86_64-unknown-linux-musl ;;
    arm64) target=aarch64-unknown-linux-musl ;;
    *) echo "unknown architecture: $arch" >&2; exit 2 ;;
  esac
  archive=$(find "$archives" -maxdepth 1 -name "anytopdf-*-$target.tar.gz" -print -quit)
  test -n "$archive" || { echo "missing $target archive" >&2; exit 1; }
  (cd "$archives" && sha256sum --check --strict "$(basename "$archive").sha256")
  rm -rf "dist/docker/$arch"
  mkdir -p "dist/docker/$arch"
  tar -xzf "$archive" -C "dist/docker/$arch" --strip-components=1 --wildcards \
    '*/anytopdf' '*/plugins/anytopdf-plugin-*'
  mv "dist/docker/$arch"/plugins/* "dist/docker/$arch/"
  rmdir "dist/docker/$arch/plugins"
done
