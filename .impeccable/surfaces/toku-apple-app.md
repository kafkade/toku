---
version: 1
slug: "toku-apple-app"
primary_target: "toku-apple/App"
related_targets: []
---

# Surface: toku Apple app (iPhone + Mac) — library, reading, book, stats

Mode: Operate (native, adaptive: iOS + macOS). Audience: a serious reader with a large personal
library (thousands of books). Jobs: log progress in 1–2 taps; reach current books instantly;
browse/sort/filter a big library on the Mac with Calibre-level depth but a polished surface;
abandon a book with an optional note (why). Constraints: native navigation (tab bar / sidebar +
table), system fonts for UI text, Dynamic Type, VoiceOver, no meaning by colour alone (N-07),
<100 ms interactions on 5,000 books (N-06). Not cute, not bookish, not Goodreads/StoryGraph.

Approved comps: `.impeccable/mocks/approved/iphone-reading.png`,
`.impeccable/mocks/approved/mac-library.png` (approved 2026-12-07).

## Direction contract

THESIS: A pocket-edition programme for a personal library: uniform rows, everything numbered,
and one restrained colour; it refuses the cover-wall-with-stars category default.

OWN-WORLD: Deep teal #1C6C66 owns the shell (iPhone header band, Mac sidebar); warm Flexoki
neutrals everywhere else; covers are the only multicolour element. Status speaks in symbol +
word in ink tones (Flexoki 600s light / 400s dark), never hue alone. Tabular digits. A quiet
catalogue № per book (order added).

STORY: The reader opens toku and sees what they're reading, how far along each book is, and
the one-tap next step; the whole pile is counted without judgment.

FIRST VIEWPORT: iPhone opens on Reading: teal header band (large title, "3 books · 23 finished
in 2026"), then current-book cards (cover, title, author, progress text) whose ground fills with
a pale teal wash to the reading's progress, ending in a thin teal edge; a "+ p. 149" button at
the trailing edge is the primary action. Mac: teal sidebar, Now Reading strip above a dense
sortable table (№, Title, Author, Status, Rating, Pages, Added), inspector with Log button and
reading-history bars whose length is days.

FORM: Bunko Programme (my list #1, the pick) fused with Swatch Book's progress fill (the
roll's #7), single hue. seed:05d0048f79e6b363

FINISH: unreviewed and undocumented is unfinished; this build ends with the finish review, the verdict, DESIGN.md, and every shipping raster carrying its provenance
