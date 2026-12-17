# Game Stream for Matte

Play the games of your PC on the TV. Game Stream is an app for
[Matte](https://github.com/RichardDorian/tvos), the TV OS: it streams a
PC's screen and sound from [Sunshine](https://github.com/LizardByte/Sunshine)
with the Moonlight protocol, and sends your controllers, keyboard and mouse
back to it.

It is not the official Moonlight client: it is its own app, built on
[moonlight-common-c](https://github.com/moonlight-stream/moonlight-common-c)
and on what Matte gives an app for games:

- **every control of every controller**, and their rumble (Matte's
  `input.gamepad` permission, decision 0065): Xbox, PlayStation, Steam and
  most USB and Bluetooth pads, the same layout for all;
- **a keyboard and a mouse or touchpad**, wired or Bluetooth, as they are
  (`input.keyboard` and `input.mouse`, decision 0069): every key goes to
  the PC, which applies its own layout. Ctrl+Alt+Shift+Q (QWERTY or
  AZERTY) opens the menu over the game, Ctrl+Alt+Esc goes Home;
- **a realtime video stream**: each picture is shown as soon as it is
  decoded, by the box's hardware decoder (decision 0066);
- **the TV's game mode** while you play, when the TV has one (decision 0068).

| | |
|---|---|
| ![The PCs, as profiles](docs/screenshots/pcs.png) | ![A PC's games: the library, searched and sorted](docs/screenshots/games.png) |
| ![Searching the games](docs/screenshots/search.png) | ![A game's page: what it is, its achievements, its screenshots](docs/screenshots/game.png) |
| ![Pairing: the PIN to type on the PC](docs/screenshots/pin.png) | ![The settings](docs/screenshots/settings.png) |
| ![The menu over a game: Resume, Disconnect, Quit the game](docs/screenshots/menu.png) | |

## Install

Game Stream needs a Matte with game controllers, keyboards and mice for
apps and realtime streams (decisions 0065, 0066 and 0069); an older box
refuses to install it.

On the box: open **App Store**, then **Repositories > Add**, and type
`Catsuri33/matte-stream`. Pick **Game Stream**, then **Install**. The App
Store installs the latest release (`ghcr.io/catsuri33/matte-stream:latest`),
checks its signature and puts it on Home; it says when an update is out.

Game Stream runs sandboxed: in a container of its own, with the network,
its own storage, and the controllers, keyboard and mouse while it is on
screen (the keyboard and mouse only in a game) (Settings > Apps
shows it under *Sandboxed apps*). Its releases are signed; the box checks
the signature at every install and every launch.

A game's page asks for its details by the game's name, with no account,
on the Steam Store, then GOG, then Wikipedia: only the names of the games
you open leave the TV, and what comes back is kept a month.

On the PC: install [Sunshine](https://github.com/LizardByte/Sunshine) and
add your games in its web page, under *Applications*. On Linux,
`tools/sunshine-steam.sh` adds every installed Steam game with its cover
(then `systemctl --user restart sunshine`). Open Game Stream,
pick the PC (or add it by address): it shows a PIN, to type in
Sunshine's web page, under *PIN*.

By hand, from a shell on the box:

```sh
matte-appctl install ghcr.io/catsuri33/matte-stream:latest --repo matte-repo.toml
```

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
in the last folder. To try it by hand, see below.

### Try it in QEMU against your own Sunshine

Before a release, play with it for real: Matte in a QEMU window on the PC
that runs Sunshine. The VM reaches the PC at `10.0.2.2`.

```sh
tools/oci.sh ../tvos
tools/qemu-check.py --gui ../tvos ../tvos/output/qemu/images dist/oci /tmp/play
```

In Game Stream, add the PC `10.0.2.2`, and type the PIN in Sunshine's web
page (https://localhost:47990). Pick 720p, 60 fps and H.264 in the
settings: the VM decodes in software. Then start *Desktop*. The QEMU
window's keyboard and mouse are the guest's own (PS/2): click in the
window to give it the mouse, Ctrl+Alt+G to take it back. A controller
plugged into the PC can be passed to the VM (QEMU's `usb-host`). Seeing
the VM inside the PC's desktop inside the VM is expected. The PCs paired
are kept in `/tmp/play` for the next run.

## License

GPL-3.0-or-later, as moonlight-common-c. See `LICENSE`.
