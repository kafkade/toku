# toku brand files

These are toku's name, mark, and icons. They are generated files: kafkade draws them in
its private brand repository and copies them in here. Don't edit them in this repository;
ask the maintainer for a change to the mark. CI checks every file against
[`SHA256SUMS`](SHA256SUMS).

## What the files are

| Folder | Files |
| --- | --- |
| `assets/` | `toku-icon-{light,dark,tinted}.svg`: the icon on its rounded tile, for documents, websites, and presentations; `toku-glyph.svg`: the single-colour mark; `toku-wordmark.svg`: the name alone; `toku-lockup-horizontal-{paper,night,havana}.svg` and `toku-lockup-stacked-{paper,night}.svg`: mark and name together, for light, dark, and havana backgrounds |
| `assets/app-icon/` | `toku.icon`: the Icon Composer document the iPhone and Mac app use, with flat layers (the system adds the light and shadows) and its colours for light, dark, and tinted; `toku-appicon-{light,dark,tinted}-1024.svg` and `.png`: the 1024 px full-bleed icons with the shadows drawn in, for the web and older asset catalogs; `layers/`: the same layers as separate files, back to front: `leaf` (the page being turned), `pilcrow`, `well` (shown in dark and tinted only), and `dot` |
| `social/` | `banner-github-1280x640.svg` and `.png`: the repository's social preview |
| `SHA256SUMS` | The checksum of every file above |

## Using the logo

Do:

- write the name in lowercase: **toku**;
- use the files as they are, with the lockup that suits the background;
- keep at least one dot diameter clear around the icon and any lockup.

Don't:

- recolour the mark or the ember dot, or fill the ring around the dot;
- put the light icon on a havana background (use the dark icon);
- stretch, rotate, mirror, outline, or add effects to any file;
- set the wordmark in another typeface, in capitals, or with a capital T;
- use another kafkade app's colour as toku's tile;
- use the name or logo to suggest that kafkade made or endorses something it didn't.

The code is licensed AGPL-3.0-only; the name, mark, wordmark, lockups, and app icon
aren't part of that licence. [`TRADEMARKS.md`](../TRADEMARKS.md) says how they may be used.
