# Changelog

Every release of Game Stream, newest first. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and versions
follow [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added

- The app's skeleton: the start screen (adding a PC asks for its address),
  the controllers the app has, headless runs for tests and screenshots,
  CI, and releases to ghcr.io as a signed OCI artifact.
- moonlight-common-c, the Moonlight protocol library, built into the app
  statically with expat and OpenSSL (`moonlight-sys`).
- PCs: found on the network (mDNS) or added by address, and kept. Pairing
  by PIN, after which the PC's certificate is pinned: only that PC is
  talked to over TLS. A paired PC's games, listed.
- The screens: a PC's games as a grid of covers (kept in `/cache`), the
  one running on the PC marked; a PC's options (Right on its row), to
  forget it; the streaming settings (resolution, frame rate, bit rate,
  codec), kept in `/data`. Controllers move the focus outside a game, as
  the remote does.
- Playing: the picture and the sound go to Matte's player as a realtime
  stream (IVF and WAV on two pipes; Opus decoded by libopus, built in);
  the controllers go to the PC, and its rumble comes back to them. Back,
  or Start + Select + LB + RB on a controller, opens the menu over the
  game: Resume, Disconnect (the game goes on on the PC), Quit the game.
  A "Slow network" chip shows when the network struggles. A PC's options
  can quit the game it runs.
- Keyboards and mice, wired or Bluetooth, in a game (Matte's
  `input.keyboard` and `input.mouse`): every key goes to the PC at its
  position, which applies its own layout; the mouse or touchpad moves,
  clicks and scrolls. Ctrl+Alt+Shift+Q opens the menu over the game.
  `tools/qemu-check.py --gui` installs the app in a QEMU window, to play
  against a Sunshine on the same PC.
- `tools/sunshine-steam.sh`: every Steam game installed on a Linux PC as a
  Sunshine application, with its cover, so Game Stream lists them; quitting
  one from Game Stream closes it on the PC, and quitting it in the game
  ends the stream (Game Stream goes back to the games).
- The games: OK on the one the PC runs offers Resume or Quit the game; on
  another, quitting it then playing, in one step.
- The looks of Matte's Jellyfin and Encore. The PCs are chosen as
  profiles, a card each in its own colour, with Manage PCs under them for
  their options. A PC's games are a library: a bar with a search field,
  the sort (recently played, A to Z, as on the PC) and the PC, the focused
  game's cover behind the grid (blurred, at the screen's size). The
  settings open from a gear at the top right.
- A page for each game, as in a game library: a wide picture, Play (or
  Resume and Quit the game, or quitting the one the PC runs first), what
  the game is about, its achievements, who made it, screenshots (Down from
  the buttons; OK shows one full screen, Left and Right go through them). Found by
  the game's name, with no account, on the Steam Store, then GOG, then
  Wikipedia (games of other stores, and apps), and kept in `/cache`.
- `matte-repo.toml`: this repository as a Matte app repository (App Store
  > Repositories > Add, `Catsuri33/matte-stream`), with the key releases
  are signed with.
- Faster pages: a game's page is made ready once the focus stays on it a
  moment, and the whole library's in the background (gently, stopped by a
  game); its pictures come four at a time, over connections kept open, and
  are kept at the size they're shown (the cache of pictures stays under
  256 MiB). The library's backdrop stands in for the wide picture, which
  dissolves in over it.
- Waking a PC: OK on a PC that doesn't answer, if it ever said its MAC
  address, wakes it (Wake-on-LAN), then asks it again for a minute.
- Statistics over the game (Settings > Statistics, off by default), as
  Matte's own: the video and the bit rate received, the network's round
  trip, the PC's encoding time, the wait on this box and in the player,
  the pictures lost, the catch-ups, the sound.

### Fixed

- A box that decodes slower than the PC sends no longer falls further and
  further behind: past 60 ms of wait, the app skips to the next key frame
  and asks the PC for one (at most once a second).
- Back while a game starts stops it starting (asking the PC, connecting),
  rather than letting it go on for up to a minute.
- A game's details that couldn't be asked (no network, a source refusing)
  are said so on its page, and asked again next time, rather than kept for
  three days as "nothing found".
- moonlight-sys: expat 2.11's sources in full (`xcs.c`, its random
  sources): pairing parses XML with it.
