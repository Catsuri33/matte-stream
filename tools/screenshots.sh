#!/bin/sh
# Render the README's screenshots headlessly: no system, no PC is ever
# asked.
set -eu
cd "$(dirname "$0")/.."
cargo build
out=docs/screenshots
data=$(mktemp -d)
trap 'rm -rf "$data"' EXIT
mkdir -p "$out"
shot() {
    target/debug/matte-stream --headless --data "$data/$1" --script "$2 shot:$out/$1.png"
}
shot pcs "ok text:192.168.1.20"
shot pin "ok text:192.168.1.20 ok"
# Paired, then opened again (the same data): the PC says a game is
# running on it.
shot games "ok text:192.168.1.20 ok pin"
shot games "ok right right"
shot settings "down ok down"
