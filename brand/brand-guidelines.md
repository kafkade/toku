# toku — Brand Guidelines

toku is a kafkade app. It shares the kafkade app system with its sibling
[brega](https://github.com/kafkade/brega/blob/main/brand/brand-guidelines.md):
the Flexoki palette, Space Grotesk and IBM Plex, a flat mark on the rounded
tile, and the ember dot as the family signature. Each app owns one colour;
toku's is havana, a dark chocolate leather.

Open [preview.html](preview.html) in a browser to see every variation side by
side.

## The mark

A typeset pilcrow (¶), the sign for a new paragraph, with the ember dot set into
its bowl. The pilcrow is reading itself: the next passage, where you left off.

- **The pilcrow** follows real ¶ anatomy: one flat top shared by the bowl and
  both stems, a bowl that is round on the left and flat against the stem, and
  square terminals. Stems and bar are 96 units on the 1024 grid, the same stroke
  as brega's arrow.
- **The second leaf.** Solid is now; a tint is what came before, what comes next, or the
  surface underneath. Here it is what comes next: the page being turned. The right stem is
  the glyph colour at 50 % opacity, so every appearance stays one ink, and the front masks
  it, so the overlap never darkens.
- **The fold.** The top bar stays whole from the bowl to the right corner, then folds down
  on a 45° crease, from the outer corner to the inside of the stem, to become the second
  leaf. The unbroken bar is what keeps the mark a pilcrow: with the tint starting at the
  bowl it leaned towards a 9.
- **Two outlines, no seams.** The bowl, left stem, and top bar are one path, and the right
  stem another that runs on under the bar. Don't split them into abutting pieces: the joins show
  as hairlines.
- **The dot** is the kafkade signature. It sits in the bowl inside a 20-unit
  inset ring that is cut out of the paper, so the ring always shows the colour
  behind the icon.
- Keep the dot ember (`#AF3029`, or `#D14D41` on dark) in every colour
  rendering.

## Name

- Always lowercase: **toku**, including the wordmark, the app's display name, and prose,
  like every kafkade app. Docs and app names still written "Toku" are updated in #251.
- The endorsement line is **by kafkade**, set in IBM Plex Mono.

## Colour

| Name | Hex | Role |
| --- | --- | --- |
| Havana | `#40200D` | Light tile. toku's own colour (Flexoki orange-900). |
| Light saddle | `#E0B98A` | Pilcrow on the dark tile (custom: a light tint of the leather). |
| Ember | `#AF3029` | The dot (light). kafkade's accent. |
| Ember, dark | `#D14D41` | The dot (dark). |
| Night | `#1C1B1A` | Dark tile; wordmark on light backgrounds. |
| Paper | `#FFFCF0` | Pilcrow on havana; light background; wordmark on dark. |

Paper on havana is 14.3 : 1 and the light saddle pilcrow on night is 9.4 : 1. The
second leaf's tint is 4.7 : 1 on havana, 3.3 : 1 on night, and 2.9 : 1 in the tinted
appearance. The app's own interface colours (saddle accent, antique gilt titles) are in
`DESIGN.md`; antique gilt is not brega's signal yellow, which toku never uses.

**Never put the ember dot directly on havana.** Ember holds only 2.3 : 1 on it,
so the dot only reads because the paper ring sits between them. Keep the ring at
every size.

Every kafkade app's tile colour and measured contrast are in the
[colour registry](https://github.com/kafkade/brand/blob/main/docs/colour-registry.md).

## Typography

- **Wordmark:** Space Grotesk SemiBold, tracking −0.02em, outlined in the SVGs
  so it renders without the font installed.
- **Display:** Space Grotesk. **Body:** IBM Plex Sans. **Labels and code:** IBM
  Plex Mono.
- In the apps, use the platform system fonts for interface text and keep the
  brand faces for marketing surfaces and the web dashboard's headings.

## Variations

| Use | File |
| --- | --- |
| App icon, light (default) | `assets/toku-icon-light.svg` |
| App icon, dark | `assets/toku-icon-dark.svg` |
| App icon, tinted | `assets/toku-icon-tinted.svg` |
| App icon, dimensional finish (marketing only) | `assets/toku-icon-dimensional.svg` |
| Single-colour glyph (menu bar, templates, favicons on busy backgrounds) | `assets/toku-glyph.svg` |
| Wordmark only | `assets/toku-wordmark.svg` |
| Horizontal lockup, light backgrounds | `assets/toku-lockup-horizontal-paper.svg` |
| Horizontal lockup, dark backgrounds | `assets/toku-lockup-horizontal-night.svg` |
| Horizontal lockup, on havana | `assets/toku-lockup-horizontal-havana.svg` |
| Stacked lockup, light / dark | `assets/toku-lockup-stacked-paper.svg`, `assets/toku-lockup-stacked-night.svg` |
| GitHub social preview | `social/banner-github-1280x640.png` (upload in repository settings) |

`toku-icon-*.svg` include the rounded tile and are for documents, websites, and
presentations. Use the full-bleed sources below for real app icons.

## App icon

`assets/app-icon/` holds full-bleed squares with no rounded corners and no
transparency; iOS, macOS, and watchOS apply the mask:

- `toku-appicon-{light,dark,tinted}-1024.svg` and `.png`: one 1024×1024 image
  per iOS 26 appearance. Use the light PNG for Windows and web icons too.
- `layers/leaf.svg`, `layers/pilcrow.svg` (the bowl, left stem, and top bar), and
  `layers/dot.svg`, back to front: separate foreground layers for Icon Composer
  (`.icon`), with havana `#40200D` as the background fill. The leaf is drawn as an
  opaque tint (`#A08E7E`) so the layers stack cleanly; for the dark appearance,
  recolour it `#7E6A52` and the pilcrow `#E0B98A`. The inset ring is already cut out
  of the pilcrow layer. Let the system add the Liquid Glass highlights; don't bake
  shadows or gradients into the layers.

## Clear space and minimum size

- Keep at least one dot diameter clear around the icon and around any lockup.
- The icon holds down to 16 px, where the fold softens and the whole top bar, bowl, stem,
  and dot carry the mark. Below 24 px in a lockup, drop "by kafkade".

## Don't

- Recolour the dot, fill the inset ring, or remove the paper ring.
- Put the light icon on a havana background (use the dark icon, as in the
  havana lockup).
- Start the tint before the corner, or break the top bar: the mark turns into a 9.
- Draw the second leaf at full strength, bring it in front, or tint the bowl.
- Soften, curl, or move the 45° crease.
- Redraw the pilcrow from a font, round its terminals, or mirror it.
- Use brega's signal yellow, or another kafkade app's colour, as toku's tile.
- Set the wordmark in another typeface, in capitals, or with a capital T.
- Stretch, rotate, outline, or add effects to any asset.

## Rollout

Applying the brand is tracked in two milestones:

- [Brand rollout](https://github.com/kafkade/toku/milestone/11): Apple app icons and
  accent colours (#246), Windows desktop icons (#247), web dashboard theme and favicon
  (#248), OPDS catalog icon (#249), TUI accents (#250), and name casing (#251).
- The website, toku.kafkade.com, is built in
  [kafkade/app-sites](https://github.com/kafkade/app-sites) (milestone
  [toku.kafkade.com](https://github.com/kafkade/app-sites/milestone/2)) alongside the
  other kafkade app sites. Linking it from this repo stays here (#258).
- Rules shared by every kafkade app live in [kafkade/brand](https://github.com/kafkade/brand).

## Regenerating

Every SVG and `preview.html` is generated by [build.py](build.py), which
outlines the wordmark from the fonts in `fonts/`. Edit `build.py` rather than
the outputs, then run from the repository root:

```sh
python3 -m venv /tmp/toku-brand
/tmp/toku-brand/bin/pip install -r brand/requirements.txt
/tmp/toku-brand/bin/python brand/build.py
```

PNGs are exported from the SVGs at their native size (1024×1024 for app icons,
1280×640 for the banner) with any SVG renderer, for example
`rsvg-convert -w 1024 in.svg -o out.png`.

## Licensing

- The code is licensed AGPL-3.0-only. The toku name, mark, wordmark, lockups,
  and app icon aren't part of that licence: they identify kafkade's app, and
  [`TRADEMARKS.md`](../TRADEMARKS.md) says how they may be used.
- The fonts in `fonts/` are distributed under the SIL Open Font License 1.1
  (`fonts/OFL-*.txt`).
