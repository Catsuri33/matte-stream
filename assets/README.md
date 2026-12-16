# Assets

`tile.svg` (Home's banner, 16:9) and `icon.svg` (the App Store's icon) are
the sources of `stream-tile.png` and `stream-icon.png` at the top of the
repository. Render them with Matte's fonts (Space Grotesk) installed:

```sh
rsvg-convert assets/tile.svg -o stream-tile.png
rsvg-convert assets/icon.svg -o stream-icon.png
```
