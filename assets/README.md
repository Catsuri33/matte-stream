# Assets

`tile.svg` (Home's banner, 16:9) and `icon.svg` (the App Store's icon) are
the sources of `stream-tile.png` and `stream-icon.png` at the top of the
repository. Like Matte's own apps, they are a white line glyph on a
gradient, without text (Home writes the app's name under its tile):

```sh
rsvg-convert assets/tile.svg -o stream-tile.png
rsvg-convert assets/icon.svg -o stream-icon.png
```
