# Design system

Source of truth for every screen of UDM. It describes the look its owner picked on 28 December 2026 out of many drawings. Whoever builds a screen needs nothing else.

Parts marked **Drawn** were picked as drawings: build them exactly. Everything else continues the same language and was decided here.

Contents: [What the app is](#what-the-app-is) · [Rules against clutter](#the-rules-against-clutter) · [Tokens](#tokens) · [Room](#room) · [The folder and its seam](#the-folder-and-its-seam) · [Pieces](#pieces) · [Motion](#motion) · [Moving around](#moving-around) · [Screens](#screens) · [Another device](#another-device) · [Dialogs](#dialogs) · [Start and end](#start-and-end) · [Words](#words) · [Keyboard and accessibility](#keyboard-and-accessibility) · [What cannot be promised](#what-cannot-be-promised) · [Where everything went](#where-everything-went) · [Before calling a screen done](#before-calling-a-screen-done)

## What the app is

A quiet Windows tool for people with big folders. In this order of importance:

1. **Make a patch** from two versions on this PC.
2. **Apply a patch** to a folder.
3. **Keep versions** of a folder and go back at any time.
4. **Add-ons** on top of a folder.
5. Exchange versions with friends. Useful, optional, and out of the way until someone asks for it.

Everything from 1 to 4 works alone, offline, without ever reading the word "friend".

**One picture carries the whole app:** a folder made of two pieces, the old version and the new one, held together by a seam with four heavy stitches. It is the logo, the folder page, the patch page and the progress. While UDM works, a thread runs up the seam and closes one stitch after another. That is the signature of the app, and the owner likes nothing better in it. Do not weaken it with a second progress bar beside it, and never let it run without real work behind it.

Four rules follow from the picture:

- **Old first, new second, everywhere.** The piece with the tab (upper left, or left) is the old or installed version, the other piece the new one. The same order holds in sentences ("V1.4.0 to V1.4.1"), menus and dialogs. The new one has the full tone, the old one the quieter tone.
- **Pieces that touch are both on this PC. Pieces that stand apart belong to two devices.** Together with the words "Stays on this PC" or "Goes to" this shows at a glance where something ends up.
- **On this PC it is one click.** Friends and devices show up only behind *Send to a device…*, in Settings, and in the "…" menu, and offer themselves only while sharing is on.
- **Which version is older comes from evidence only.** If the order of two versions is not known, the installed one takes the first piece, and a sentence says that the order is not known.

## The rules against clutter

Checked in review. A screen that breaks one is not done.

1. **One question per screen.** If it cannot be named in five words, split the screen.
2. **At most one filled accent button** in view. Everything else is a neutral button, a quiet button or a menu entry.
3. **No box inside a box.** A surface holds text and rows, separated by space or a 1 px line, never by more borders.
4. **No badges or pills.** State is a word in muted text, with a 7 px dot in front of it only when it needs attention.
5. **Say only what is not normal.** No "Ready", "Up to date", "None", "0 files". No empty sections.
6. **A row has two texts:** a name, and one muted line or one muted value. The rest is one click away.
7. **Helper text only where someone could lose something** or cannot guess the consequence. One sentence. Never explain a label by repeating it.
8. **At most one notice per screen**, the most urgent one, and it speaks in the place it is about: in the piece of the folder, in the row, in the foot. There are no notice boxes above the content.
9. Details (space needed, lists of files, who has it, ids) live behind **Details**, closed by default.
10. When in doubt, leave it out and leave space. The owner's first words were "it feels too cramped".

## Tokens

`theme.rs` is the only file with literal colours. Names below are the names in code.

### Neutral colours

| Token | Dark | Light | Use |
| --- | --- | --- | --- |
| `bg` | `#1c1c1c` | `#f3f3f3` | Window, title bar |
| `surface` | `#242424` | `#ffffff` | What lies on the window |
| `surface_raised` | `#2c2c2c` | `#ffffff` | Menus, dialogs, toasts |
| `surface_sunken` | `#171717` | `#ebebeb` | Track of a segmented control, a toggle that is off, empty bars |
| `button` | `#2f2f2f` | `#ffffff` | Neutral buttons, inputs, the chosen segment |
| `border` / `border_strong` | `#333333` / `#454545` | `#e5e5e5` / `#d1d1d1` | Outlines and lines / lower edge of buttons, menus, dialogs |
| `fg` | `#f0f0f0` | `#1a1a1a` | Text |
| `fg_muted` | `#a8a8a8` | `#5c5c5c` | Everything secondary |
| `fg_faint` | `#9a9a9a` | `#696969` | Entries that are off, hollow marks |
| `hover` / `pressed` | `#ffffff0f` / `#ffffff17` | `#0000000a` / `#00000012` | Overlays |
| `danger`, `on_danger` | `#ff99a4`, `#2b0a0e` | `#c42b1c`, `#ffffff` | Destructive, failed |
| `success` / `warning` | `#6ccb5f` / `#fce100` | `#0f7b0f` / `#9d5d00` | Dots and small glyphs only |
| `scrim` | `#00000099` | `#00000066` | Behind dialogs |

Derived tones are mixed from these and from the accent, so that they follow both. The hex values are what comes out with Graphite, for checking.

| Token | Mixed from | Dark | Light | Use |
| --- | --- | --- | --- | --- |
| `piece_old` | 45% `surface` in `bg` | `#202020` | `#f8f8f8` | The old piece of the folder |
| `panel` | `surface` at 62% opacity | `#212121` on `bg` | `#fafafa` on `bg` | Rows on Home; lets the faint logo through |
| `tile` | 5% `fg` in `surface` | `#2e2e2e` | `#f4f4f4` | Icon tiles |
| `tint` | 12% `accent` in `surface`, 9% in light | `#3c3c3c` | `#eaeaea` | The button that gets a version, the open section in Settings |
| `tint_hover` | 20%, 15% in light | `#4d4d4d` | `#dddddd` | That button under the pointer |
| `tint_border` | 24%, 22% in light | `#555555` | `#cdcdcd` | Its outline |
| `on_tint` | `accent_text`, moved toward `fg` until it has 4.5:1 on `tint_hover` | `#f0f0f0` | `#1b1b1b` | Words and glyphs on a tint |
| `piece` | 3.5% `accent` in `surface` | `#2b2b2b` | `#f7f7f7` | The folder: whole, or its new piece |
| `piece_hover` | 4% `fg` in `piece` | `#333333` | `#eeeeee` | New piece, and a row of Home, under the pointer. The old piece takes `surface` in dark, 80% `surface` in `bg` in light |
| `hole` | dark `surface_sunken`, light 10% `fg` in `bg` | `#171717` | `#dddddd` | A stitch that is not sewn |
| `calm` | 28% `accent` in `surface`, 24% in light | `#5d5d5d` | `#c8c8c8` | A seam that is done |
| `thread` | 50% `fg` in `surface` | `#8a8a8a` | `#8c8c8c` | The small chain of versions |
| `ghost` | 6% `accent` in `bg`, 4% in light | `#292929` | `#eaeaea` | The faint logo on the window |
| `ghost_surface` | 5% `accent` in `surface`, 4% in light | `#2e2e2e` | `#f6f6f6` | The faint logo inside a folder |

`fg_faint` and `thread` are a little stronger than in the drawings, where they missed 4.5:1 and 3:1.

### Accent

The owner asked for their colour "in more places and also in the background logo in the back", and of a version that also had it in every tile and glyph said "too much red but for the most part i like it". So it stands where it **says something**, and nowhere for decoration. **Full:** the one main button, what is sewn, what is chosen (the 3 px bar, toggles, ticks), links, the installed version in the small chain, the logo in the title bar. **As a tint:** the button in a row that gets a version, the open section in Settings, a seam that is done. **As a breath:** the faint logo and the new piece of the folder. Neutral stay text, tiles, glyphs, outlines, other buttons, people, and everything that warns, which with a red accent must still be told apart by its glyph and its words. Nothing that repeats in every row is in the accent, apart from the small mark of the installed version. Chosen in Settings; **Graphite** at the start.

| Name | Dark: `accent`, `on_accent`, `accent_text` | Light: `accent`, `on_accent`, `accent_text` |
| --- | --- | --- |
| Graphite | `#f0f0f0` `#1a1a1a` `#f0f0f0` | `#1b1b1b` `#ffffff` `#1b1b1b` |
| Teal | `#4fd1c0` `#00201c` `#6adccc` | `#00756a` `#ffffff` `#00695f` |
| Slate blue | `#6cb8ff` `#00223d` `#8cc8ff` | `#0063b1` `#ffffff` `#005a9e` |
| Moss | `#9bd67a` `#10240a` `#aee092` | `#3a7a1c` `#ffffff` `#336b19` |
| Amber | `#f5b461` `#2b1a00` `#f8c27e` | `#9a5200` `#ffffff` `#8a4a00` |
| Like Windows | the shade Windows fills its own buttons with (Light 2), `#000000`, the shade as text | Dark 1, `#ffffff`, the shade as text |

`accent_hover` is the accent with 8% of `bg` in it, which is visible for every accent and keeps 4.5:1 with `on_accent`. `accent_text` is for text in the accent colour and has 4.5:1 on `bg`, `surface` and `surface_raised`. With Graphite a link looks like text, so links are underlined under the pointer and always underlined inside a sentence. *Like Windows* is the very shade of Windows' own buttons and changes with it at once. The text on it is that of Windows, black in dark and white in light; only where that would not reach 4.5:1 is it the other one, so the shade itself is never moved. As text (`accent_text`) it is moved toward white or black until it has 4.5:1. Without a colour from Windows the entry is not offered.

### Type

`Segoe UI Variable Text`; `Segoe UI Variable Display` where the table says Display; `Cascadia Code` only for ids in *Advanced*. Numbers that change are tabular. **Nothing is smaller than 13.**

| Role | Size / line, weight |
| --- | --- |
| Version name in a piece | 34 / 44, 600 Display. 28 / 36 in a tight window. 26 / 34 if it has more than 17 characters |
| Headline of the foot | 26 / 34, 600 Display |
| Name of the page or folder (tab), dialog title | 22 / 30, 600 Display |
| Name of a device on the send page | 20 / 28, 600 Display |
| Body, buttons, names in rows | 15 / 22; names and section labels 600, buttons 500, the main button 600 |
| Second line of a row, path, date, keys, title bar | 13 / 18 |

The text size setting (Normal 1, Large 1.15, Larger 1.3) multiplies all of it and all lengths; radii and lines stay. Everything is laid out for the window divided by it, so 760 wide at *Larger* is 585. **Below 660 in that measure** the chain of versions is left out of the rows on Home, and a running seam takes the place of the size; the buttons of a foot have a line of their own under its words; a page that is then higher than the window scrolls as a whole.

### Radii, lines, shadows

14 for rows, menus, dialogs and toasts; 10 for buttons, inputs, tiles and menu rows; 21 for the corners of the folder; 9 for the corners at a gap between pieces; 4 for ticks and keys. Everything has a 1 px outline in `border`. Shadows only under what floats: menus and toasts `0 8 24`, `#00000066` dark, `#0000002e` light; dialogs `0 32 64 #00000047`.

## Room

All measures are design pixels: window pixels divided by the text size factor. The window is 1120 × 740 at the start and at least 760 × 560.

| | Roomy | Tight |
| --- | --- | --- |
| When | at least 1000 wide **and** 680 high | otherwise |
| `edge`, to the window's edge | 40 | 24 |
| `pad`, inside a surface | 28 | 24 |
| `gap`, between separate things | 24 | 24 |
| `row` | 68 | 60 |
| Top of the tab, height of the tab row | 52, 68 | 48, 60 |
| Text line, from the left of the surface | 92 (`pad` + 64) | 88 |
| Text line on the create and send pages | 108 | 88 |

- **The text line.** On every page names, headings, rows and the foot begin on one vertical line. Tiles, the back arrow and marks stand to the left of it.
- **Margins shrink first.** Then, below 900 wide, the text line moves to 76, tiles are 40, the parts of a folder become a menu (see [Folder page](#folder-page)), and what stands beside a button in a piece goes below it. Text wraps before anything is cut; only names and paths are shortened, in the middle, with the full text in a tooltip.
- **Large windows.** Content is at most 1360 wide and centred. The folder is at most 560 high on the folder page and 640 on the create, send and apply pages; the foot follows it. Rows are at most 96 high. What is left over stays empty.
- **Very little room** (below 660 design pixels, only reached with larger text): commands beside the tab move into "…", and the chain of versions on Home is left out.
- A page scrolls as a whole only if its fixed parts do not fit. Otherwise only its list scrolls, and the tab, the folder and the foot stay.

## The folder and its seam

**Drawn.** One surface, painted as paths, in the middle of every page except Home.

### Outline

`L`, `R` are the left and right of the content column, `T` the top of the tab, `B` = `T` + tab row, `F` the lower edge. `W` is the width of the tab: its content, at least 270 (336 on the create and send pages; 300 there when tight).

```text
(L,T)────────(L+W,T)
│   ←  Name          \            commands stand here, on bg
│      path           \
│                (L+W+tab row, B)───────────(R,B)
│                                               │
(L,F)───────────────────────────────────────(R,F)
```

The slope of the tab is 45°. Every corner is rounded with 21, where two edges are too short for it with less. Coordinates lie on half pixels, so that the outline is one sharp pixel.

**Whole:** the outline filled with `surface`. **Two pieces:** the same outline cut along the seam line; the old piece, with the tab, is filled with `piece_old`, the new one with `surface`. A whole folder has the faint logo inside when nothing stands there: `ghost_surface`, 760 square, cut off at the lower right, in the space right of the text.

### The seam line

It runs through the centre of the body (`B` to `F`). `h` is `F` − `B`, `w` is `R` − `L`.

| | Steep | Flat |
| --- | --- | --- |
| Where | folder page, apply, send to a device | create a patch |
| Angle to the horizontal | 72° | 20°, less if `h` is small: `atan(min(0.364, 0.78 × h / w))`, so that it always ends at the two sides |
| Runs | from the lower left to the upper right | the same |
| Passes through | the middle; on the send page 39% from the left | the middle |
| Scale `k` | `h / 330`, between 0.62 and 1.3 | `h / 486`, between 0.75 and 1.3 |
| Stitch: thickness, length, distance | 21`k`, 68`k`, 43`k` | 32`k`, 104`k`, 72`k` |
| Corner of a stitch | 0.3 × thickness | 0.22 × thickness |
| Thread | 4 | 6 |

Where two pieces touch, the seam itself is a 1 px line in `border` from edge to edge; the stitches and the thread lie on top of it.

Four stitches lie across the line at a right angle, centred, at −1.5, −0.5, 0.5 and 1.5 distances. Apart, the pieces are 26 from each other, measured across the gap, with corners of 9.

### States of the seam

| State | Pieces | Stitches and thread | Used for |
| --- | --- | --- | --- |
| **Rest** | touching | four in `hole`, no thread | two versions, nothing decided |
| **Sewing** `p` | touching | thread and stitches in `accent`, up to `p` | get, go back, switch, restore, apply, create |
| **Paused** `p` | touching | as sewing, standing still, at 50% opacity | a paused download |
| **Done** | whole | complete, in `calm` | the result, until the page is left |
| **Stopped** | touching | the thread and two stitches in `calm`, two in `hole` | an interrupted update. A drawing, not a measurement |
| **Apart** | 26 apart | four in `hole` across the gap | another device, or a version file from one |
| **Waiting** | as before | the four breathe | work without a known amount |
| **None** | whole | no stitches | only one version, lists |

**Sewing.** `p` is `LiveProgress::overall`, from 0 to 1. The line has the length `len`; the thread reaches from its lower end to `x = len × p`. A stitch whose centre is at `c` begins when the thread touches it: `e = clamp((x − c + t/2) / (1.7 t), 0, 1)` with the thickness `t`; its length is `0.5 t + (length − 0.5 t) × e`, growing to both sides of the thread. At `p` = 1 the thread reaches the upper end.

**Real, and smooth.** The value drawn follows the reported one within about 300 ms, never runs ahead of it and never goes back. Nothing is repainted while the end of the thread moves less than half a pixel: a job of three hours costs next to nothing.

**A failed or cancelled job** goes back to *Rest* in 320 ms; the foot or the piece says what happened. The thread never turns red.

### The small seam

**Drawn.** For rows, and for work that belongs to another page: 15 stitches of 4 × 14 with corners of 1.5, 7 apart, 158 wide (tight: 4.8 apart, 128 wide), on a 1 px line in `border_strong`. The first `round(15 p)` are in `accent`; each appears by growing from 20% of its height. Without a known amount the stitches that are there breathe. Beside it at the right: the amount or step in 13 muted, then a quiet ✕ *Cancel* if it can be cancelled.

### The chain of versions

**Drawn.** On Home, a piece of 12 × 12 with corners of 3.5 for each version, oldest at the left, joined by two small stitches (a line of 20 × 2 and two bars of 2.5 × 10). Kept versions are in `thread`, the installed one in `fg`, one that is not here is a hollow piece with 1.5 px in `fg_faint` after a plain 1 px line. At most five pieces: the last older kept ones, the installed one, the one on offer. Versions whose order is not known are not in it. It says nothing that the page does not say, so it has the row's name for screen readers and no tooltip of its own.

## Pieces

One of each in `ui/`. A screen does not draw its own.

| Piece | Measures |
| --- | --- |
| **Tile** | 44 square, radius 10, `tile` with a 1 px `border`, glyph 18 in `fg`; muted in quiet rows. 56 with corners of 14 and a glyph of 24 on the create and send pages (48 and 20 when tight). Glyphs come from the app's own icon set, never emoji |
| **Neutral button** | 36 high, 18 at the sides, radius 10, `button`, outline `border` with `border_strong` below. `hover` lies over it |
| **Get button** | the same in `tint` with an outline in `tint_border` and words in `on_tint`: gets a version from a row, where the main button would shout |
| **Main button** | the same in `accent`, no outline. The one of a page or a piece is **big**: 44 high, 28 at the sides, in the foot at least 148 wide |
| **Quiet button** | no fill and no outline until the pointer is on it, text and glyph `fg_muted`. Icon buttons are quiet, 36 square, with a 16 px glyph; the arrow in the tab has 22 in `fg`, as it fills only half of its box |
| **Button that is off** | 40% opacity, and a sentence near it says what is missing |
| **Input, dropdown** | 40 high, 14 at the sides, radius 10, `button`; when typing 2 px `accent` below. The error is a sentence below it in `danger` |
| **Toggle** | 40 × 20, thumb 12, in an area of 36 to click; "On" or "Off" in muted text to its left |
| **Segmented control** | track `surface_sunken`, 1 px `border`, padding 2, radius 10; segments 30 high, 16 at the sides, the chosen one `button` with an outline |
| **Row on the window** | `row` to 96 high, radius 14, `panel` with an outline; under the pointer `piece_hover` and `border_strong` |
| **Row on a surface** | at least `row` high, no fill, a 1 px line in `border` between rows from the text line to the right; under the pointer `hover`, radius 14 |
| **Chosen row** | `hover` and a bar of 3 at the left in `accent`, 22 from top and bottom |
| **Menu** | `surface_raised`, radius 14, padding 8, 250 to 460 wide, 6 from what opened it, always 12 inside the window. Rows 52 high, 56 with a second line, 14 at the sides, radius 10; glyph, name, at the right a muted word or the key. Lines with 8 around them. More than eight choices: a search field on top, and it scrolls at 320 |
| **Dialog** | see [Dialogs](#dialogs) |
| **Toast** | centred at the lower `edge`, at least 56 high, one at a time: a sentence, a muted second one, at most one quiet button, ✕. Gone after 7 s, not while the pointer or the focus is on it |
| **Foot** | 64 high, below the surface: at the text line a headline and one muted line, at the right the buttons, 12 apart, the main one last |
| **Line button** | the muted line of the foot as a small button with a chevron, when it can be changed: "**Stays on this PC,** in D:\Patches ⌄" |
| **Data bar** | 8 high, radius 4: `accent` for what must be fetched or written, `thread` for what is here, `border_strong` for the rest, with words below |
| **Disclosure** | "▸ Details" as a quiet button; what it opens stands at the text line |
| **Placeholder** | rows in `panel` without text, only after 200 ms |
| **Error** | in the place of the content: a glyph in `danger`, what happened, what to do, *Try again*, *Details*. The words come from `udm_api::explain` |
| **Drop place** | the piece itself: under dragged files its outline is 2 px in `fg` |

**The faint logo** lies behind Home only: 920 square, its left 756 from the right edge of the window, its top at 8, in `ghost`. The old half of the logo is always drawn at 45% of the new one's opacity. In the title bar the small drawing (`logo-small.svg`, up to 32 px) at 18. It is drawn in `accent_text`, so that both follow theme and accent.

## Motion

| What | How |
| --- | --- |
| Pointer over a control | 100 ms |
| Segmented control | the chosen segment glides, 180 ms |
| Menu, toast | fade and 4 or 8 px, 120 and 180 ms |
| Dialog, Settings | it and the dimmed page behind it fade in together where it stands, 180 ms, and out the same way. It does not slide, and nothing inside it moves on its own: the owner called the old way, where the box came down while its content went up, ugly |
| Section of Settings | the bar glides, the new content fades in where it stands, 180 ms |
| Page | its content fades in, 260 ms; the frame does not move |
| **Row of Home to folder page** | the row grows into the folder, and its name moves into the tab: 320 ms, `1 − (1 − t)^3.4`. Back the same way |
| Seam and pieces between two pages or states | position, angle and gap glide, 380 ms, `1 − (1 − t)^4` |
| Done | the seam goes from `accent` to `calm` in 900 ms after 150 ms, and the pieces become one in 300 ms |
| Waiting | each stitch 1 → 0.35 → 1 in 2.4 s, one 0.2 s after the other |

Only entering is animated where the toolkit cannot animate leaving. Nothing moves that nobody caused, except the seam at work.

**Reduce motion** (the setting, or Windows' own): nothing glides, fades or breathes. Shape and page are there at once. The seam still shows real progress, in quarters: the thread stands at the last full quarter and only whole stitches appear. The words beside it carry the exact amount.

## Moving around

There are no tabs, no side panels and no status bar. The window shows **one page at a time**.

```text
┌──────────────────────────────────────────────────────────────┐
│ ▣ UDM                                               —  ▢  ✕  │  44
│  ╭──────────────────╮                                         │
│  │ ←  Name ⌄        │╲      [Versions|Add-ons|Files]  [ ] …  │  tab row
│  │    path          │ ╲────────────────────────────────────╮ │
│  │                                                         │ │
│  │                        the folder                       │ │
│  ╰─────────────────────────────────────────────────────────╯ │
│       Headline                                    [ Button ]  │  foot
└──────────────────────────────────────────────────────────────┘
```

- **Title bar:** 44 high, `bg`, no line below; logo, "UDM", the window buttons 46 wide. With sample data the muted words "Sample data" follow. The title for the taskbar is "Project Meridian — UDM".
- **Pages:** Home; folder (Versions, Add-ons, Files); create a patch; send to a device; apply a patch; friends; activity. Short decisions, forms and the settings are dialogs.
- **The arrow** in the tab leads back to the page one came from; so do `Alt+Left`, the back button of a mouse, and `Escape` when nothing is open and nothing is being typed. Home has no arrow. The way back is remembered for 32 pages. Coming back restores the scroll position and the focus.
- **The name in the tab** is a button on the folder and create pages. It opens the folders, last opened first, each with its installed version, then *Add a folder…*. Choosing one shows the same kind of page for that folder and does not lengthen the way back. On other pages the tab only names the page.
- **Leaving never cancels.** No page asks "are you sure" and no job stops because one looks elsewhere.

**Work goes on** when its page is left:

| Work | On its page | On the folder page | On Home |
| --- | --- | --- | --- |
| Get, go back, switch, restore, apply | the large seam | the large seam | the row: small seam, amount, ✕ |
| Creating a patch | the large seam | a line below the folder: "Creating the patch", small seam, amount, ✕; a click opens the page | the row, as above; a click on the seam opens the page |
| Reading, checking, saving a version file, sharing | – | that line below the folder | the row |
| Work without a folder: freeing up space, moving kept versions, updating the app | where it was started | – | a word at the lower edge, see [Home](#home) |

When work ends and its page is in view, the page says so. Otherwise a toast does, with one way on: "Patch created, 1.4 GB" *Show in folder*; "Project Meridian is now V1.4.2" *Open*. A failure elsewhere: its title and *Look*, which opens the page or Activity. A toast never offers to do something that cannot be undone.

**Pages keep what was filled in.** A create page that was left is there as it was when it is opened again for the same folder; the apply page keeps its file and folder. It starts fresh after its work is done and it was left, or when it is opened with sides or a file of its own. One page per folder and one for folders outside UDM; at most 16 are remembered, and they last until UDM is closed.

**Files from outside** (dropped, opened in Explorer, or handed over by a second start of UDM) lead to a page or dialog and never start anything:

| What | Where it leads |
| --- | --- |
| `.udmpatch` | Apply a patch, with it |
| `.udmaddon` | *Add an add-on*, for the open folder if there is one |
| `.udmlist` | Create a patch, as Old |
| Another file or a folder | *Add a folder*, filled in; an open create or apply page takes a folder for itself |
| Two folders | Create a patch: the first as Old, the second as New |
| More | the first, and "One at a time: only the first one was opened." |
| Something else | "That could not be opened. UDM opens folders, patches, add-ons and version files." |

While files are dragged over the window it dims, and in the middle stands "Drop to open" with "A folder, a patch or an add-on. Two folders make a patch." On the create and apply pages the pieces show themselves as places to drop instead. Dropped beside them a file still goes where it fits. A second start brings the window to the front and hands its file over. If a dialog holds something typed, a toast asks first: "Winter.udmpatch is waiting." *Open it now*.

**The next start** always shows Home. UDM remembers the order of the folders and where patches were last saved. An update that was interrupted waits in its row. Half-filled pages are not kept. The file that remembers this is read as untrusted input.

## Screens

### Home

**Drawn.** "Which folder?"

```text
Folders                                   [Apply a patch] [Create patch]
5 on this PC, 181 GB

▭ Project Meridian     ▪▪▪▪▪▪▪───────     0.9 of 1.9 GB  ✕        48 GB
  V1.4.1
▭ Orbital Sandbox      ▪┼┼■──□            [Get Milestone 12]      12 GB
  Milestone 11
▭ Skyline Racers       ▪┼┼■                                       31 GB
  Season 3

+ Add folder   Friends                                         ⚙ Settings
```

- **Header** at `edge`, without a folder shape: the title and one muted line. At the right *Apply a patch* and the main button *Create patch*.
- **A row** is one large button to the folder page: tile, name with the installed version below, chain, at most one button, size at the right. Columns: 44, 1.15 parts, 160, 1 part (at least 200), 64, with gaps of 20 (tight: 44, 1 part, 130, 170, 56, with gaps of 16). Rows are 12 apart (tight 10). They share the height that is there, between `row` and 96.
- **The button** is the obvious next step and only there if there is one:

| Folder | Second line | Button |
| --- | --- | --- |
| Another version on offer that is not older | "V1.4.1" | *Get V1.4.2*. More than 16 characters: *Get it*, with the full name for screen readers and as tooltip |
| Files changed | "V1.4.1, files changed" | – |
| Interrupted | dot, "Update interrupted" | *Resume or restore…* |
| Not found | dot, "Not found" | *Find folder…* |
| First reading | "Reading files" | small seam |
| Working | what it is doing | small seam, amount, ✕ |
| Unknown | "Unknown version" | – |
| Shared folder without files yet | "Nothing downloaded yet" | *Get …* |

- An offer that is older than what is installed is not announced here; it is one of the versions on the folder page.
- **Order:** what waits for a decision first, then last opened first. An interrupted update of a folder that is not in UDM has a row too.
- **Lower edge:** *Add folder* at the left and *Settings* at the right, quiet. *Friends* only while sharing is on, with a dot when something new was offered. Left of *Settings* one quiet line about work without a folder and about what failed: "Freeing up space, 38%", "1 task failed" with a dot, or for a minute "Freed 4.6 GB"; it opens Activity. Nothing to say, nothing there.
- **Many folders:** only the visible rows are drawn, the lower edge stays, the edge of the list fades where there is more. From nine folders on a magnifier stands left of *Apply a patch*; `Ctrl+F` works always. The field is 280 wide and takes its place; it looks at names and paths. Nothing found: "No folder is called “xyz”." `Escape` empties and closes it.
- **No folders:** "What do you want to do?" and three rows in the same shape, 96 high: *Add a folder*, "Keep its versions and go back to them"; *Apply a patch*, "Update a folder with a file"; *Create a patch*, "From two folders on this PC"; their keys at the right. Below them, muted: "Or drop a folder or a patch anywhere." Nothing in the header.
- **Loading:** nothing for 200 ms, then three empty rows. **Error:** the error in place of the rows; the header and *Settings* stay.

*Get* on Home does what it does on the folder page and stays on Home.

### Folder page

**Drawn.** "What is in it, and what is next?" The tab has the name with a chevron and the path below. At the right the segmented control Versions, Add-ons, Files; 24 further *Create patch*, neutral, since the main button is in the folder; and "…". Below 900 wide the segmented control is one button with the name of the part and a chevron.

#### Versions

The folder with the steep seam: at the left the installed version, at the right the one that could come next.

```text
╭ ←  Project Meridian ⌄ ╲
│    D:\Games\Project…   ╲──────────────────────────────────╮
│                              ▰                             │
│      Installed              ▰        Available             │
│      V1.4.1                ▰         V1.4.2                │
│      Released November 30 ▰          Released December 28  │
│                                                            │
│      48 GB on this PC              [ Get V1.4.2 ] 1.9 GB from Robin
╰────────────────────────────────────────────────────────────╯
       Other versions
  ▣    V1.4.0          Released October 14, 2026          On this PC
  ▣    V1.3.9        • Release date disputed              On this PC
  ?    Unknown version Shared December 28, 2026    5.0 GB from Robin
```

- **A piece** has a label (15 muted), the version's name, a date with its word (15 muted), and 28 below (tight 20) an action line of at least 44. The left text begins at the text line; the right one 112 from the middle (tight 92). The block is centred in height.
- **Which version stands at the right:** the one that is on offer and not older; else the newest one that is known to be newer and complete on this PC (after going back). Otherwise the folder is whole, with the installed version alone and the faint logo.
- **Height:** the folder takes what the list leaves, between 260 (tight 216) and 560. If the space below the tab row cannot hold 260, the label and two rows, the list folds into one row: "Other versions" and, muted, "V1.4.0, V1.3.9 and an unknown one ⌄". Unfolded, the folder takes its least height and the list scrolls.

What the two pieces say:

| Situation | Left piece | Right piece | Seam |
| --- | --- | --- | --- |
| Newer version on offer | Installed, name, date, "48 GB on this PC" | Available, name, date, **Get V1.4.2**, "1.9 GB from Robin" | rest |
| The same, everything is here | the same | the button is **Update to V1.4.2**, beside it "On this PC" | rest |
| Size not known yet | the same | "Size not known yet, from Robin" | rest |
| Order not known | the same | under the date "Which one is newer is not known." | rest |
| Alternative, or gone separate ways | the same | "Neither one is newer." | rest |
| Nobody reachable has it | the same | no button; "Not available. Robin has it but is offline." | rest |
| Nothing newer, or one version only | Installed, name, date, size | – | none |
| No name known | "Unknown version" in `fg_muted` | | |
| Nothing downloaded yet | "Nothing downloaded yet" | Available, name, date, **Get …** | rest |
| Working out what changes | as before | "Comparing", *Cancel* | waiting |
| Getting it | Installed | "Getting it from Robin", name, date, *Cancel*, *Pause* as a quiet button, "0.6 of 1.9 GB" | sewing |
| Nothing to download | Installed | "Changing to it" | sewing |
| Going back | "Going back", the older version, *Cancel*, step | Installed, the newer version | sewing |
| Restoring | "Restoring", *Cancel*, step | – (one piece, small seam in the action line) | none |
| Paused | as above | "Paused", *Resume*, *Cancel*, amount | paused |
| Cannot be cancelled now | as above | *Cancel* is off; "It cannot be cancelled right now." | sewing |
| **Afterwards**, newer or not known | "Before", the earlier version, *Go back* | Installed, the new version, size | done |
| **Afterwards**, gone back | Installed, the older version, size | "Before", the newer version, *Update to V1.4.1* | done |
| Failed | Installed | the failure's title in place of the label with a `danger` glyph, its advice in place of the date, *Try again*, *Details* | rest |
| Interrupted | dot, "Updating was interrupted", name, "Nothing is lost." and the two buttons *Put everything back* and **Finish the update**, each only if it is possible | what it was changing to, if known | stopped |
| Files changed | "Installed, files changed", name, "2 files are different and 1 file is missing", *Keep as a new version*, *Restore…* | as otherwise | as otherwise |
| Found damaged by a check | "Some files are different", name, the count, *Restore…* | as otherwise | as otherwise |
| Folder not found | dot, "Folder not found", name, "Was it moved, or is its drive disconnected?", **Find folder…** | – | none |
| First reading | "Reading the files for the first time", small seam, amount, ✕ | – | none |

"Before" stays until the page is left. It is there only if that version was kept: otherwise the folder is whole. Of several situations the most urgent one speaks, in this order: interrupted, not found, first reading, changed, damaged, add-ons switched off by an update ("Better Lighting was switched off by an update", *Review*, in the action line of the left piece), another version on offer.

**The amount** beside *Cancel* is the step in words with what it has done: "0.6 of 1.9 GB" while downloading or packing, "Reading files, 12 of 48 GB" while reading, and only the words in the other steps ("Checking", "Putting files in place"). If the time left is known: "0.6 of 1.9 GB, 4 minutes left". Percentages and speed are in Activity. What cancelling costs is said while it costs something: "Cancelling now puts every file back."

**Other versions** are all that are not in the folder above. Rows as wide as the folder, without a line between them: tile, name (190 wide, 600), date, value at the right.

- **Tile:** a clock for a version that was here before, a cloud with an arrow for one that has to be fetched, a question mark for an unknown one. Muted until the pointer is on the row.
- **Value:** "On this PC", "1.9 GB from Robin", "Size not known yet", "Nothing to download", "Not available".
- **Order:** newest first where that is known, as the engine gives it. Versions whose order is not known and those that went separate ways come last, 10 px apart from the rest.
- **Dates** always with their word: "Released", "Shared", "First seen". Disputed: a dot and "Release date disputed". Two versions that would read the same on one day show the time as well.
- Under the pointer or with the focus the value makes room for *Create patch* (quiet, only if the version's files are here) and the one action: *Go back* only for versions known to be older, *Update* for newer ones, *Get it* if something must be fetched, otherwise *Switch*. *Create patch* opens the create page with this version and the installed one, in the right order.
- The list is drawn only where it is visible: a folder can have hundreds of versions.
- Failed to load: the error stands in place of the list, and the folder above stays.

**Details of a version** open below its row, in the same rounded shape, one at a time; the row stays marked with the bar. For the two versions in the folder they open directly below it, under the version's name: a click on the text of a piece does that. From top to bottom, only what is known:

1. Notes, at most six lines, then *More*.
2. A disagreement: "People disagree about the release date." *Choose which is right…*
3. Two columns, label muted and 140 wide: Version number; Released, with ", according to Robin" or ", only an estimate"; Shared; Installed; Last scanned; Order; Who has it ("Robin, online; Sam, offline"); Keeping it uses.
4. Buttons: *Edit…*, *Newer or older…*, *Remove from this PC…*
5. **Advanced**, closed: First seen; where name, number and date come from; how the order is known; channel; size in full with the number of files; content fingerprint in `Cascadia Code`; the tick *Always keep on this PC*.

#### The "…" menu of a folder

*Open in Explorer* · *Rename…* (in place: the name in the tab becomes a field with *Save name* and *Cancel*) · line · *Check files* · *Keep as a new version…* · *Save a version file…* · line · *Send to a device…* · *Keep previous versions* ▸ · *Free up space…* · line · *Apply a patch…* `Ctrl+O` · *Settings* `Ctrl+,` · line · *Remove from library…*

Entries that make no sense at the moment (a folder that is missing or busy) are off. *Keep previous versions* shows the seven choices, each with its meaning as second line and the chosen one marked. Fewer than before is confirmed, since versions can be lost with it.

#### Add-ons

**Drawn.** "What is switched on?" A whole folder with rows 16 higher than `row`: tile, name with its version, one muted line ("12 files replaced, 2 added, 640 MB"), "On" or "Off" and the toggle, then "…". Below the last row, at the text line, *Add an add-on…*. The faint logo at the lower right.

- **Switching changes nothing yet.** The foot rises: "Not applied yet" with "Better Lighting goes off." and the main button *Apply changes…*, beside it *Discard*. Applying goes through the same preview as any other change.
- **Profiles** only show once there is one: above the rows a dropdown with the profile's name, *Original files* among them, beside it "In use" or the button *Use this…*, and "…" with *New profile…*, *Rename…*, *Duplicate…*, *Delete profile…*. Without a profile, "…" of the first add-on leads there too, and adding an add-on offers to make one.
- **Order** matters where add-ons change the same files: a grip at the left of the row under the pointer, *Move up* and *Move down* in "…", `Alt+Up` and `Alt+Down`. The muted line says what loses: "14 files come from Better Lighting instead".
- **One that does not fit** has its name in `fg_faint`, the toggle off and disabled, and the reason as its muted line with a dot. One that changes protected files can never be switched on; the tooltip names the files.
- "…" of an add-on: *Move up*, *Move down*, *Export add-on…*, *Delete add-on…*; an add-on in use cannot be deleted, and the entry says so.
- None yet: "Add-ons change some files, such as better textures." and *Add an add-on…*. Before a version is there: "Add-ons can be added once a version is in the folder."

#### Files

"What belongs to it?" A whole folder. First line: "1,204 files, 48 GB". Then *Leave out*: each pattern a row with ✕ (*Include again*), a field with *Add* and the help "* is any name, ** any folders below.", and "Often left out here:" with suggestions as quiet buttons. After a change the foot rises: "Not saved yet", "Saving reads the files again. None are deleted.", *Discard* and the main button *Save and read again*. *Details* holds examples of what is left out and what cannot be part of a version, with the reason.

The drawing shows "Changes since V1.4.0" with a size for each file. The engine cannot tell that, so it is not there.

### Create a patch

**Drawn: "first what, then where".** "Which two versions?" The folder with the flat seam. In the tab the folder's name with a chevron and "Create patch" below; at the right of the tab row a quiet button *Options…*.

```text
╭ ←  Project Meridian ⌄ ╲
│    Create patch        ╲──────────────────────────────────╮
│                                                    ╱       │
│   ▣   Old                              ▰      ╱            │
│       V1.4.0 ⌄                    ▰      ╱                 │
│       This PC                ▰      ╱                      │
│       Released October 14 ▰    ╱        ▣   New            │
│                       ╱                     V1.4.1 ⌄       │
│              ╱                              This PC        │
│     ╱                                       Released Nov…  │
╰────────────────────────────────────────────────────────────╯
       Turns V1.4.0 into V1.4.1   [▭ Send to a device…] [Create patch]
       Stays on this PC, in D:\Patches ⌄
```

- **Each piece is one large button**, with the outline of the piece for the pointer and the focus. In it: tile, label, version (Old in `fg_muted`, New in `fg`) with a chevron, where it is, and its date or path in 13 muted. Old begins 32 from the left and 48 below the top of the body (tight 24 and 28); New is anchored at the lower right with the same distances, its text at least 366 wide from the edge of the window's column. A name is at most 56% of the width.
- **Where it is:** "This PC", "Another folder on this PC", "From a version file". An empty piece says "Choose" with "A version or a folder on this PC", for Old also "or a version file".
- **The menus of the pieces:** the versions on this PC with their date, the installed one with the word "Installed"; *From another folder in UDM…*, a list with search; *Another folder on this PC…*; for Old also *A version file from somebody…*; *Swap old and new*, unless Old is a version file.
- **Filled in when it opens.** From a folder: New is the installed version, Old the one before it; from a version's row that version and the installed one. Nothing is filled in if it is not certain which came before. Choosing one side fills the other only where the choice is as good as made. From Home it opens for the folder that was opened last if that has two versions here, otherwise empty.
- **The foot** says what the patch does. The size is not known before it is made, and the page does not guess. The line button chooses the place: the last one, *Next to the folder*, *Documents*, *Choose place and name…*. If the name is taken the line reads "That name is taken, so this one gets a number."
- **Options…** is a dialog with *Speed or size* (Fast, Balanced, Smallest), *Name* and *Notes*. Nobody has to open it.
- **Not ready:** the headline says what is missing ("Choose the old version"), both buttons are off. The same on both sides: "These are identical. There is nothing to patch." A side that cannot be used says why in its last line, with a dot.
- Choosing the folder is one thing, the order another: if New is known to be older than Old, the foot says "Goes back from V1.4.1 to V1.4.0" and it can still be made.

**Working.** The chevrons, *Options…* and both buttons go; the pieces stay and are no longer buttons. The seam is sewn. Foot: "Creating the patch", the amount below ("1.2 of 1.9 GB"), and *Cancel*, big and neutral. This is the picture the owner loves: large, calm, nothing else on it.

**Done.** The pieces become one, the seam goes grey. Upper left: tile with a file, "Patch file", "V1.4.0 to V1.4.1", its place. Lower right: "Size", "1.4 GB", "Instead of 48 GB". Foot: "Patch created", "312 files changed, 41 added, 9 removed", *Show in folder*, and the main button *Done*, which leads back to where one came from. If Old was another folder on this PC, *Apply it there…* stands before *Show in folder* and opens the apply page with both filled in.

**Not done.** Cancelled: the page as before, with "Cancelled. Nothing was changed." as the line until something is changed. Failed: the failure's title and advice in the foot, *Details*, and *Try again*. Both sides turned out the same: "These are identical." and "There is nothing to patch."

**A version file as Old** moves the pieces apart, since the old version is on another device: "Old", its file name, "From a version file". The line button then says "**A file to send back,** in D:\Patches ⌄", and afterwards "Patch created" with "Send it back. It opens in UDM."

### Apply a patch

**Drawn.** "What does this patch change?" The folder with the steep seam, centred, "Apply a patch" in the tab, at the right *Open another file…*.

| Left piece | Right piece |
| --- | --- |
| "Folder", its name with a chevron, its path | "Patch", "V1.4.1 to V1.4.2", "1.9 GB, in D:\Downloads" |

- The menu of the left piece lists the folders in UDM, those the patch fits first with the word "Fits", then *Another folder…*. With exactly one that fits it is chosen already. The right piece opens another file.
- If the patch does not say which version it starts from, or it is not known here, the name is only the new version, or the file's name.
- **Who made it** is the last line of the right piece: "Signed by Robin". With a dot: "Nobody has signed this patch." or "Signed by someone you don't know.", both followed by "Apply only patches you trust. Nothing in it is ever run."
- **Empty:** both pieces are places to drop, with "Drop a patch here" or "Drop a folder here" and a button to choose. A patch that fits none of the folders: "It fits none of your folders." with *Choose folder…*.

| Situation | Foot |
| --- | --- |
| Comparing | "Comparing", "Your files are only read." |
| Ready | "Project Meridian becomes V1.4.2", the line button "V1.4.1 stays on this PC, so you can go back ⌄" or "V1.4.1 will be gone from this PC ⌄", *Details*, **Apply patch** |
| Something has to be decided | the same headline, a dot and the reason in place of the line, **Apply patch…**, which opens [the decision](#the-decision) |
| Older than what is there | "Project Meridian goes back to V1.4.0" |
| Does not fit | "This patch does not fit", "It is made for V1.4.0. Project Meridian has V1.4.1.", or "for another version" if that is not known; the button is off |
| Already there | "Project Meridian has V1.4.2 already", "There is nothing to do." |
| Working | "Applying the patch", amount, *Pause* if possible, *Cancel* |
| Done | "Project Meridian is now V1.4.2", "V1.4.1 stays on this PC." if that is true, *Go back to V1.4.1* if possible, **Done**, which opens the folder |

### Getting, going back, switching

*Get*, *Update*, *Go back*, *Switch* and *Restore* are the same thing in different directions, and all are sewn on the folder page. What is about to happen is always worked out first (`preview_update`); while that runs, the button is replaced by "Comparing" and *Cancel*.

It then **goes ahead by itself** only if nothing can be lost and nothing needs a decision: the version is known to be newer, what is there now is kept, there is room, no file of the user is in the way, no program holds the folder open, no add-on is switched off. In every other case, and always for going back, switching and restoring, the decision is asked for.

#### The decision

One dialog, 560 wide, from top to bottom: the title says it all ("Go back to V1.4.0"); "Project Meridian is V1.4.1 now."; the data bar with "47 GB already on this PC" and "1.9 GB to download"; the tick *Keep V1.4.1 so I can come back (1.4 GB)*, below it "Without this, V1.4.1 is gone from this PC." when it is off; at most one notice; *Details*, closed; the buttons.

The notice is the first that applies: a program holds files open (*Check again*); some of it is not available (who has it, *Check again*); not enough space (*Free up space…*, which leads back here); files of the user are in the way (the choice *Keep my copies* or *Replace them*, never decided beforehand); a restore that loses changes; add-ons that will be switched off. *Details* has the notes, the order of the two versions and how it is known, the space it needs, the change in size, where it comes from and how long it takes, and the changed files by kind with their names.

The main button is a verb: *Update*, *Get it*, *Go back*, *Switch*, *Restore*, *Apply*. `Enter` presses it, except where files of the user would be lost. Pressing it closes the dialog; the page shows the work.

#### An interrupted update

On the folder page the left piece says it with the two buttons (see the table there). From Home the same choice is a dialog: "Update interrupted", "Updating Skyline Racers stopped halfway. Your files are safe.", *Details* with the path and the start, *Put everything back* and *Finish the update*. Neither is taken by `Enter`. Three damaged cases:

- Neither is possible: "UDM cannot read its own record of the update, so it can neither finish nor undo it. The files are left as they are." and *Remove from library…*.
- Only putting back: only that button.
- Only finishing: only that button, with "It takes what the folder holds now as its version."

### Friends

A page, reached from Home's lower edge while sharing is on, from the send page and from Settings. "Friends" in the tab; at the right *Invite…* and "…" with *Enter invitation…* and *New group…*. A whole folder, a list with up to three labels:

- **Offered to you:** folders that are not on this PC yet. Tile, name, "From Sam, V1.4.2, 42 GB", the button *Get it…*. Below them, folders that are on this PC and can be followed: "Following Robin ⌄" or *Follow ⌄* with *Tell me about Robin's versions*, *Install Robin's versions automatically…* (confirmed), *Stop following*.
- **Friends:** tile with a monitor, name, one muted line: presence, and what goes back and forth ("Online. Gets Project Meridian from you."). "…": *Stop sharing …* for each folder, *Block…* or *Unblock*, *Remove friend…*.
- **Groups:** name, "5 members, Hollow Reach and Voxel Workshop"; a click opens the group.

Opened for one folder (*Who can get this…* on the send page), it begins with that folder and who has access.

**Sharing is off:** the page is one sentence and one button: "Friends can get versions straight from this PC, and you from theirs. Nothing is sent before you choose to." *Turn on sharing*. **On, but nobody yet:** "Invite someone first. No account is needed." *Invite…*, *Enter invitation…*. **Not connected:** one muted line at the top: "Connecting" or "On this network only".

### Activity

A page, reached from the line on Home, from Settings, and with `Ctrl+J`. "What is UDM doing?" A whole folder with rows:

- **Now:** title ("Downloading Orbital Sandbox"), below it the step, the small seam, at the right "35%, 68 MB/s, 4 minutes left", *Pause*, ✕. A click goes to its page, where there is one.
- **Waiting for you:** interrupted updates (*Resume or restore…*) and what failed, with a dot, its reason and advice: *Try again*, *Look again* where the change must be compared afresh, *Details*, ✕ *Remove from the list*.
- **By day:** what is over, one line each: "Patch created for Project Meridian", "1.4 GB instead of 48 GB". At the end *Clear finished*.

Nothing yet: "What UDM does is listed here." No totals, no statistics.

### Settings

**A popup, not a page**, over the dimmed page one was on: 760 × 560 in the middle, `surface_raised`, corners of 14, no folder shape. At the left, 212 wide, "Settings" and the sections *General, Storage, Sharing, Advanced, About & updates*, each 40 high with a glyph, the open one with the bar of 3; at the right the section's name, ✕, and its rows, which scroll on their own. A row has a name, at most one muted line, and the control at the right, with a 1 px line between rows. In a small window it keeps 24 to the edges; where that leaves less than 700, the sections stand above the rows without glyphs.

A click beside it, `Escape`, ✕ and `Ctrl+,` close it, and one is exactly where one was: nothing reloads, work goes on. The click beside it presses nothing below. **Everything is saved as it is changed**, and a value typed halfway is taken on closing if it is valid, so leaving never loses anything. *Free up space…* and *Keyboard shortcuts* open in its place and lead back to it.

| Part | Rows |
| --- | --- |
| **General** | Theme: *Windows, Dark, Light* · Accent colour: first *Like Windows* by name with a dot of its colour, then a dot of 22 in a target of 34 for each other, named by its tooltip; the chosen one with a ring of 2 in `fg` and its name as the line of the row ("Your Windows colour" for the first) · Text size: *Normal, Large, Larger* · Reduce motion · 24 of space · Kept versions, for new folders, with the meaning of the choice as its line, and *How many* or *Space limit per folder* below it where the choice needs it · Patches are saved in, with the folder · Sharing, "Exchange versions with friends" or, when off, "Nothing is sent or received." · **Window:** *When I close the window: Keep running in the tray* (at the start), *Quit UDM* · *When I minimise the window: To the taskbar* (at the start), *To the tray* · *Start with Windows*, off at the start, "Starts quietly in the tray."; off as well where the Task Manager turned it off, and turning it on here undoes that |
| **Storage** | the data bar of the disk · "4.6 GB can be freed", *Free up space…* · *By folder*, closed · *Where kept versions are stored*, *Choose folder…*, *Use the default*, or that they are being moved |
| **Sharing**, only while it is on | *Name of this PC*, "Friends see this name." · *Tell me about new versions* · *Connection* · *Download limit*, *Upload limit* · *Friends and groups*, opens that page |
| **Advanced** | *Speed or size* · *Block size* · *Find friends on this network* · *Connect through a server when needed* · *A server of your own* · *File for somebody who helps you*, *Export diagnostics…* · *ID of this PC* |
| **About** | the version with its state and *Check now* or *Download and install* · *When there is an update* · *Channel* · *Keyboard shortcuts* · *Activity* |

## Another device

The app does not push anything to anybody. It can **offer** a folder to friends and groups; they get it when they want to. That is good, and the words say exactly that.

### Send to a device

**Drawn, with honest words.** Behind *Send to a device…* on the create page and in the "…" menu; the arrow leads back to either. The folder changes: the seam turns steep and the pieces move apart. In the tab "Send to a device" below the name.

```text
╭ ←  Project Meridian ╲
│    Send to a device  ╲──────────────╮  ╭───────────────────╮
│                                    ╱  ╱  Goes to            │
│   ▣   Installed                   ╱  ╱ ▌▭ Robin             │
│       V1.4.1                     ╱  ╱  ▌  Online, has V1.4.0│
│                                 ╱  ╱     ▭ Sam              │
│                                ╱  ╱        Offline          │
╰───────────────────────────────╯  ╰   ▭ With a file          ╯
       Offer V1.4.1 to Robin                          [ Offer to Robin ]
       Robin gets it when it suits. Nothing changes there before that.
```

- **Left piece:** what goes. Label "Installed", the installed version, "This PC", its date. An offer is always the folder as it is now; versions kept here can be got as well. If another version was chosen as New, the left piece says "New" with that version as long as *With a file* is chosen, since only a file can carry exactly that one.
- **Right piece:** "Goes to", then rows, one chosen: friends who are not blocked, then groups, last *With a file*. Tile 52, name in 20 / 28, one muted line, 76 to 116 high (tight 60); more than fit scroll.

| Row | Muted line | At the right |
| --- | --- | --- |
| A friend | "Online", "Online, connection may be slower" or "Offline, last seen December 27, 2026", then ", has V1.4.0" if that device offers exactly one version of this folder | "Directly"; "Can get it already" if the folder is offered to them; "Has it already" if they offer the installed version |
| A group | "Group, 5 members" | "Directly" or "Can get it already" |
| *With a file* | "For anyone else. You pass it on yourself." | – |

- **Chosen: a friend or group.** Foot: "Offer V1.4.1 to Robin", "Robin gets it when it suits. Nothing changes there before that.", main button *Offer to Robin*, and a quiet *What is shared…*. If the friend is offline the line is "Robin gets it when both PCs are online." and *Create a file instead* stands beside the main button.
- **Chosen: with a file.** Foot: "A file for them", the line button "For V1.4.0, saved in D:\Patches ⌄", main button *Create file*. It makes the patch from Old to New on the same page, sewn like any other, with the pieces apart. "For …" matters: the file only works on that version. Its menu has the versions here and *A version file from them…*. A friend whose version is known and measured here brings it along.
- **What has to be asked first** comes in a dialog, once: files that look private (*Review files*), and *Let them download from this PC*, "Uploading uses your connection while UDM is open." If the version has no name yet, the field for it is there too. If nothing is open, the button offers at once.

**After *Offer*:**

| Moment | What is known | Seam | Foot |
| --- | --- | --- | --- |
| Getting ready | the share job, with progress in reading | waiting | "Getting V1.4.1 ready", the amount, *Cancel* |
| Offered | the friend has access | apart, at rest | "Offered to Robin", "Robin gets it when it suits. Keep UDM open until then.", *Stop offering*, **Done** |
| Robin fetches | an upload of this folder with its bytes and the number of devices | waiting, in `accent` | "Sending to 1 device", "640 MB so far" |
| It ends or breaks off | only that nothing is asked for any more | apart, at rest | as "Offered" |
| Robin goes offline | presence | apart, at rest | the line becomes "Robin is offline. It works when both PCs are online." |
| Robin's PC offers that version itself | that build has Robin among those who offer it | done, in `calm`, pieces apart | "Robin has V1.4.1" |

**There is no waiting for a yes and no "declined".** Nobody is asked, so nobody can say no; whoever does not want it does nothing. Therefore the page never says "Waiting for Robin", "Accepted", "Declined", "Sent" or a percentage. *Stop offering* asks "Stop offering Project Meridian to Robin?" and says "What they already have stays with them."

**Sharing is off** (the default): the right piece has two rows. *Friends*, "Sharing is off, so nothing reaches another device.", at the right the button *Turn on sharing*; and *With a file*, which is chosen. **On, but no friends:** the first row is *Invite a friend…*. A new friend appears by itself.

### What the other person sees

Nothing pops up over their work and nothing asks for an answer.

- **They have the folder** (the same one, or linked with it): on Home its row gets *Get V1.4.1*, on the folder page the right piece "Available". If they follow the sender and want to be told, also a toast: "Alex shared V1.4.1 of Project Meridian" *Open*.
- **They do not have it:** a dot on *Friends* and a row under *Offered to you*. *Get it…* opens "Get Project Meridian": which version if there are several; where it goes: the folder that looks like the same thing ("Only a suggestion"), another one they already have, or a new, empty one; then *Compare and continue*, which leads to the folder page and the decision.
- **They follow with "install automatically":** it is installed by itself if nothing has to be decided, otherwise it waits like any other offer.
- **The sender is offline or closes UDM meanwhile:** the download fails with the engine's words, on the folder page with *Try again*. "Your files were not changed." Before it is started, the right piece says "Not available. Alex has it but is offline."

### Without a connection

- **They need an update from me:** *With a file*. If I do not know what they have, they save a version file (their folder, "…", *Save a version file…*), send it to me, and I choose it as Old or drop it on UDM.
- **They get my patch file:** a double click opens *Apply a patch* on their PC.

## Dialogs

Over a scrim, one at a time, never stacked. 460 wide for questions, 560 for forms and lists, `pad` inside, title 22 / 30, text muted 8 below. The buttons are at the right: the way out first, the main one last, at least 104 wide. A dialog that only shows something has ✕ in its title row and no buttons. The body scrolls, title and buttons stay. `Escape` and a click on the scrim close it; not the click if something typed or a running job would be lost with it. That click presses nothing below.

The focus starts in the first field, otherwise on the main button, and on the way out if the main button destroys something. If the main button is off, the reason stands left of the buttons. Failures stand above the buttons.

| Dialog | Question and content |
| --- | --- |
| **Add a folder** | drop place, *Choose folder*, *Choose a file*, *Games found on this PC*; then the path with ✕, *Name*, a problem or "This is already in your library." with *Open it*. *Add* closes it: the row on Home shows the first reading; *Stop adding* is ✕ there and forgets the folder |
| **The decision** | see [above](#the-decision) |
| **Update interrupted** | see [above](#an-interrupted-update) |
| **Options for this patch** | *Speed or size*, *Name*, *Notes* |
| **What is shared** | *Version name*, *Release date* ("Unknown"; a guess is offered beside it, *Use this date*), private files, consent, *Already offered to …*; *Details*: number, channel, notes, *This version follows V1.4.0* with the warning, how many files and what is left out, how access ends. Main button *Offer* |
| **Add an add-on** | which folder, if not known; *Choose folder* or *Other ways* (a modified copy, what changed in this folder, an add-on file); then the files by kind with ticks and search, private-looking ones unticked, *Name*, *Add add-on*; then which profile gets it: "It is not switched on yet." |
| **New, rename, duplicate a profile** | *Name*, and for a new one the add-ons that fit |
| **Edit version** | *Name*, *Version number*, *Release date*, *Notes*; "Which release date is right?" with who says so; *Details*: where each value comes from |
| **Newer or older** | *Compared with*, then "V1.4.2 is": *Newer, Older, An alternative, On a separate line, Not known*. A contradiction is explained and not saved |
| **Get a shared folder** | see [What the other person sees](#what-the-other-person-sees); *Details*: *Tell me when Alex shares a new version* |
| **Invite someone** | a friend or into a group, what they may do; then the text with *Copy invitation*, "Treat it like a password", when it expires; if sharing is off, *Turn on sharing* |
| **Accept invitation** | *Paste*, who invites to what and which role, until when it is valid; "Accepting turns sharing on"; then waiting for the other PC with *Stop waiting*; "You and Sam are now friends." |
| **Group**, **New group** | members with role and presence, *Invite someone…*, *Leave group…*, remove, change role, make owner, each with its question in the same dialog |
| **Free up space** | "You cannot go back to these afterwards:" and the versions by folder; what is left over from downloads; a warning if the wanted version is among them; *Free up 4.6 GB*, never by `Enter` |
| **Keyboard shortcuts** | the list; no buttons |
| **Confirmations** | a question as title, what will be gone and what stays as text, the verb as button. In `danger` if something is lost |

Confirmed are: removing a folder from the library, removing a kept version, keeping fewer versions, keeping changes as a version, deleting an add-on or a profile, blocking or removing a friend, ending an offer, installing automatically, everything about members and owners of a group, closing while work runs.

The waiting in *Accept invitation* is the only place where UDM truly waits for another person's PC.

## Start and end

- **Starting:** the window appears with title bar and the faint logo. Nothing for 200 ms, then empty rows.
- **It could not start:** in the middle a whole folder without a tab, at most 560 wide: "UDM could not start", what happened, "Your folders are not affected.", *Try again* as main button, *Save details…*, *Details*. If the data belongs to another UDM that is open: "UDM is already running" with what to do. *Settings* and all else are not there.
- **After an update of the app** a toast: "UDM was updated to version 1.4" or "Version 1.4 of UDM did not start, so the previous version is back."
- **The tray.** Closing the window keeps UDM running in the tray unless *Quit UDM* is chosen; minimising goes there only if chosen. The first time, a notification of Windows says "UDM is still running" and "It is in the tray, beside the clock. You can change this in Settings, General."; a click on it opens those settings. While Windows shows no notifications, as during a full-screen game, it is kept for the next time. The icon is the logo on its dark tile. A click opens the window as it was left. Its menu is Windows' own: *Open UDM*, a quiet line for work that runs ("Updating Project Meridian, 43 %", also the tooltip), *Settings*, *Quit UDM*. Work, watching folders and sharing go on; nothing is drawn. A second start and a file opened from outside bring the window up, on a screen that is there. Without a tray closing quits, and the setting says why; if the taskbar goes and does not come back, the window comes up by itself. With sample data the icon is called "UDM, sample data".
- **Quitting while work would be lost** brings the window up and asks "Quit while UDM is working?" with one sentence for each of the first three tasks ("The patch for Project Meridian is not saved.", "The update of Skyline Racers stops. The folder is put back as it was, or you are asked to finish it next time."), "2 more stop as well.", *Cancel* and *Quit UDM* in `danger`. Going to the tray never asks. Work that loses nothing (reading, comparing, sending to others) is not mentioned. Afterwards, if it takes more than 300 ms, the window dims: "Closing. Tasks are being stopped safely…", and the icon says "Quitting. Tasks are being stopped safely.". When Windows shuts down UDM stops its tasks by itself and asks Windows to wait. Windows waits only for a window that can be seen; from the tray there are about five seconds, and what is not at a safe point by then is put back or finished at the next start. A downloaded update of the app is installed when UDM quits, and it comes back in the tray if that is where it was. As closing does not quit, *About & updates* has *Quit and install* for it.
- **Drafts are not asked about:** two versions chosen on a page are quickly chosen again.

## Words

Folder, version, patch, version file, add-on, profile, friend, group. *Create patch*, *Apply patch*, *Get V1.4.2*, *Go back*, *Update*, *Switch*, *Restore*, *Check files*, *Free up space*, *Offer*.

| Say | Not |
| --- | --- |
| Old, New (a patch); Installed, Available, Before (a folder) | From, To, source, target, base |
| Stays on this PC, in D:\Patches | local, output folder |
| Offer to Robin; Robin can get it | send, push, share with, accept, deliver |
| Version file | file list, manifest, version information |
| Kept on this PC | recorded, archived, retained |
| Not available; Robin has it but is offline | missing blocks, no peers |

Never: manifest, hash, chunk, delta, build id, peer, sync, retention, payload. The heading *Send to a device…* stays, since that is what people look for; the page behind it says *offer*.

Sentence case. No exclamation marks, no full stop after labels and headlines. Buttons are verbs; "…" follows when a question or a choice comes first. Between a value and its place stands a comma, not a dot or a dash: "1.9 GB from Robin", "1.2 of 1.9 GB". Sizes and dates come from `udm_api::format`, `VersionLabel` and `DateLabel`. "Newer" and "older" only when `Relationship` says so. A date that is not a release date, or only an estimate, says so.

**Sentences that are only sometimes true** are written from the facts, never from habit: "V1.4.1 stays on this PC" only if it is kept (by default UDM keeps only the installed one); "On this PC" only if all of it is here; "from Robin" only if Robin offers it now.

## Keyboard and accessibility

| Key | Does |
| --- | --- |
| `Ctrl+N` | Create a patch |
| `Ctrl+O` | Apply a patch |
| `Ctrl+D` | Add a folder |
| `Ctrl+F` | Home, search |
| `Ctrl+Tab`, `Ctrl+Shift+Tab` | the next, the previous folder, in the order of the list in the tab |
| `Ctrl+W` | Home |
| `Alt+Left`, back button of the mouse | Back |
| `Ctrl+J` | Activity |
| `Ctrl+,` | Settings, and closes them |
| `F1` | Keyboard shortcuts |
| Arrows, `Home`, `End`, `Page` keys | through lists, menus and segments |
| `Enter` | opens a row or menu; outside a control, the main button of the foot or dialog |
| `Space` | the same as a click |
| `Alt+Up`, `Alt+Down` | moves an add-on |
| `Escape` | closes the menu, then the dialog, then the toast, then the details; then goes back |

- **`Escape` never cancels work.** Neither does `Enter` start something that can lose files.
- Everything is reachable with `Tab` in visual order: arrow, name, commands, old piece, new piece, list, foot. A list is one stop. What appears under the pointer also appears with the focus.
- The focus is a ring of 2 in `fg`, outside a control, inside a row, and along the outline of a piece. After a button that had it is gone, the focus goes to the next thing to do, never nowhere.
- Pieces are buttons with full names: "Old: V1.4.0, this PC, released October 14, 2026". The seam is a progress indicator with the name of the work and its value; its step is announced, the percentage is not. Tiles, the chain and the faint logo are decoration.
- Text has 4.5:1 in both themes with every accent, controls and their states 3:1. Nothing is told by colour or by the seam alone: the words beside it say the same.
- Nothing smaller than 28 × 28 to click; rows and pieces are large on purpose.

## What cannot be promised

Where a drawing shows more than the engine can do, this is what the app says instead. When the engine learns it, the line can go.

| Drawn | True today | So the app |
| --- | --- | --- |
| "1.4 GB instead of 48 GB" before the patch is made | the size is known only afterwards | says it afterwards |
| *Send to Robin*, "Waiting for Robin", "Sending, 67%", "Sent" | access can be given and taken; an upload shows bytes and the number of devices, without names, total or outcome, and leaves no trace | offers, and says what it sees |
| Sending exactly the chosen version | an offer covers the folder: the installed version, and the kept ones that are complete | says "Installed", and has *With a file* for the rest |
| "1.4 GB, directly" for a device | what they would download is not known here | says "Directly" |
| "Has V1.4.0" for every device | known only for devices that offer the folder back | says it only then |
| "Update that folder right away" | there is no single step; a patch is made, then applied | offers *Apply it there…* afterwards |
| "Changes since V1.4.0" with a size for each file | only counts and names, for a change that is about to be made | leaves it out |
| A list of patches to choose from | patch files are not remembered | opens a file |
| "V1.4.1 stays on this PC" | only if it is kept | says it only then |

The accent and *Patches are saved in* need a place in the settings.

## Where everything went

Every function of the app before this design, and its place now. Nothing is left out on purpose except what the last table says.

| Before | Now |
| --- | --- |
| Home: cards *Create a patch*, *Apply a patch*, *Add a folder* | Home header and lower edge; as large rows when there are no folders |
| Folder list, search, order, placeholders, error | Home |
| Notice about an interrupted update | the folder's row, first in the list |
| Tabs, `+` and its chevron | pages, the arrow, the folder list in the tab, Home, the shortcuts |
| *People* button with a dot, side panel | *Friends* on Home's lower edge with a dot, Friends page |
| Top part of People about the open folder | send page: who can get it; *Who can get this…* |
| *Turn on sharing* | Settings, send page, Friends page |
| Status bar: running work | the seams; Home's lower edge; Activity |
| Status bar: last result, confirmations such as "Renamed" | the page itself where one sees it, otherwise a toast |
| Status bar: gear | Home's lower edge, "…" menu, `Ctrl+,` |
| Activity side panel | Activity page |
| Toasts for failures and new offers | toasts |
| "Sample data" | title bar |
| New patch: two sides, drop places, *Choose folder*, *Choose version*, search | create page: the pieces and their menus |
| Swap button | in the menus of the pieces |
| *Save to … Change* | the line button in the foot |
| Options: speed or size, name, notes | *Options…* |
| Progress, result, *Show in Explorer*, *New patch* | the same page: seam, foot. A new one starts after *Done* |
| Apply a patch: patch, folder, *Your folders*, signature, caution | apply page |
| Folder header: rename, open, summary | tab, "…" menu, the pieces |
| *Create patch*, *Share* | tab row; *Send to a device…* in the "…" menu and on the create page |
| Check files, keep as a new version, export version information, keep previous versions, free up space, remove from library | "…" menu; *Export version information* is now *Save a version file* |
| Notices of a folder (seven kinds) | the pieces, by the table on the folder page |
| Versions list: value, one action, disputed dates, twins of one day, separate ways | the folder and *Other versions* |
| Details of a version, *Advanced*, *Always keep on this PC*, settling a disagreement | details below the row or the folder |
| Add-ons, profiles, order, fit, *Apply changes…* | Add-ons |
| Files: count, left out, suggestions, details | Files |
| Preview dialog | the decision, only when there is something to decide or to lose |
| Progress dialog with pause, cancel, amount, speed, time left | folder page, create and apply page; speed in Activity |
| Recovery dialog | folder page; the dialog from Home and Activity |
| Settings dialog, five sections | the same popup in the new look, the same rows. *What to keep* and the switch for sharing are in General |
| All other dialogs | the same dialogs in the new look |
| Share dialog | *What is shared…* on the send page; with whom is chosen on the page |
| Drop hint, second start, "is waiting. Open it now?" | the same |
| Start-up failure, "already running", saving details, closing question, closing cover, news after an update | [Start and end](#start-and-end) |
| Shortcuts | the same keys. `Ctrl+Tab` goes through folders and `Ctrl+W` goes Home |

Gone or different, on purpose:

| Before | Why |
| --- | --- |
| Several pages open side by side as tabs | one page at a time; each folder still keeps its own half-filled patch |
| Restoring the open tabs at the next start | the app opens with Home; the last opened folder is first there |
| Ticking two versions in the list for a patch, and its bar | *Create patch* on a row fills one side with it and the other with the installed version; any other pair is one more choice on the create page |
| A dialog before every update | an update that loses nothing starts at once |

## Before calling a screen done

- Put its picture beside this document and, where it was drawn, beside the drawing: outline, slope, stitches, tones, distances. Similar is not enough.
- Watch it work: several pictures while a job runs. The thread moves with the real amount; paused, cancelled, failed and finished look as described.
- Leave the page in the middle, look at Home and the folder, come back.
- Dark and light; Graphite and one colour; 1120 × 740, 760 × 560 and 1920 × 1080; text size *Larger*; Reduce motion; keyboard only.
- Long names and paths, an unknown version, a disputed date, a hundred versions, no friends, sharing off.
- Count: filled buttons, boxes, sentences. Remove one of each and look again.
- Read every word aloud. Is it true in this very state? Delete what nobody would miss.
- Go through [Where everything went](#where-everything-went) for the part that was rebuilt.
