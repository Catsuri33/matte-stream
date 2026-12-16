#!/bin/sh
# Pack Game Stream as a sandboxed Matte app into a local OCI layout, signed
# with a development key, with a repository file that trusts that key: to
# install on a box or in QEMU without a registry. Releases go to ghcr.io
# from CI instead (.github/workflows/release.yml).
#
# Usage: tools/oci.sh <matte> [out]
#   <matte>  a Matte checkout (its matte-appctl packs and signs)
#   [out]    the folder to write, dist/oci by default: <out>/matte-stream
#            (the layout), <out>/matte-repo.toml, <out>/key (the dev key)
#
# Then, with <out> on the box (a USB stick, or QEMU's, see the README):
#   matte-appctl install oci:<out>/matte-stream:<version> --repo <out>/matte-repo.toml
set -eu
cd "$(dirname "$0")/.."
[ $# -ge 1 ] || { sed -n '2,/^set/s/^# \{0,1\}//p' "$0" | sed '$d'; exit 2; }
matte=$(cd "$1" && pwd)
out=${2:-dist/oci}
version=$(tools/version.sh)
appctl() { cargo run -q --manifest-path "$matte/src/Cargo.toml" -p matte-appctl -- "$@"; }

tools/payload.sh x86_64 >/dev/null
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
zstd -q -d -c payload-x86_64.tar.zst | tar -x -C "$stage"

mkdir -p "$out"
[ -f "$out/key/key.pem" ] || appctl keygen "$out/key" >/dev/null
rm -rf "$out/matte-stream"
appctl pack manifest-x86_64.json "$stage" "$out/matte-stream" --tag "$version" \
    --key "$out/key/key.pem" --reference ghcr.io/catsuri33/matte-stream --banner stream-tile.png >/dev/null
{
    echo "format = 2"
    echo 'name = "Game Stream (development key)"'
    echo
    echo "[[apps]]"
    echo 'id = "dev.catsuri33.stream"'
    echo 'oci = "ghcr.io/catsuri33/matte-stream"'
    echo 'name = "Game Stream"'
    echo 'color = "#3B5BDB"'
    echo 'summary = "Play the games of a PC on the TV"'
    printf 'keys = [{ id = "dev", pem = """\n%s\n""" }]\n' "$(cat "$out/key/key.pub")"
} > "$out/matte-repo.toml"
appctl inspect "oci:$out/matte-stream:$version" --repo "$out/matte-repo.toml" | grep -E '^(artifact|signature)'
echo "install: matte-appctl install oci:<where it is>/matte-stream:$version --repo <where it is>/matte-repo.toml"
