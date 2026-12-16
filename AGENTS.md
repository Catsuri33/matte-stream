# Game Stream

A sandboxed app for Matte (the TV OS, `../tvos` next to this checkout):
a Moonlight-protocol client that plays a PC's games from Sunshine. One
Rust crate (`matte-stream`), its UI in Slint with Matte's design system.
Modelled on `../matte-jellyfin`; read it before inventing a pattern.

## Layout

- `src/main.rs`: the state and the screens.
- `src/platform.rs`: Matte's `examples/hello-sandboxed/src/platform.rs`,
  copied unchanged (kept out of rustfmt). Never edit it here.
- `src/system/`: the app's handle on Matte (`App`, `Event`), and the
  headless `--script` mode (`script.rs`) the tests and screenshots use.
- `ui/`: Slint files; `@matte/*` imports are Matte's design system.
- `tests/render.rs`: headless renders, checked pixel by pixel and by what
  the app asked the system for (`request: {...}` log lines).
- `tools/`: `version.sh`, `payload.sh` (static payload), `oci.sh` (local
  signed OCI layout for QEMU), `qemu-check.py` (the app inside Matte, in
  QEMU, headless), `screenshots.sh`.
- `assets/`: SVG sources of `stream-tile.png` and `stream-icon.png`.

## Matte, what the app relies on

Read these in `../tvos` rather than guessing:

- `docs/apps/game-streaming.md`: the realtime stream (IVF video, WAV
  sound with 64 KiB of silence first, write each frame at once).
- `docs/apps/ui-and-input.md`: controllers (`input.gamepad`, decision
  0065), the system keyboard.
- `docs/apps/oci-publishing.md`: the artifact, signing.
- Decisions 0035 to 0040 (sandbox: `/data`, `/cache`, network), 0064 to
  0066 and 0068.

The Matte crates come from the `integration/game-streaming` branch of
`Catsuri33/tvos` until that work is on Matte's main.

## Commands

```sh
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt
tools/screenshots.sh
tools/payload.sh x86_64
```

On a NixOS host, a static build needs glibc's static libraries:
`LIBRARY_PATH=$(nix-build '<nixpkgs>' -A glibc.static --no-out-link)/lib tools/payload.sh x86_64`.

## Conventions

- Conventional Commits; a `CHANGELOG.md` line under *Unreleased* per PR.
- English for code, comments and docs; comments say why.
- Every call to the system is best effort: log and go on.
- Never contact a real PC in tests: headless runs and fakes only.
