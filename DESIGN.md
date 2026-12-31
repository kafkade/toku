---
name: toku
description: A pocket-edition programme for a personal library. Uniform rows, everything numbered, havana leather with gilt titles.
colors:
  havana: "#40200D"
  havana-deep: "#2E1A0F"
  gilt: "#C8A465"
  saddle: "#71320D"
  saddle-dark: "#DA702C"
  saddle-fill-dark: "#BC5215"
  paper: "#FFFCF0"
  paper-dark: "#100F0F"
  card: "#F2F0E5"
  card-dark: "#1C1B1A"
  rule: "#E6E4D9"
  rule-dark: "#282726"
  wash: "#EEE2D0"
  wash-dark: "#2F2218"
  ink-secondary: "#575653"
  ink-secondary-dark: "#9F9D96"
  placeholder-ink: "#403E3C"
  placeholder-ink-dark: "#CECDC3"
  status-on-hold: "#205EA6"
  status-on-hold-dark: "#66A0C8"
  status-abandoned: "#AF3029"
  status-abandoned-dark: "#E8705F"
  error-ink: "#AF3029"
  error-ink-dark: "#E8705F"
typography:
  display:
    fontFamily: "SF Pro, -apple-system, system-ui"
    fontSize: "34pt"
    fontWeight: 700
  title:
    fontFamily: "SF Pro, -apple-system, system-ui"
    fontSize: "22pt"
    fontWeight: 700
  section:
    fontFamily: "SF Pro, -apple-system, system-ui"
    fontSize: "20pt"
    fontWeight: 600
  headline:
    fontFamily: "SF Pro, -apple-system, system-ui"
    fontSize: "17pt"
    fontWeight: 600
  count-line:
    fontFamily: "SF Pro, -apple-system, system-ui"
    fontSize: "17pt"
    fontWeight: 400
    fontFeature: "tnum"
  body:
    fontFamily: "SF Pro, -apple-system, system-ui"
    fontSize: "17pt"
    fontWeight: 400
  row-title:
    fontFamily: "SF Pro, -apple-system, system-ui"
    fontSize: "17pt"
    fontWeight: 500
  callout:
    fontFamily: "SF Pro, -apple-system, system-ui"
    fontSize: "16pt"
    fontWeight: 400
  subheadline:
    fontFamily: "SF Pro, -apple-system, system-ui"
    fontSize: "15pt"
    fontWeight: 400
  footnote:
    fontFamily: "SF Pro, -apple-system, system-ui"
    fontSize: "13pt"
    fontWeight: 400
  label:
    fontFamily: "SF Pro, -apple-system, system-ui"
    fontSize: "12pt"
    fontWeight: 400
  numeral:
    fontFamily: "SF Pro, -apple-system, system-ui"
    fontSize: "12pt"
    fontWeight: 400
    fontFeature: "tnum"
  star:
    fontFamily: "SF Pro, -apple-system, system-ui"
    fontSize: "11pt"
    fontWeight: 400
rounded:
  cover-xxs: "2px"
  cover-xs: "3px"
  cover-sm: "4px"
  cover-md: "6px"
  md: "8px"
  cover-lg: "10px"
  lg: "12px"
  capsule: "9999px"
spacing:
  hair: "2px"
  xs: "4px"
  sm: "8px"
  md: "12px"
  lg: "16px"
  xl: "20px"
components:
  header-band:
    backgroundColor: "{colors.havana}"
    textColor: "{colors.paper}"
    typography: "{typography.display}"
    padding: "12px 16px 20px"
  header-band-title:
    textColor: "{colors.gilt}"
    typography: "{typography.display}"
  mac-sidebar:
    backgroundColor: "{colors.havana-deep}"
    textColor: "{colors.paper}"
  mac-sidebar-section-head:
    textColor: "{colors.gilt}"
  reading-card:
    backgroundColor: "{colors.card}"
    rounded: "{rounded.lg}"
    padding: "12px"
  reading-card-wash:
    backgroundColor: "{colors.wash}"
  reading-card-wash-edge:
    backgroundColor: "{colors.saddle}"
    height: "3px"
  log-button:
    backgroundColor: "{colors.saddle}"
    textColor: "{colors.paper}"
    typography: "{typography.headline}"
  now-reading-strip-card:
    backgroundColor: "{colors.card}"
    rounded: "{rounded.md}"
    padding: "8px"
    width: "270px"
  progress-bar:
    backgroundColor: "{colors.saddle}"
    rounded: "{rounded.capsule}"
    height: "5px"
    width: "160px"
  book-row:
    typography: "{typography.row-title}"
    padding: "8px 0"
  catalogue-number:
    textColor: "{colors.ink-secondary}"
    typography: "{typography.numeral}"
  status-want-to-read:
    textColor: "{colors.ink-secondary}"
    typography: "{typography.label}"
  status-reading:
    textColor: "{colors.saddle}"
    typography: "{typography.label}"
  status-read:
    textColor: "{colors.ink-secondary}"
    typography: "{typography.label}"
  status-on-hold:
    textColor: "{colors.status-on-hold}"
    typography: "{typography.label}"
  status-abandoned:
    textColor: "{colors.status-abandoned}"
    typography: "{typography.label}"
  cover-placeholder:
    backgroundColor: "{colors.rule}"
    textColor: "{colors.placeholder-ink}"
    rounded: "{rounded.md}"
  reading-length-bar:
    backgroundColor: "{colors.saddle}"
    rounded: "{rounded.capsule}"
    height: "6px"
  filter-chip:
    backgroundColor: "{colors.card}"
    typography: "{typography.subheadline}"
    rounded: "{rounded.capsule}"
    padding: "7px 14px"
  filter-chip-active:
    backgroundColor: "{colors.havana}"
    textColor: "{colors.paper}"
    typography: "{typography.subheadline}"
    rounded: "{rounded.capsule}"
    padding: "7px 14px"
  error-message:
    textColor: "{colors.error-ink}"
    typography: "{typography.footnote}"
  stat-card:
    backgroundColor: "{colors.card}"
    rounded: "{rounded.lg}"
    padding: "16px"
---

<!-- The front matter's typography `title:` token is not the document title. -->
<!-- markdownlint-configure-file { "MD025": { "front_matter_title": "" } } -->

# Design System: toku

## Overview

**Creative North Star: "The Pocket-Edition Programme".**

toku looks like the printed programme of a small, well-kept library: uniform rows, every book numbered, and the colours of a leather-bound book. Havana, a dark chocolate leather, owns the shell (the iPhone header band and the Mac sidebar), with titles and section heads tooled in gilt. Saddle brown marks the one primary action and every control. Everything else sits on warm Flexoki paper and card neutrals. Book covers are the only multicolour element. The app does not use the category default of a cover wall with stars. A cover is a small, fixed-size object in a row, never a tile that fills the screen.

The interface is native first. It uses San Francisco text styles at Dynamic Type sizes, the iPhone tab bar, and the Mac sidebar, table, and inspector, with no custom chrome where the platform already provides it. Density follows the job. The Mac library is a dense, sortable table for thousands of books (№, Title, Author, Status, Rating, Pages, and Added, as many as fit). The iPhone Reading screen shows one card per book in progress. Progress appears in two places: as text on the card, and as a pale tan wash that fills the card's ground as far as the reading has come, with a thin saddle-brown edge.

Every count in the app is neutral. "3 books · 23 finished in 2026" is a tally, not a goal. Status always appears as a symbol and a word in ink tones, never as hue alone.

**Key Characteristics:**

- One leather hue (havana #40200D, with saddle brown #71320D for controls) plus antique gilt (#C8A465) on the shell only, on warm Flexoki neutrals; covers are the only multicolour.
- A catalogue № for every book (order added, at least four digits, tabular).
- Tabular digits on every count, page, date, and duration.
- Progress drawn as a wash that fills the card's ground, always repeated in text.
- System San Francisco text styles at Dynamic Type sizes; layouts stack at accessibility sizes.
- Flat paper and card surfaces; only covers cast a shadow.

## Colors

Each colour is a light and dark pair defined with `Color(light:dark:)`. The light hex is the base token, and the `-dark` token is its dark-appearance counterpart.

### Primary

- **Havana** (`havana`): toku's own colour, a dark chocolate leather (Flexoki orange-900). It fills the iPhone Reading header band and the active filter chip, with paper text at 14.3:1.
- **Havana, Deep** (`havana-deep`): the header band in dark appearance, and the Mac sidebar, fixed in light and dark. Paper text holds 16.1:1 on it. The sidebar always renders in the light colour scheme, so AppKit draws the selected row in Saddle (#71320D), where paper text holds 9.4:1. The token is the base colour: macOS 26's sidebar material tints what is rendered slightly, and the system adds that material.
- **Gilt** (`gilt`): gold tooling on the shell only: the iPhone header band's title and the Mac sidebar's section heads. It holds 6.3:1 on havana and 7.1:1 on havana-deep, but only 2.3:1 on paper, so it never sits on paper or card, and it never carries meaning.
- **Saddle** (`saddle` / `saddle-dark`): the accent for controls and marks (Flexoki orange-800, orange-400 in dark): links, stars, icons, the "Reading" status ink, the progress and reading-length bars, and the wash's edge. It holds 9.4:1 on paper and 8.5:1 on card; Saddle, Dark holds 5.8:1 on dark paper and 5.2:1 on dark card.
- **Saddle Fill, Dark** (`saddle-fill-dark`): what fills behind paper text in dark appearance (Flexoki orange-600): the Log button (`Theme.action`), and the AccentColor asset's dark value, which colours the system's prominent buttons and selected rows. White text holds 4.8:1 on it, and as a mark it holds 4.0:1 on dark paper. In light appearance these fills are Saddle (paper text 9.4:1). Saddle, Dark is too light for paper text, so it is used only as a mark on dark grounds.

### Neutral

- **Paper** (`paper` / `paper-dark`): the page background on every screen, and the text and symbol colour on the havana shell (14.3:1 on havana).
- **Card** (`card` / `card-dark`): reading cards, Now Reading strip cards, stat cards, and grouped rows on the page.
- **Rule** (`rule` / `rule-dark`): hairline dividers between rows, the resting border of a strip card, and the cover placeholder's fill.
- **Wash** (`wash` / `wash-dark`): pale tan fill that shows how far a reading has come. It is only ever drawn over a card.
- **Secondary Ink** (`ink-secondary` / `ink-secondary-dark`): authors, subtitles, the catalogue №, dates, counts, and the "Read" status. The system secondary grey falls just short of 4.5:1 on warm paper, so toku uses this colour instead.
- **Placeholder Ink** (`placeholder-ink` / `placeholder-ink-dark`, at 60% opacity): the quiet book glyph on a cover placeholder.
- Primary text uses the system primary label colour.

### Status Inks

Status inks colour a status's symbol and word, never a fill. The active states are Flexoki 600s in light appearance and 400s in dark; the settled states (Want to Read, Read) use Secondary Ink.

- **Want to Read**: secondary ink (`ink-secondary`). Most of a library is Want to Read, so it stays quiet; its symbol and word set it apart from Read.
- **Reading**: saddle (`saddle` / `saddle-dark`).
- **Read**: secondary ink (`ink-secondary`).
- **On Hold**: blue (`status-on-hold`, Flexoki blue-600, blue-300 in dark). It moved off orange so that it never shares the leather's orange family; 6.4:1 on paper, 6.1:1 on dark card.
- **Abandoned**: red (`status-abandoned`).

### Error Ink

- **Error Ink** (`error-ink` / `error-ink-dark`): failure text such as save errors, import and sync failures, and form validation. It replaces the system red, which falls short of 4.5:1. It shares the Abandoned ink's values, but the two roles are separate: an error is always a written message, and usually has a symbol beside it.

### Named Rules

**The Leather and Gilt Rule.** Havana and its saddle-brown accent are the only interface hue; gilt is their one companion, set only on the shell (the header band's title and the sidebar's section heads), never on paper or card and never for meaning. Covers are the only multicolour element. Placeholders, chips, and grounds stay neutral, never a random or per-book colour. Status inks (On Hold blue, Abandoned red) appear only as a symbol and a word. toku never uses brega's signal yellow.

**The Readable Ground Rule.** Every text colour holds 4.5:1 or better on every ground it sits on (paper, card, and wash), in light and dark. Secondary Ink is 5.7:1 on the light wash and 5.5:1 on the dark wash. Status inks appear on paper and card only, never on the wash: the dark On Hold and Abandoned inks drop below 4.5:1 on it.

**The Readable Error Rule.** Error text is Error Ink, never the system red. It holds 4.5:1 or better on paper and card in light and dark. An error is always worded, never signalled by colour alone.

**The Symbol-and-Word Rule.** Status is never shown by colour alone. Every status renders as its SF Symbol plus its word, in its ink (`StatusLabel`). Ratings use filled, half, and empty star shapes, and VoiceOver reads them as one value ("4.5 stars").

## Typography

**Display Font:** San Francisco (system), through SwiftUI text styles
**Body Font:** San Francisco (system)
**Label/Mono Font:** none. Numerals use San Francisco with tabular digits (`.monospacedDigit()`).

**Character:** Interface text uses only the platform's own type, so it scales with Dynamic Type and reads as native on iPhone and Mac. The brand faces (Space Grotesk, IBM Plex) are for marketing and the wordmark, not the app. Personality comes from the numbering and tabular figures, not from a typeface.

### Hierarchy

Sizes are the system defaults at the standard Dynamic Type size; every role scales with the user's setting.

- **Display** (Large Title, bold): the iPhone Reading header band title only, in gilt on havana.
- **Title** (Title 2, bold): the book title on the book detail screen.
- **Section** (Title 3, semibold): section heads on the page, such as "Want to Read".
- **Headline** (Headline): reading-card titles, the Now Reading strip head, and the detail screen's contributor line.
- **Count Line** (Headline weight regular, tabular): the screen-level tally under a title ("3 books · 23 finished in 2026").
- **Row Title** (Body, medium): book titles in rows and table cells.
- **Body** (Body): form fields and running text.
- **Subheadline** (Subheadline): authors and progress text on reading cards.
- **Callout / Footnote** (Callout, Footnote): notices, error lines, and match counts.
- **Label** (Caption): the status line in rows and cards (status, stars, catalogue №), and the day counts beside the reading-length bars.
- **Star** (Caption 2): rating stars.

### Named Rules

**The Tabular Rule.** Every number a reader might compare (catalogue №, page counts, progress, dates, day counts, stat values, tallies) uses tabular digits.

**The Catalogue Number Rule.** Every book has a quiet catalogue number: its order added, zero-padded to at least four digits, set as "№ 0412" in tabular Caption and Secondary Ink. On the Mac it is the table's first column (digits only, spoken as "№ 0412"). It is not sortable on its own, because Date Added sorts the same way.

**The System Type Rule.** Interface text uses only SwiftUI text styles (`.largeTitle` … `.caption2`), never fixed point sizes, so Dynamic Type applies everywhere.

## Layout

- **iPhone.** The tab bar holds Reading, Library, Stats, and More, and Reading is the first tab. The Reading screen hides the navigation bar and opens with the havana header band. The band extends under the status bar and stretches on overscroll (padding 12 top, 16 sides, 20 bottom). The cards follow it in a single column with 12 spacing and 16 page padding.
- **Mac.** A `NavigationSplitView` with the havana sidebar and the screen, plus the book inspector (340 wide, after a divider) beside the screens that list books (the library, Grid View, and Now Reading; not Statistics, Import, or Backup & Export). The window takes its title from the screen, and is at least 984 wide: the widest sidebar, the narrowest screen (380), and the inspector, which still fits a 1024-point screen. The sidebar sections are Reading (Now Reading), Library (All Books, Want to Read, Read, On Hold, Abandoned, then Grid View), Insights, and Manage, and every library row carries a count badge. The library is a native `Table` on paper with no alternating row colours. A Now Reading strip of compact washed cards (270 wide, spaced 10) sits above it on paper whenever no search or filter is active. The active-filters and count bar sits below the strip, on solid paper.
- **Reading column.** The Reading content is capped at 760 wide and centred, so cards do not stretch across wide windows.
- **Rhythm.** Spacing uses 2, 4, 8, 12, 16, and 20 (`spacing` tokens). Rows use 12 between cover and text and 3 between text lines. Rows are 8 vertical with a rule divider.
- **Accessibility sizes.** At accessibility Dynamic Type sizes, every horizontal row (reading card, book row, status line, grid card status) restacks vertically and line limits are lifted. Text is never truncated to keep a row on one line. The iPhone grid drops to one column, with each card as wide as the column, so its text fits inside the card.

## Elevation & Depth

The system is flat and tonal. Depth comes from three layers: paper (the page), card (a step darker, holding what you act on), and wash (pale tan, for progress only). Dividers are rule hairlines. Covers are the one exception. As physical objects they may carry a soft system shadow: a radius of 3 on the detail cover, and on grid cards a radius of 1 at rest and 4 when selected. No other surface casts a shadow.

### Named Rules

**The Flat Ground Rule.** Paper, cards, sidebar, and header band never cast or receive shadows. To separate surfaces, step from paper to card or add a rule hairline.

**The Plain Ground Rule.** The progress wash is decorative and drawn only at standard Dynamic Type sizes with Increase Contrast off. At accessibility sizes or with Increase Contrast on, only the 3-point saddle edge is drawn, so text always sits on one plain ground. Progress is always also written in the card's text, and the wash is hidden from VoiceOver.

## Shapes

Corners are gently rounded and grow with the object. Covers are 2 in table cells, 3 on strip cards, 4 in rows and reading cards, 6 on grid cards, and 10 on the detail screen. Strip cards and placeholders are 8, and reading cards and stat cards are 12. Status filter chips, removable filter chips, tag chips, and reading-length bars are capsules. Cover aspect is fixed at 2:3 (16×24, 36×54, 40×60, 48×72, 100×150, 140×210), so rows stay uniform whatever the image.

## Components

### Buttons

- **Primary (Log):** a bordered-prominent button tinted Saddle (Saddle Fill in dark appearance, `Theme.action`), with "Log" and a plus symbol in semibold. It sits at the trailing edge of each reading card and is the screen's one-tap action. Sheets and the detail screen use bordered-prominent buttons for their main action (Log Progress, Start Reading) and bordered buttons for secondary ones, at large control size.
- **Text links:** borderless buttons with text in the accent (`Theme.accent`), such as "See All 12" and "Try Again".
- **Logging leads while reading.** On the book screen of a book being read, logging comes first. On the Mac, an inline Log Progress form sits above the action buttons. On iPhone, "Log Progress" is the prominent action. Finish… is then a regular bordered button; it is prominent only when the book is not being read.
- **Log sheet:** the toolbar's confirmation button is "Log", next to Cancel. On iPhone the value field starts empty, with the last logged value as its prompt.
- **Destructive:** only inside context menus and confirmations ("Abandon…", "Delete Book…"), using the system destructive role.

### Chips

- **Status filter chip (iPhone library):** a Subheadline capsule with 7×14 padding. At rest it is regular weight in primary text on Card. When active it is semibold paper text on havana, reported to VoiceOver as selected. The active state uses the shell's havana pair, which keeps paper text at 14:1 or more in both appearances; Saddle, Dark is never used here.
- **Removable filter chip:** Footnote text and an xmark symbol on a capsule of the tint at 15% opacity, padding 4×10.
- **Tag / shelf chip:** Caption text on a capsule of the system quaternary fill, padding 4×8, in a flowing layout.

### Cards / Containers

- **Reading card:** a 12-radius card with 12 padding. It holds a cover (48×72), title (Headline), author (Subheadline, Secondary Ink), progress text ("p. 148 of 245 · 60%", tabular), and the Log button. The ground is the progress wash (see the Plain Ground Rule). A context menu offers Open, Log Progress…, and Abandon….
- **Now Reading strip card (Mac):** an 8-radius card, 270 wide, with 8 padding. It holds a 36×54 cover, title (Callout semibold), author, and progress, all on the same wash. A small prominent saddle "Log" button sits at the trailing edge. Its border is a 1-point rule hairline, which becomes a 2-point accent border when the card is selected.
- **Stat card:** an accent SF Symbol (Title 2), a bold tabular value (Title 3), and a Subheadline label, on a 12-radius card with 16 padding.

### Lists and Tables

- **Book row:** a 40×60 cover, title (Body medium, up to 2 lines), author (Subheadline, Secondary Ink), then one Caption status line: StatusLabel, stars, a flexible gap, and the catalogue № at the trailing edge. Where the list already names the status (Reading's Want to Read list), the row leaves out the StatusLabel (`showsStatus: false`).
- **Mac library table:** sits on paper with no alternating row colours. The columns are № (Secondary Ink, tabular), Title (16×24 cover, title in medium weight, subtitle in Caption), Author, Status (StatusLabel), Rating (stars, empty when unrated), Pages (tabular, empty when unknown), and Added (ISO date, tabular, Secondary Ink). The table never scrolls sideways: as the library narrows it drops Added, then Pages, then Rating, then №, and always keeps Title, Author, and Status (a 1024-point screen shows №, Title, Author, and Status; the default window adds Rating and Pages; about 1,200 points shows every column). Each set of columns is a new table, sized to the columns' minimum widths and widened to fill; hiding columns in place through customization crashed AppKit at launch (it animates the table while the first rows load), so the reader can't choose columns. Every column except № sorts, and the sort runs in the Rust core across all pages. More rows load as you scroll. The Load More bar appears only while a page is loading or after a page fails to load.

### Navigation

- **iPhone:** the native tab bar, tinted by the accent. The header band acts as the Reading screen's title, and pushed screens bring the navigation bar back.
- **Mac sidebar:** a native sidebar list on Havana, Deep, with its content background hidden, forced to the light colour scheme. It uses paper text, and its icons are fixed to paper (`listItemTint`) because the system would otherwise tint them with the accent, which almost vanishes on the sidebar. Section heads are gilt. The selected row is Saddle, drawn by AppKit. Status rows (Want to Read, Read, On Hold, Abandoned) and All Books carry count badges. The window title is lowercase "toku".

### Cover Placeholder

Used until a cover image exists, or when there is none: a rule-coloured block with a centred `book.closed` symbol in Placeholder Ink at 60% opacity, sized to 40% of the width up to 44. It carries no words and nothing for VoiceOver, because the title is always shown beside it.

### Progress Bar

On the book screen of a book being read, a progress line ("p. 250 of 496 · 50%", Subheadline, tabular) sits under the status, with a thin bar below it. The bar is a 5-high capsule, 160 wide (scaled with Caption), filled in saddle to the fraction over a rule track. VoiceOver skips the bar, because the line states the progress.

### Reading-Length Bar

A history row on the detail screen draws each past reading as a 6-high saddle capsule. Its length is the reading's days relative to the book's longest reading, with a maximum of 160 scaled with Caption and a minimum of 6. The day count ("12 days", tabular Caption, Secondary Ink) is always written beside it.

### Review and Notes

The book screen shows the reader's review and private notes read-only, each as its own section (Headline title, Body text, selectable, line breaks kept), between Shelves and Reading History. Several notes are listed newest first with a rule hairline between them. A section appears only when it has text; there are no empty placeholders. The publisher is a Details row. When Goodreads' read count is more than one, Reading History opens with "Read 3 times (Goodreads)" in tabular Subheadline and Secondary Ink, since it can exceed the dated readings listed below it.

## Do's and Don'ts

### Do

- **Do** use havana for the shell (the iPhone header band and the Mac sidebar), gilt for the shell's titles and section heads, and saddle for the one primary action per card and every control. Keep everything else on paper, card, and rule.
- **Do** render every status with `StatusLabel`: symbol plus word, in its ink.
- **Do** give every book its catalogue № ("№ 0412") and set every number in tabular digits.
- **Do** repeat any progress shown by wash or bar length in text beside it.
- **Do** use Secondary Ink (#575653 / #9F9D96), not the system secondary grey, for secondary text on paper, card, or wash.
- **Do** restack horizontal rows vertically and lift line limits at accessibility Dynamic Type sizes.
- **Do** make Log the leading action for a book being read; keep Finish… secondary.
- **Do** set error text in Error Ink (#AF3029 / #E8705F), not the system red.
- **Do** mark an active filter chip with havana and paper text (the shell pair), and resting chips with Card.
- **Do** drop the wash (keep its saddle edge) at accessibility sizes and under Increase Contrast.

### Don't

- **Don't** build a cover wall with stars as the library's primary view. Covers are fixed 2:3 objects in uniform rows.
- **Don't** introduce another interface hue beyond the leather and its gilt, per-book colours, or random placeholder colours. Covers are the only multicolour element.
- **Don't** show status, completion, or rating by colour alone.
- **Don't** set status inks on the wash or the havana shell.
- **Don't** put the ember dot (#AF3029) directly on havana (brand rule: it keeps its paper ring). The app UI does not use the ember dot.
- **Don't** use brand faces (Space Grotesk, IBM Plex) or fixed point sizes for interface text.
- **Don't** add shadows to paper, cards, the sidebar, or the header band.
- **Don't** set gilt on paper or card (2.3:1), or use it to mark state.
- **Don't** frame counts as goals or streaks. Tallies are neutral ("23 finished in 2026").
