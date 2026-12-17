#!/bin/sh
# Make every Steam game installed on this PC a Sunshine application, with
# its cover, so Game Stream lists them as tiles. Sunshine doesn't read the
# Steam library itself (only Desktop and Big Picture come with it).
#
# Usage: tools/sunshine-steam.sh [--dry-run]
#   --dry-run  print the apps.json it would write; change nothing
#
# Each game starts with `steam-game.sh <id>`, written next to apps.json: it
# asks Steam to start the game, then lasts as long as the game runs. So
# when the game quits on the PC (its own Quit), Sunshine ends the stream
# and Game Stream goes back to the games. Quitting it from Game Stream
# terminates it (`undo`: pkill of Steam's launch of that game); a
# Disconnect leaves it running. Its cover is Steam's portrait
# cover (library_600x900.jpg or library_capsule.jpg), converted to PNG
# (Sunshine takes only PNG) into ~/.config/sunshine/covers/. The games of an
# earlier run are replaced; other applications (Desktop, ...) are kept, and
# apps.json is backed up first. Run it again when the library changes.
#
# Needs jq and ImageMagick (`magick`). Then restart Sunshine:
#   systemctl --user restart sunshine
# On NixOS, don't set services.sunshine.applications: it would make
# apps.json read-only.
#
# Environment: STEAM (default ~/.local/share/Steam), SUNSHINE (default
# ~/.config/sunshine).
set -eu
case "${1:-}" in
    -h|--help) sed -n '2,/^set/s/^# \{0,1\}//p' "$0" | sed '$d'; exit 0 ;;
    --dry-run|"") ;;
    *) echo "usage: tools/sunshine-steam.sh [--dry-run]" >&2; exit 2 ;;
esac
dry=${1:-}
steam=${STEAM:-$HOME/.local/share/Steam}
sunshine=${SUNSHINE:-$HOME/.config/sunshine}
apps=$sunshine/apps.json
covers=$sunshine/covers
launcher=$sunshine/steam-game.sh
for tool in jq magick; do
    command -v $tool >/dev/null || { echo "$tool is missing (nix-shell -p jq imagemagick)" >&2; exit 1; }
done
[ -d "$steam/steamapps" ] || { echo "no Steam library in $steam (set STEAM)" >&2; exit 1; }
[ -f "$apps" ] || { echo "no $apps: start Sunshine once first" >&2; exit 1; }

# The games: appid and name from each manifest, without Steam's own tools.
games=$(mktemp)
trap 'rm -f "$games"' EXIT
for f in "$steam"/steamapps/appmanifest_*.acf; do
    [ -f "$f" ] || continue
    id=$(sed -n 's/^[[:space:]]*"appid"[[:space:]]*"\([0-9]*\)".*/\1/p' "$f" | head -1)
    name=$(sed -n 's/^[[:space:]]*"name"[[:space:]]*"\(.*\)"[[:space:]]*$/\1/p' "$f" | head -1)
    case "$name" in
        Proton*|"Steam Linux Runtime"*|"Steamworks Common"*|"") continue ;;
    esac
    # The portrait cover: library_600x900.jpg, or in newer caches
    # library_capsule.jpg in a hashed folder; the banner as a last resort.
    cover=""
    for art in library_600x900.jpg library_capsule.jpg library_header.jpg; do
        cover=$(find "$steam/appcache/librarycache/$id" -maxdepth 2 -name "$art" 2>/dev/null | head -1)
        [ -z "$cover" ] || break
    done
    image=""
    if [ -n "$cover" ]; then
        image=$covers/$id.png
        [ -n "$dry" ] || { mkdir -p "$covers"; magick "$cover" "$image"; }
    fi
    # Quitting it (Game Stream's Quit) runs `undo`: Steam starts each game
    # under `reaper SteamLaunch AppId=<id> -- ...`, and that process
    # terminated, the game goes with it. Disconnecting doesn't run it: the
    # game goes on.
    jq -n --arg id "$id" --arg name "$name" --arg image "$image" --arg launcher "$launcher" \
        '{name: $name, cmd: "\($launcher) \($id)",
          "prep-cmd": [{do: "", undo: "pkill -TERM -f \"SteamLaunch AppId=\($id) --\""}]}
         + (if $image == "" then {} else {"image-path": $image} end)' >> "$games"
done

# Keep every application but the games of an earlier run (detached ones
# from older versions of this script too), then the games.
new=$(jq --slurpfile games "$games" --arg launcher "$launcher" \
    '.apps = ([.apps[]
        | select((.detached // []) | map(test("steam://rungameid/")) | any | not)
        | select((.cmd // "") | startswith($launcher) | not)] + $games)' "$apps")
if [ -n "$dry" ]; then
    printf '%s\n' "$new"
    exit 0
fi
# The launcher: Steam starts the game, this waits for it to end (Sunshine
# ends the stream then). Steam may take a while first (an update, the
# shaders): three minutes. Its own command line doesn't hold the pattern
# it looks for, so it never finds itself.
cat > "$launcher" <<'LAUNCHER'
#!/bin/sh
# Written by matte-stream's tools/sunshine-steam.sh: Sunshine runs it for a
# Steam game. It lasts as long as the game runs.
id=$1
running() { pgrep -f "SteamLaunch AppId=$id --" >/dev/null; }
setsid steam "steam://rungameid/$id" >/dev/null 2>&1 &
waited=0
until running; do
    waited=$((waited + 1))
    [ "$waited" -lt 180 ] || exit 1
    sleep 1
done
while running; do sleep 2; done
LAUNCHER
chmod +x "$launcher"
cp "$apps" "$apps.bak"
printf '%s\n' "$new" > "$apps"
echo "$(jq -s length "$games") games in $apps (the old one is $apps.bak)."
echo "Now: systemctl --user restart sunshine"
