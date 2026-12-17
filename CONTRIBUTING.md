# Contributing

Thanks for helping. Issues and pull requests are welcome.

## Build and test

You need Rust (stable, at least the `rust-version` in `Cargo.toml`), a C
compiler, perl and make (for OpenSSL, built from source), and zstd. The
submodules hold moonlight-common-c, expat and libopus: clone with
`--recurse-submodules`, or run `git submodule update --init --recursive`.
The Matte crates are fetched from Git at the commit `Cargo.toml` pins.

```sh
cargo test --workspace                           # unit tests and headless renders
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt
```

The app runs without Matte, headless: that is how the tests and the
screenshots are made. It never talks to a real PC headless.

```sh
cargo run -- --headless --data /tmp/stream --script "ok shot:/tmp/start.png"
tools/screenshots.sh                             # regenerate docs/screenshots/
```

## Pull requests

- Commit messages follow [Conventional Commits](https://www.conventionalcommits.org/)
  (`feat(pair): …`, `fix: …`).
- Add a line to `CHANGELOG.md` under *Unreleased*.
- Regenerate the screenshots if a screen changed.

## Releasing

1. Move *Unreleased* in `CHANGELOG.md` to a new version section.
2. Set the same version in `Cargo.toml` and `manifest.json`
   (`tools/version.sh` checks they agree; each release must be higher than
   the last, as a box refuses a downgrade), commit `chore(release): vX.Y.Z`.
3. Tag `vX.Y.Z` and push the tag: the *Release* workflow builds the static
   payload for x86_64 and aarch64, pushes each to
   `ghcr.io/catsuri33/matte-stream` (`X.Y.Z-<arch>`), signs each with the
   `COSIGN_PRIVATE_KEY` secret, and pushes an OCI index of both as `X.Y.Z`
   and `latest`.

## Updating moonlight-common-c, expat or libopus

All three are submodules of `moonlight-sys/`, pinned by hand (expat and
libopus at a release tag). libopus is built from its own lists of sources
(`*_sources.mk`), so a new release needs nothing else unless a list is
renamed. After moving moonlight-common-c, regenerate the bindings and commit
them with it:

```sh
git -C moonlight-sys/moonlight-common-c checkout <commit>
git -C moonlight-sys/moonlight-common-c submodule update --init
tools/bindgen.sh                                 # needs bindgen-cli and libclang
```

The bindings check the C structs' sizes at compile time, so a header that
changed under stale bindings fails the build rather than the stream.
`moonlight-sys/build.rs` follows the library's CMake build: check it
against `CMakeLists.txt` when a source file comes or goes.

## Updating the Matte SDK

`matte-sdk` and `matte-app-build` are pinned to one Matte commit. Bump both
`rev`s together, keep `slint` at the version that commit uses, and copy
`examples/hello-sandboxed/src/platform.rs` from it into `src/platform.rs`
unchanged (it is kept out of rustfmt for that).
