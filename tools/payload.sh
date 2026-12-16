#!/bin/sh
# Build the payload of the app's OCI artifact for one architecture
# (Matte's docs/apps/oci-publishing.md): the container's / holds only
# app/bin/matte-stream, built static (no libc, no library in the
# container). Writes payload-<arch>.tar.zst and manifest-<arch>.json (the
# artifact's config: manifest.json with its arch); stream-tile.png is
# the banner. Built natively: run it on a machine of that architecture.
# Usage: tools/payload.sh [x86_64|aarch64] (default: this machine's).
set -eu
cd "$(dirname "$0")/.."
arch=${1:-$(uname -m)}
case "$arch" in
    x86_64 | aarch64) ;;
    *) echo "unsupported architecture $arch (x86_64 or aarch64)" >&2; exit 1 ;;
esac
target=$arch-unknown-linux-gnu
RUSTFLAGS="-C target-feature=+crt-static" cargo build --release --locked --target "$target"
bin="target/$target/release/matte-stream"
if objdump -p "$bin" | grep -q NEEDED; then
    echo "$bin needs shared libraries: a payload has none" >&2
    objdump -p "$bin" | grep NEEDED >&2
    exit 1
fi
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
# The container's /: the app runs as its own user, who must enter it.
chmod 0755 "$stage"
install -D -m 0755 "$bin" "$stage/app/bin/matte-stream"
# Reproducible: fixed order, owner and times.
tar --sort=name --owner=0 --group=0 --numeric-owner --mtime=@0 -C "$stage" -cf - . | zstd -q -19 -f -o "payload-$arch.tar.zst"
sed "s/\"arch\": *\"[^\"]*\"/\"arch\": \"$arch\"/" manifest.json > "manifest-$arch.json"
grep -q "\"arch\": \"$arch\"" "manifest-$arch.json" || { echo "manifest.json has no arch field" >&2; exit 1; }
echo "payload-$arch.tar.zst manifest-$arch.json"
