# Game Stream for Matte

Play the games of your PC on the TV. Game Stream is an app for
[Matte](https://github.com/RichardDorian/tvos), the TV OS: it streams a
PC's screen and sound from [Sunshine](https://github.com/LizardByte/Sunshine)
with the Moonlight protocol, and sends your controllers back to it.

It is not the official Moonlight client: it is its own app, built on
[moonlight-common-c](https://github.com/moonlight-stream/moonlight-common-c)
and on what Matte gives an app for games:

- **every control of every controller**, and their rumble (Matte's
  `input.gamepad` permission, decision 0065): Xbox, PlayStation, Steam and
  most USB and Bluetooth pads, the same layout for all;
- **a realtime video stream**: each picture is shown as soon as it is
  decoded, by the box's hardware decoder (decision 0066);
- **the TV's game mode** while you play, when the TV has one (decision 0068).

| | |
|---|---|
| ![The PCs](docs/screenshots/pcs.png) | ![Pairing: the PIN to type on the PC](docs/screenshots/pin.png) |
| ![A PC's games](docs/screenshots/games.png) | ![The streaming settings](docs/screenshots/settings.png) |
| ![The menu over a game: Resume, Disconnect, Quit the game](docs/screenshots/menu.png) | |

> **Status: early.** It finds your PCs, pairs with them and plays their
> games, with your controllers. Not yet in Matte's own repository: add
> this one (see Install). Roadmap below.

## Install

Game Stream needs a Matte with game controllers for apps and realtime
streams (decisions 0065 and 0066); an older box refuses to install it.

On the box: open **App Store**, then **Repositories > Add**, and type
`Catsuri33/matte-stream`. Pick **Game Stream**, then **Install**. The App
Store installs the latest release (`ghcr.io/catsuri33/matte-stream:latest`),
checks its signature and puts it on Home; it says when an update is out.

Game Stream runs sandboxed: in a container of its own, with the network,
its own storage and the controllers while it is on screen (Settings > Apps
shows it under *Sandboxed apps*). Its releases are signed; the box checks
the signature at every install and every launch.

On the PC: install [Sunshine](https://github.com/LizardByte/Sunshine) and
add your games in its web page, under *Applications*. Open Game Stream,
pick the PC (or add it by address): it shows a PIN, to type in
Sunshine's web page, under *PIN*.

By hand, from a shell on the box:

```sh
matte-appctl install ghcr.io/catsuri33/matte-stream:latest --repo matte-repo.toml
```

## Roadmap

1. ~~The app's skeleton: the start screen, CI, releases~~
2. ~~moonlight-common-c, built into the app (`moonlight-sys`)~~
3. ~~PCs: found on the network or added by address, paired with a PIN, their
   games listed~~
4. ~~The screens: PCs, games, settings (resolution, frame rate, bit rate,
   codec), with the remote or a controller~~
5. ~~Playing: the picture, the sound, the controllers and their rumble, the
   menu over the game~~
6. In Matte's App Store

## Build it

You need Rust (stable, at least the `rust-version` in `Cargo.toml`), a C
compiler, perl and make (OpenSSL is built from source into the app), and
zstd. Clone with the submodules: moonlight-common-c, expat and libopus
are built from them. Matte's crates are fetched from Git at the commit `Cargo.toml`
pins.

```sh
git clone --recurse-submodules https://github.com/Catsuri33/matte-stream
cd matte-stream
cargo test --workspace           # unit tests and headless renders
tools/payload.sh x86_64          # the static payload of the OCI artifact
```

## Run it on a PC

Without Matte, headless, as the tests do:

```sh
cargo run -- --headless --data /tmp/stream --script "ok shot:/tmp/start.png"
```

Inside Matte, in QEMU, with a Matte checkout built from the commit
`Cargo.toml` pins:

```sh
tools/oci.sh ../tvos                     # dist/oci: the app, signed with a dev key
tools/qemu-check.py ../tvos ../tvos/output/qemu/images dist/oci /tmp/check
```

`qemu-check.py` boots Matte headless, installs the app, opens it from
Home, plugs a DualSense made through uhid and checks the app has it, then
has it ask a made-up PC on the host from its sandbox; its screenshots land
in the last folder. To try it by hand, copy `dist/oci`
into the VM (a USB stick image, as Matte's `tools/qemu-apps.py` does) and
run `matte-appctl install oci:<there>/matte-stream:0.1.0 --repo
<there>/matte-repo.toml`.

## License

GPL-3.0-or-later, as moonlight-common-c. See `LICENSE`.
