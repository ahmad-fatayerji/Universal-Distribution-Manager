# Design system

Source of truth for every screen of UDM. It describes the look its owner picked on 28 December 2026 out of many drawings. Whoever builds a screen needs nothing else.

Parts marked **Drawn** were picked as drawings: build them exactly. Everything else continues the same language and was decided here.

Contents: [What the app is](#what-the-app-is) · [Rules against clutter](#the-rules-against-clutter) · [Tokens](#tokens) · [Room](#room) · [The folder and its seam](#the-folder-and-its-seam) · [Pieces](#pieces) · [Motion](#motion) · [Moving around](#moving-around) · [Screens](#screens) · [Friends](#friends) · [Dialogs](#dialogs) · [Start and end](#start-and-end) · [Words](#words) · [Keyboard and accessibility](#keyboard-and-accessibility) · [What cannot be promised](#what-cannot-be-promised) · [Where everything went](#where-everything-went) · [Before calling a screen done](#before-calling-a-screen-done)

## What the app is

A quiet Windows tool for people with big folders. In this order of importance:

1. **Make a patch** from two versions on this PC.
2. **Apply a patch** to a folder.
3. **Keep versions** of a folder and go back at any time.
4. **Add-ons** on top of a folder.
5. Exchange versions with friends. Useful, optional, and out of the way until someone asks for it.

Everything from 1 to 4 works alone and offline. The word "friend" is met in two places then: *Offer to a friend…* in the menu of a folder, and below *Paste invitation*.

**One picture carries the whole app:** a folder made of two pieces, the old version and the new one, held together by a seam with four heavy stitches. It is the logo, the folder page, the patch page and the progress. While UDM works, a thread runs up the seam and closes one stitch after another. That is the signature of the app, and the owner likes nothing better in it. Do not weaken it with a second progress bar beside it, and never let it run without real work behind it.

Four rules follow from the picture:

- **Old first, new second, everywhere.** The piece with the tab (upper left, or left) is the old or installed version, the other piece the new one. The same order holds in sentences ("V1.4.0 to V1.4.1"), menus and dialogs. The new one has the full tone, the old one the quieter tone.
- **Pieces that touch are both on this PC. A gap between them means another PC.** What comes from somebody stands right, as the new version. Whom I give to stands left, where the old version is, and mine stands right.
- **On this PC it is one click.** A friend shows up only at the version that comes from them, in one line beside *Offer…*, on the offer page and in Settings, and only while sharing is on and there is somebody.
- **Which version is older comes from evidence only.** If the order of two versions is not known, the installed one takes the first piece, and a sentence says that the order is not known.

## The rules against clutter

Checked in review. A screen that breaks one is not done.

1. **One question per screen.** If it cannot be named in five words, split the screen.
2. **At most one filled accent button** in view. Everything else is a neutral button, a quiet button or a menu entry.
3. **No box inside a box.** A surface holds text and rows, separated by space or a 1 px line, never by more borders.
4. **No badges or pills.** State is a word in muted text, with a 7 px dot in front of it only when it needs attention. A disc with a letter names a person; it never counts anything.
5. **Say only what is not normal.** No "Ready", "Up to date", "None", "0 files". No empty sections.
6. **A row has two texts:** a name, and one muted line or one muted value. The rest is one click away.
7. **Helper text only where someone could lose something** or cannot guess the consequence. One sentence. Never explain a label by repeating it.
8. **At most one notice per screen**, the most urgent one, and it speaks in the place it is about: in the piece of the folder, in the row, in the foot. There are no notice boxes above the content.
9. Details (space needed, lists of files, ids) live behind **Details**, closed by default.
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
| `face` | 19% `fg` in `surface` | `#4b4b4b` | `#d3d3d3` | The disc of a person |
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

`accent_hover` is the accent with 8% of `bg` in it, which is visible for every accent. Where that would leave less than 4.5:1 for `on_accent`, it moves by 8% the other way, away from the colour of the words. `accent_text` is for text in the accent colour and has 4.5:1 on `bg`, `surface` and `surface_raised`. With Graphite a link looks like text, so links are underlined under the pointer and always underlined inside a sentence. *Like Windows* is the very shade of Windows' own buttons and changes with it at once. The text on it is that of Windows, black in dark and white in light; only where that would not reach 4.5:1 is it the other one, so the shade itself is never moved. As text (`accent_text`) it is moved toward white or black until it has 4.5:1. Without a colour from Windows the entry is not offered.

### Type

`Segoe UI Variable Text`; `Segoe UI Variable Display` where the table says Display; `Cascadia Code` only for ids in *Advanced*. Numbers that change are tabular. **Nothing is smaller than 13.**

| Role | Size / line, weight |
| --- | --- |
| Version name in a piece | 34 / 44, 600 Display. 28 / 36 in a tight window. A long one 26 / 34, tight 22 / 30: more than 18 characters, tight 14, and 12 in the small piece of the offer page |
| Headline of the foot | 26 / 34, 600 Display |
| Name of the page or folder (tab), dialog title | 22 / 30, 600 Display |
| Name of a person on the offer page | 18 / 26, 600 Display |
| Body, buttons, names in rows | 15 / 22; names and section labels 600, buttons 500, the main button 600 |
| Second line of a row, path, date, keys, title bar | 13 / 18 |

The text size setting (Normal 1, Large 1.15, Larger 1.3) multiplies all of it and all lengths; radii and lines stay. Everything is laid out for the window divided by it, so 760 wide is 661 at *Large* and 585 at *Larger*. **Below 760 in that measure** the chain of versions is left out of the rows on Home, and a running seam takes the place of the size; the buttons of a foot have a line of their own under its words; a page that is then higher than the window scrolls as a whole.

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

- **The text line.** On every page names, headings, rows and the foot begin on one vertical line. Tiles, the back arrow and marks stand to the left of it.
- **Margins shrink first.** Then, below 900 wide, the text line moves to 76, tiles are 40, the parts of a folder become a menu (see [Folder page](#folder-page)), and what stands beside a button in a piece goes below it. Text wraps before anything is cut; only names and paths are shortened, in the middle, with the full text in a tooltip.
- **Large windows.** Content is at most 1360 wide and centred. The folder is at most 560 high on the folder page and 640 on the create, offer and apply pages; the foot follows it. Rows are at most 96 high. What is left over stays empty.
- **Very little room** (below 760 design pixels, only reached with larger text): commands beside the tab move into "…" and may stand on its slope, and the chain of versions on Home is left out.
- A page scrolls as a whole only if its fixed parts do not fit. Otherwise only its list scrolls, and the tab, the folder and the foot stay.

## The folder and its seam

**Drawn.** One surface, painted as paths, in the middle of every page except Home.

### Outline

`L`, `R` are the left and right of the content column, `T` the top of the tab, `B` = `T` + tab row, `F` the lower edge. `W` is the width of the tab: its content, at least 270.

```text
(L,T)────────(L+W,T)
│   ←  Name          \            commands stand here, on bg
│      path           \
│                (L+W+tab row, B)───────────(R,B)
│                                               │
(L,F)───────────────────────────────────────(R,F)
```

The commands keep clear of the slope: a long name or path is cut before they stand on it. The slope of the tab is 45°. Every corner is rounded with 21, where two edges are too short for it with less. Coordinates lie on half pixels, so that the outline is one sharp pixel.

**Whole:** the outline filled with `piece`. **Two pieces:** the same outline cut along the seam line; the old piece, with the tab, is filled with `piece_old`, the new one with `piece`. **Hollow:** a left piece that is not there yet has `bg` inside and its outline in `border_strong`; it is filled the moment the folder exists. A whole folder has the faint logo inside when nothing stands there: `ghost_surface`, at most 760 square and never higher than half as much again as the folder, so that its tab stays in view, cut off at the lower right, in the space right of the text.

### The seam line

It runs through the centre of the body (`B` to `F`). `h` is `F` − `B`, `w` is `R` − `L`.

| | Steep | Flat |
| --- | --- | --- |
| Where | folder page, apply, offer | create a patch |
| Angle to the horizontal | 72° | 20°, less if `h` is small: `atan(min(0.364, 0.78 × h / w))`, so that it always ends at the two sides |
| Runs | from the lower left to the upper right | the same |
| Passes through | the middle; on the offer page 60% from the left | the middle |
| Scale `k` | `h / 330`, between 0.62 and 1.3 | `h / 486`, between 0.75 and 1.3 |
| Stitch: thickness, length, distance | 21`k`, 68`k`, 43`k` | 32`k`, 104`k`, 72`k` |
| Corner of a stitch | 0.3 × thickness | 0.22 × thickness |
| Thread | 4 | 6 |

Where two pieces touch, the seam itself is a 1 px line in `border` from edge to edge; the stitches and the thread lie on top of it.

Four stitches lie across the line at a right angle, centred, at −1.5, −0.5, 0.5 and 1.5 distances. Apart, the pieces are 26 from each other, measured across the gap, with corners of 9.

### States of the seam

| State | Pieces | Stitches and thread | Used for |
| --- | --- | --- | --- |
| **Rest** | touching | four in `hole`, no thread | two versions on this PC, nothing decided; work of which it is not known yet how much it is |
| **Sewing** `p` | touching; apart while it goes from one PC to another | thread and stitches in `accent`, up to `p` | get, go back, switch, restore, apply, create; a friend getting something from me |
| **Paused** `p` | as before | as sewing, standing still, at 50% opacity | a paused download |
| **Held** `p` | apart | as paused | some of a group have it and nobody is getting it at the moment |
| **Done** | whole; on the offer page they stay apart | complete, in `calm` | the result, until the page is left |
| **Stopped** | touching | the thread and two stitches in `calm`, two in `hole` | an interrupted update. A drawing, not a measurement |
| **Apart** | 26 apart | four in `hole` across the gap | a version that is not here, whoever has it; an offer that is not made yet, not reached yet, or was answered "not now"; a version file as Old |
| **Waiting** | apart | the four breathe | a person is waited for: offered and not answered, or an invitation that is not used yet |
| **None** | whole | no stitches | only one version, lists |

**Breathing means a person is being waited for. The thread only ever means bytes.** Never the one for the other: while UDM compares or reads and cannot say how much there is to do, the seam rests and the words say what it does.

**Sewing.** `p` is `LiveProgress::overall`, from 0 to 1. The line has the length `len`; the thread reaches from its lower end to `x = len × p`, across the gap as well. A stitch whose centre is at `c` begins when the thread touches it: `e = clamp((x − c + t/2) / (1.7 t), 0, 1)` with the thickness `t`; its length is `0.5 t + (length − 0.5 t) × e`, growing to both sides of the thread. At `p` = 1 the thread reaches the upper end.

**What somebody else gets.** For one person `p` is `done_bytes / total_bytes` as their own PC tells it. It may stand still for a minute; the thread then stands still too and is not hidden. For a group `p` is the average over its members without oneself: having it counts 1, getting it counts its part, everything else 0. It is *Sewing* while at least one is getting it, and *Held* in between. When the group grows it may become less; nothing else goes back.

**Real, and smooth.** The value drawn follows the reported one within about 300 ms, never runs ahead of it and never goes back. Nothing is repainted while the end of the thread moves less than half a pixel: a job of three hours costs next to nothing.

**When a version has arrived** from another PC the two pieces close up and become whole: now it is on this PC.

**A failed or cancelled job** goes back to *Rest*, or *Apart*, in 320 ms; the foot or the piece says what happened. The thread never turns red.

### The small seam

**Drawn.** For rows, and for work that belongs to another page: 15 stitches of 4 × 14 with corners of 1.5, 7 apart, 158 wide (tight: 4.8 apart, 128 wide), on a 1 px line in `border_strong`. The first `round(15 p)` are in `accent`; each appears by growing from 20% of its height. Without a known amount only the line is there, and the words beside it say the step. It breathes in one place only, while *Accept* waits for the other person's PC. For a member of a group it has nine stitches and is 92 wide (tight: 4.5 apart, 72 wide). Beside it at the right: the amount or step in 13 muted, then a quiet ✕ *Cancel* if it can be cancelled.

### The chain of versions

**Drawn.** On Home, a piece of 12 × 12 with corners of 3.5 for each version, oldest at the left, joined by two small stitches (a line of 20 × 2 and two bars of 2.5 × 10). Kept versions are in `thread`, the installed one in `fg`, one that is not here is a hollow piece with 1.5 px in `fg_faint` after a plain 1 px line. At most five pieces: the last older kept ones, the installed one, the one on offer. Versions whose order is not known are not in it. **One version alone is no chain** and nothing is drawn: the owner asked what the single square was. Its column stays, so the rows line up. It says nothing that the page does not say, so it has the row's name for screen readers and no tooltip of its own.

## Pieces

One of each in `ui/`. A screen does not draw its own.

| Piece | Measures |
| --- | --- |
| **Tile** | 44 square, radius 10, `tile` with a 1 px `border`, glyph 18 in `fg`; muted in quiet rows. 48 with a glyph of 20 on the create page (40 below 900 wide). For a folder that is not here: no fill, a dashed outline of 1.5 in `fg_faint` and an arrow down in `fg_muted`. Glyphs come from the app's own icon set, never emoji |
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
| **Disc** | a person or a group: round, `face`, the letter in `fg`, 600. 26 with a letter of 13 in lines and at buttons, 32 with 13 in dialogs and for members, 44 with 17 on the offer page. Always neutral: no colours, no pictures, no numbers. The letter is the first of the name; two letters as soon as another person one knows has the same first one ("Ro", "Ri"). A group has the glyph for people. **Not reachable:** no fill, an outline of 1.5 in `fg_faint`, the letter in `fg_muted`, and the word "Offline" or "is offline" near it. A disc never stands without a name or a sentence beside it; its tooltip has the name, and when they were last seen if they are offline |
| **Several discs** | overlap by 6, with 2 of the ground around each; at most three, then "+2" in the same size on `tile` |
| **Line with a disc** | a button in `fg_muted`, 36 high, 10 at the sides, moved 8 to the left so that the disc stands where a text would; `hover` and `fg` under the pointer |
| **Name that can be changed** | the name of a version or a path (26 / 34) with a chevron of 14 beside it, one button with `hover` and radius 10, moved 10 to the left |
| **Person row** | `row` high, radius 14, 16 at the sides; disc 44, 20, then the name and one muted line of 13; at the right a muted word and a quiet "…", which is there under the pointer, with the focus, or when chosen. Chosen like any row. Somebody who cannot be chosen has the name in `fg_muted`, 500 |
| **Member row** | 46 high (tight 40), not a button: disc 32, centred below the disc of the group, the name in 600; at the right the small seam while it runs, and one word or amount |
| **Menu** | `surface_raised`, radius 14, padding 8, 250 to 460 wide, 6 from what opened it, always 12 inside the window. Rows 52 high, 56 with a second line, 14 at the sides, radius 10; glyph, name, at the right a muted word or the key. Lines with 8 around them. More than eight choices: a search field on top, and it scrolls at 320 |
| **Dialog** | see [Dialogs](#dialogs) |
| **Toast** | centred at the lower `edge`, or below the title bar while a dialog is open, so that it never lies on the buttons of a high one; at least 56 high, one at a time: a sentence, a muted second one, at most one quiet button, ✕. Gone after 7 s, not while the pointer or the focus is on it |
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
| Menu | fades in where it stands, 120 ms |
| Dialog, Settings | it and the dimmed page behind it fade in together where it stands, 180 ms, and out the same way. It does not slide, and nothing inside it moves on its own: the owner called the old way, where the box came down while its content went up, ugly |
| Toast | fades and rises 8 px from the lower edge, 180 ms. Nothing else comes from an edge |
| Section of Settings | the bar glides, the new content fades in where it stands, 180 ms |
| Page | its content fades in, 260 ms; the frame does not move |
| **Row of Home to folder page** | the row grows into the folder, and its name moves into the tab: 320 ms, `1 − (1 − t)^3.4`. Back the same way |
| Seam and pieces between two pages or states | position, angle and gap glide, 380 ms, `1 − (1 − t)^4` |
| Folder page to offer page | with them the version's name glides from the left piece to the right one, where it is the new one |
| Done | the seam goes from `accent` to `calm` in 900 ms after 150 ms, and the pieces become one in 300 ms |
| Waiting for a person | each stitch 1 → 0.35 → 1 in 2.4 s, one 0.2 s after the other |

One calm movement at a time, never two against each other. Only entering is animated where the toolkit cannot animate leaving. Nothing moves that nobody caused, except the seam at work.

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
- **Pages:** Home; folder (Versions, Add-ons, Files); a folder that is not here; create a patch; offer to a friend; apply a patch; activity. Short decisions, forms and the settings are dialogs.
- **The arrow** in the tab leads back to the page one came from; so do `Alt+Left`, the back button of a mouse, and `Escape` when nothing is open and nothing is being typed. Home has no arrow. The way back is remembered for 32 pages. Coming back restores the scroll position and the focus.
- **The name in the tab** is a button on the folder and create pages. It opens the folders, last opened first, each with its installed version, then *Add a folder…*. Choosing one shows the same kind of page for that folder and does not lengthen the way back. On other pages the tab only names the page.
- **Leaving never cancels.** No page asks "are you sure" and no job stops because one looks elsewhere.

**Work goes on** when its page is left:

| Work | On its page | On the folder page | On Home |
| --- | --- | --- | --- |
| Get, go back, switch, restore, apply | the large seam | the large seam | the row: small seam, amount, ✕ |
| Creating a patch | the large seam | a line below the folder: "Creating the patch", small seam, amount, ✕; a click opens the page | the row, as above; a click on the seam opens the page |
| Reading, checking, saving a version file | – | that line below the folder | the row |
| A friend gets something from me | the large seam on the offer page | the line "Robin is getting it" beside *Offer…* | the row: small seam, disc, amount. No ✕: stopping it is a decision about somebody else and belongs to the offer page |
| Work without a folder: freeing up space, moving kept versions, updating the app | where it was started | – | a word at the lower edge, see [Home](#home) |

When work ends and its page is in view, the page says so. Otherwise a toast does, with one way on: "Patch created, 1.4 GB" *Show in folder*; "Project Meridian is now V1.4.2" *Open*. A failure elsewhere: its title and *Look*, which opens the page or Activity. A toast never offers to do something that cannot be undone. **What a friend does is not a toast**; it stands where it belongs and waits there. The exceptions: somebody offers something while *Tell me about new versions* is on, and somebody has become a friend.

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
4 on this PC, 193 GB

▭ Project Meridian     ▪▪▪▪▪▪▪───────              0.9 of 1.9 GB  ✕    48 GB
  Getting V1.4.2 from Robin
▭ Orbital Sandbox      ▪┼┼■──□         (R) Robin  [Update]           12 GB
  Milestone 11
┆↓┆ Skyline Racers     □                  (A) Alex  [Get it…]          31 GB
  Season 3, not on this PC yet
▭ Field Recordings     ┃┃┃┃┃──────         (K) 0.6 of 1.4 GB           86 GB
  Autumn delivery, Kim is getting it
▭ Winter Archive       ▪┼┼■                                            47 GB
  V2.0, 3 of 5 have it

+ Add folder                                                   ⚙ Settings
```

- **Header** at `edge`, without a folder shape: the title and one muted line. At the right *Apply a patch* and the main button *Create patch*.
- **A row** is one large button to the folder page: tile, name with the installed version below, chain, at most one button, size at the right. Columns: 44, 1.15 parts, 160, 1 part (at least 260), 64, with gaps of 20 (tight: 44, 1 part, 130, 246, 56, with gaps of 16). The header counts only folders on this PC. Rows are 12 apart (tight 10). They share the height that is there, between `row` and 96.
- **The button** is the obvious next step and only there if there is one. A friend whose version it gets is named directly left of it: disc of 26, 8, the name, 16. If that does not fit the name goes first, then the button says *Update* or *Get it*.
- ***Update to V1.4.2*** is only said of a version that is known to be newer, on Home as in the folder and in the list. One whose order nobody has told is *Get V1.4.2*, or *Switch to V1.4.2* if all of it is here.

| Folder | Second line | At the right |
| --- | --- | --- |
| A version of it on offer that is not older | "V1.4.1" | disc, name, *Update to V1.4.2*, or *Get V1.4.2* while the order is not known. More than 14 characters: *Update* or *Get it*, with the full name for screen readers and as tooltip |
| The same, but the folder only **looks like** the offered one | "V1.4.1" | disc, name, *Get V1.4.2…*, which opens [the page](#a-folder-that-is-not-here) that says where it goes |
| Offered, and not on this PC | "Season 3, not on this PC yet", dashed tile, no chain | disc, name, *Get it…* |
| Whoever has it is offline | unchanged | hollow disc and "Robin is offline", no button |
| Files changed | "V1.4.1, files changed"; "V1.4.1, updated by Steam" where the launcher itself says so; only "V1.4.1" where a program has [saved its own files](#a-programs-own-files), and while it is not known yet what has changed | – |
| Interrupted | dot, "Update interrupted" | *Resume or restore…* |
| Not found | dot, "Not found" | *Find folder…* |
| First reading | "Reading files" | small seam |
| Working | what it is doing: "Getting V1.4.2 from Robin" | small seam, amount, ✕ |
| A friend is getting mine | "V1.4.1, Robin is getting it" | small seam; disc and "0.6 of 1.4 GB", no ✕ |
| I offered it to somebody | "V1.4.1, offered to Robin", or "V1.4.1, waits for Sam" while Sam was not reached | – |
| It waits for an invitation | "V1.4.1, invitation not used yet" | – |
| I offered it to a group | "V1.4.1, 3 of 5 have it", "nobody has it yet", "all 5 have it" | the small seam while somebody gets it |
| That offer has ended | "V1.4.1, Robin has it too" or "V1.4.1, Robin said not now" | – |
| Unknown | "Unknown version" | – |
| In the library, but without files yet | "Nothing downloaded yet" | *Get …* |

- **How an offer ended** stays there until the folder was opened once, then the line is the version again. This is the only news about it: no toast, no dot, no count.
- *Not now* is not on Home, as the row has one button. A folder that is not here and was answered "not now" loses its row.
- An offer that is older than what is installed is not announced here; it is one of the versions on the folder page.
- **Order:** what waits for a decision first, then last opened first. After the first three of the own folders come those that are offered and not here, so that an offer is in view and the own folders stay first. An interrupted update of a folder that is not in UDM has a row too. Of folders that are not here at most three have a row, the newest offers; the others are in *Add a folder*. A friend who offers a hundred folders must not fill the page.
- **Lower edge:** *Add folder* at the left and *Settings* at the right, quiet. Left of *Settings* one quiet line about work without a folder and about what failed: "Freeing up space, 38%", "1 task failed" with a dot, or for a minute "Freed 4.6 GB"; it opens Activity. Nothing to say, nothing there.
- **Many folders:** only the visible rows are drawn, the lower edge stays, the edge of the list fades where there is more. From nine folders on a magnifier stands left of *Apply a patch*; `Ctrl+F` works always. The field is 280 wide and takes its place; it looks at names and paths. Nothing found: "No folder is called “xyz”." `Escape` empties and closes it.
- **No folders:** "What do you want to do?" and three rows in the same shape, 96 high: *Add a folder*, "Keep its versions and go back to them"; *Apply a patch*, "Update a folder with a file"; *Create a patch*, "From two folders on this PC"; their keys at the right. Below them, muted: "Or drop a folder or a patch anywhere." Nothing in the header. Is a folder offered meanwhile, its row stands above the three.
- **Loading:** nothing for 200 ms, then three empty rows. **Error:** the error in place of the rows; the header and *Settings* stay.

*Get* on Home does what it does on the folder page and stays on Home. `Ctrl+V` there, outside a field, is *Paste invitation* (see [Invitations](#invitations)).

### Folder page

**Drawn.** "What is in it, and what is next?" The tab has the name with a chevron and the path below. At the right the segmented control Versions, Add-ons, Files; 24 further *Create patch*, neutral, since the main button is in the folder; and "…". Below 900 wide the segmented control is one button with the name of the part and a chevron.

#### Versions

The folder with the steep seam: at the left the installed version, at the right the one that could come next. The pieces stand apart if that one has to come from another PC, and touch if all of it is here.

```text
╭ ←  Project Meridian ⌄ ╲
│    D:\Games\Project…   ╲──────────────────────────────────╮
│                                ╱  ╱                        │
│      Installed                ▰▰▰▰     (R) Robin offers     │
│      V1.4.1                  ▰▰▰▰      V1.4.2               │
│      Released November 30   ▰▰▰▰       Released December 28 │
│                            ▰▰▰▰        “The new harbour …”  │
│      [Offer…] (K) Kim has V1.4.0       [Update to V1.4.2] Not now  1.9 GB
╰───────────────────────────╯  ╰─────────────────────────────╯
       Other versions
  ▣    V1.4.0          Released October 14, 2026          On this PC
  ▣    V1.3.9        • Release date disputed              On this PC
  ?    Unknown version Shared December 28, 2026    5.0 GB from Alex
```

- **A piece** has a label (15 muted), the version's name, a date with its word (15 muted), and 28 below (tight 20) an action line of at least 44. The left text begins at the text line; the right one 112 from the seam (tight 92). **The two pieces share their lines:** label beside label, name beside name, date beside date, button beside button; what only one of them has leaves an empty space in the other. Together they are centred in height.
- **Which version stands at the right:** the newest one that somebody offers me and that is not older; else another one that can be got and is not older; else the newest one that is known to be newer and complete on this PC (after going back). Otherwise the folder is whole, with the installed version alone and the faint logo.
- **Height:** the folder takes what the list leaves, between 260 (tight 216) and 560. If the space below the tab row cannot hold 260, the label and two rows, the list folds into one row: "Other versions" and, muted, "V1.4.0, V1.3.9 and an unknown one ⌄". Unfolded, the folder takes its least height and the list scrolls.

What the two pieces say. Where the left one is not named it is "Installed", name, date and [its action line](#the-installed-piece); where the seam is "as it was", the pieces stand as before, touching or apart.

| Situation | Left piece | Right piece | Seam |
| --- | --- | --- | --- |
| Somebody offers a version | | disc, "Robin offers", name, date, their line in quotes, **Update to V1.4.2**, quiet *Not now*, "1.9 GB" | apart |
| The same, but the folder only looks like the offered one | | the same with **Get V1.4.2…**, which first shows [where it goes](#a-folder-that-is-not-here) | apart |
| After *Not now* | | disc, "Available from Robin", the same, *Update to V1.4.2* neutral, "1.9 GB" | apart |
| It can be got without an offer | | "Available", name, date, **Update to V1.4.2**, "1.9 GB from Robin" | apart |
| All of it is here already | | as otherwise; the button is **Update to V1.4.2**, beside it "On this PC" | rest |
| Size not known yet | | "At most 48 GB" if the size of the whole version is known, otherwise "Size not known yet" | apart |
| Order not known | | under the date "Which one is newer is not known."; the button is **Get V1.4.2**, or **Switch to V1.4.2** if all of it is here | as otherwise |
| Alternative, or gone separate ways | | "Neither one is newer."; the same buttons | as otherwise |
| Whoever has it is offline | | hollow disc, "Robin offers", name, date, no button; "Robin is offline. You can get it once both PCs have UDM open." | apart |
| Nothing newer, or one version only | | – | none |
| No name known | "Unknown version" in `fg_muted` | | |
| Nothing downloaded yet | "Nothing downloaded yet" | Available, name, date, **Get …** | apart |
| Working out what changes | as before | "Comparing", *Cancel* | as it was |
| Getting it | | disc, "Getting it from Robin", name, date, *Cancel*, *Pause* as a quiet button, "0.6 of 1.9 GB" | sewing, apart |
| Nothing to download | | "Changing to it" | sewing |
| Going back | "Going back", the older version, *Cancel*, step | Installed, the newer version | sewing |
| Restoring | "Restoring", *Cancel*, step | – (one piece, small seam in the action line) | none |
| Paused | as above | "Paused", *Resume*, *Cancel*, amount | paused |
| Cannot be cancelled now | as above | *Cancel* is off; "It cannot be cancelled right now." | sewing |
| **Afterwards**, newer or not known | "Before", the earlier version, *Go back* | Installed, the new version, its action line | done |
| **Afterwards**, gone back | Installed, the older version, its action line | "Before", the newer version, *Update to V1.4.1* | done |
| **Afterwards**, gone back from what a launcher had installed | "Before", "What Steam had installed" unless it has a name, its date, *Switch* | Installed, its action line | done |
| Failed | | the failure's title in place of the label with a `danger` glyph, its advice in place of the date, *Try again*, *Details* | as it was |
| It was being got and is no longer offered | | "V1.4.2 is no longer offered", "Robin took it back or does not have it any more. Your files were not changed." | apart |
| Interrupted | dot, "Updating was interrupted", name, "Nothing is lost." and the two buttons *Put everything back* and **Finish the update**, each only if it is possible | what it was changing to, if known | stopped |
| Files changed | "Installed, files changed", name, "2 files are different and 1 file is missing", *Keep as a new version*, *Restore…* | as otherwise | as otherwise |
| Found damaged by a check | "Some files are different", name, the count, *Restore…* | as otherwise | as otherwise |
| Folder not found | dot, "Folder not found", name, "Was it moved, or is its drive disconnected?", **Find folder…** | – | none |
| First reading | "Reading the files for the first time", small seam, amount, ✕ | – | none |

- **The friend's line** is at most three lines high here and 330 wide; a longer one ends in "…" and is whole in the tooltip. It is plain text: no links, no formatting, no line breaks.
- ***Not now*** asks nothing. The version stays and can still be got. A toast says what happened: "Robin is told: not now", "You can still get it here." It has no *Undo*: getting it is the way back, and the engine has no other.
- **Several offers for one folder:** the newest one that is not older than what is installed stands in the piece, the others are rows of *Other versions*.
- **A folder of a launcher** (`LibraryItem::origin`) whose files have changed was not always updated by it: games save into their folder, too. UDM never guesses that. While the launcher does not say so it is a folder with changed files like any other.
- **Where the launcher says so** (`LocalChanges::updated_by`) the folder is cut: "Before" with the version and *Go back*, beside it "Installed by Steam", "Unknown version", "Not kept as a version yet", **Keep as a new version**, which records in one click. Nothing is recorded by itself, and no size is shown: only the one of the version before is known. *Go back* is there if a copy or the version is kept, and opens the one dialog about it, which is called "Go back to Season 3" although nobody knows which of the two is newer: that it was there before is certain. What is lost there is "What is installed now is not kept", as Steam’s files are not the user’s changes, so it does not ask about each of them either. Without a copy or the version "Before" says "Steam replaced its files. You can’t go back to it." and offers *Create patch*, from the version before to what is in the folder now, recorded or not: the description of the old version is enough. A toast says once for each update "Steam has updated Skyline Racers", with "Season 3 is still on this PC" or with *Keep a copy next time…*. It goes away by itself and with the page; the menu offers the same.
- **No longer offered** is said if the work failed and that offer is not among those that arrived here any more (`incoming_offers`). Whether it was taken back or the version is gone from that PC is not told, so the sentence names both.

"Before" stays until the page is left, also behind the question whether to go back and after its *Cancel*. Apart from a folder that a launcher has updated it is there only if that version was kept: otherwise the folder is whole. Of several situations the most urgent one speaks, in this order: interrupted, not found, first reading, changed, damaged, add-ons switched off by an update ("Better Lighting was switched off by an update", *Review*, in the action line of the left piece), another version on offer.

#### The installed piece

Alone its action line is "48 GB on this PC". While [there is somebody](#who-sees-what) it is *Offer…*, big and neutral, which offers the installed version, and then **one** thing about friends as a *line with a disc*, the first that applies:

1. "Robin is getting it" (no amount: it changes too often for a quiet page)
2. "3 of 5 have it", for a group that has an open offer
3. "Offered to Robin", "Offered to Robin and Kim"
4. "Waits for Sam"
5. "Robin said not now"
6. "Robin has it too", only if `friend_versions` says so of the installed version
7. "Invitation not used yet", with the glyph for a new person in place of a disc
8. "Robin has V1.4.0", only if it is known to be older; people who are online first
9. nobody to name: "48 GB on this PC", plain text

A click on the line opens the offer page at that person or group. In a tight window it goes below the button. While the folder is working both make room for "48 GB on this PC". Where the piece has something of its own to settle (files changed, damaged, interrupted, not found), only those buttons stand there. Versions is the only part with something about friends; Add-ons and Files have nothing.

#### The safety copy

A launcher replaces files without asking. *Keep a copy before Steam updates…* in the menu is the way to be able to go back: off at the start, and only for a folder that a launcher updates, that already has a copy, or whose files another program has changed, where it says "before another program changes it". "On" or "Off" stands at the right of the row.

- Switching on asks with what it needs and what is free; without room the question is about *Free up space…*. While the folder holds changes that are not kept it adds "The copy is made once you keep what is installed now as a version."
- Switching off says "The copy that is here stays until you free up space, but no new one is made." or, where there is none yet, "After the next Steam update you can’t go back."
- While copying, the line below the folder says "Copying Season 3", the small seam, the amount and ✕. Where something is in the way it says "Waiting to copy". Cancelling a first copy switches it off.
- Complete: "64 GB on this PC, and a copy", and a toast says that one can go back.
- Behind: one plain sentence for the reason (changed again, the launcher is updating, a file is open, the drive is not connected, no room, not made, failed). It stands after the size, or as a line of its own where a line about friends stands in the size's place, never both. Only what does not go on by itself has a button: *Copy now* where a copy was cancelled, *Copy again* where it failed.
- Before going back, *Restore* and *Switch* say "Steam may update it again the next time it runs."

#### Amounts and other versions

**The amount** beside *Cancel* is the step in words with what it has done: "0.6 of 1.9 GB" while downloading or packing, "Reading files, 12 of 48 GB" while reading, and only the words in the other steps ("Checking", "Putting files in place"). If the time left is known: "0.6 of 1.9 GB, 4 minutes left". Percentages and speed are in Activity. What cancelling costs is said while it costs something: "Cancelling now puts every file back."

**Other versions** are all that are not in the folder above. Rows as wide as the folder, without a line between them: tile, name (190 wide, 600), date, value at the right.

- **Tile:** a clock for a version that was here before, a cloud with an arrow for one that has to be fetched, a question mark for an unknown one. Muted until the pointer is on the row.
- **Value:** "On this PC", "1.9 GB from Robin", "Size not known yet", "Nothing to download", "Not available". No discs in these rows; who has a version is in its details.
- **Order:** newest first where that is known, as the engine gives it. Versions whose order is not known and those that went separate ways come last, 10 px apart from the rest.
- **Dates** always with their word: "Released", "Shared", "First seen". Disputed: a dot and "Release date disputed". Two versions that would read the same on one day show the time as well.
- Under the pointer or with the focus the value makes room for *Offer…* (quiet, only while there is somebody and if the version is complete here), *Create patch* (quiet; also for a version whose files are gone, as long as its list is here, since the old side of a patch needs no more) and the one action: *Go back* only for versions known to be older, *Update* for those known to be newer, *Get it* if something must be fetched, otherwise *Switch*. *Create patch* opens the create page with this version and the installed one, in the right order.
- The list is drawn only where it is visible: a folder can have hundreds of versions. Its edge fades where there is more, as on Home.
- Failed to load: the error stands in place of the list, and the folder above stays.

**Details of a version** open below its row, in the same rounded shape, one at a time; the row stays marked with the bar. For the two versions in the folder they open directly below it, under the version's name: a click on the text of a piece does that. From top to bottom, only what is known:

1. Notes, at most six lines, then *More*.
2. A disagreement: "People disagree about the release date." *Choose which is right…*
3. Two columns, label muted and 140 wide: Version number; Released, with ", according to Robin" or ", only an estimate"; Shared; Installed; Last scanned; Order; Early version, "Not finished yet", if whoever released it says so; Who has it ("Robin, online; Sam, offline"); Keeping it uses.
4. Buttons: *Edit…*, *Newer or older…*, *Remove from this PC…*
5. **Advanced**, closed: First seen; where name, number and date come from; how the order is known; size in full with the number of files; content fingerprint in `Cascadia Code`; the tick *Always keep on this PC*.

#### The "…" menu of a folder

*Open in Explorer* · *Rename…* (in place: the name in the tab becomes a field with *Save name* and *Cancel*) · line · *Check files* · *Keep as a new version* · *Save a version file…* · line · *Keep a copy before Steam updates…* (only where it can, see [The safety copy](#the-safety-copy)) · line · *Offer to a friend…* · *New versions from Robin* ▸ · *Keep previous versions* ▸ · *Free up space…* · line · *Apply a patch…* `Ctrl+O` · *Settings* `Ctrl+,` · line · *Remove from library…*

Its rows are 40 high, and 36 where the window is too low for all of them, as nobody chooses between them, so there is no search field either. What ▸ leads to takes the place of the menu, with the way back on top; `Left` and `Right` do the same.

*Keep as a new version…* asks first where files are known to have changed. Otherwise it has no "…" and looks: what has changed is kept, and if nothing has, a toast says so: "Nothing has changed in Project Meridian".

Entries that make no sense at the moment (a folder that is missing or busy) are off. *Offer to a friend…* is always in the menu, also for somebody alone: it is the way to the first friend. *New versions from Robin* is there only if somebody else offers versions of this folder; with several of them it is *New versions from friends* ▸, which lists them. For each: *Only show them*, *Tell me*, *Install them automatically…*. A folder follows one person at a time, so *Tell me* for Robin ends it for Alex. The last one is confirmed ("Whatever Robin offers for Project Meridian replaces the files on this PC without asking first. Only choose this for someone you trust completely."). *Keep previous versions* shows the seven choices, each with its meaning as second line and the chosen one marked. Fewer than before is confirmed, since versions can be lost with it.

#### A program's own files

Where files differ from the installed version and no launcher updated the program, one quiet line stands below the folder, before the other versions.

- **UDM can tell which they are:** "Skyline Racers saved its own files here while you played" (for what is no game: "… saves its own files in this folder"; where the window is below 760 wide for its text size: "It saved its own files here"), *Leave them out* and ✕. The left piece is then as usual, without *Keep as a new version* or *Restore*; *Restore files…* is in "…". ✕ closes the line until something else differs.
- **Other files differ too:** the left piece says "Installed, files changed" as below, and the line still offers to leave the program's own files out.
- **Leaving out** makes no new version and touches no file; the version keeps its name, its dates and its place. A toast names what is left out, "Left out from now on", "The folder “saves”. No file was deleted.", with *Undo*, which brings back exactly what was there, also from another page.
- **It cannot tell:** "3 files differ from this version: a.ini, b.sav and 1 more". The piece says "Installed, files changed", and *Keep as a new version* is neutral: nothing has to be done.

#### Add-ons

**Drawn.** "What is switched on?" A whole folder with rows 16 higher than `row`: tile, name with its version, one muted line ("12 files replaced, 2 added, 640 MB"), "On" or "Off" and the toggle, then "…". Below the last row, at the text line, *Add an add-on…*. The faint logo at the lower right.

- **Switching changes nothing yet.** The foot rises: "Not applied yet" with "Better Lighting goes off." and the main button *Apply changes…*, beside it *Discard*. Applying goes through the same preview as any other change; its numbers are about the add-ons' own files. While it runs, the foot is "Changing the add-ons", the amount and *Cancel*.
- **A file that was changed here** since (by the program, or by hand) is asked about: "1 file was changed here", "Keep a copy of shaders/lighting.ini as it is now?", *Keep a copy* or *Discard the changes*, neither chosen beforehand.
- **What cannot be put back** (an original is nowhere to be had) is said in the preview, and after the change at the foot until *OK*: "2 files cannot be put back as they were", and "Let Steam check the game's files to get them back." or, without a launcher, "They stay as they are. To get them back, repair or reinstall the program."
- **Profiles** only show once there is one: above the rows a dropdown with the profile's name, *Original files* among them, beside it "In use" or the button *Use this…*, and "…" with *New profile…*, *Rename…*, *Duplicate…*, *Delete profile…*. Nobody has to know about them: without a profile the first add-on that is switched on makes one, *With add-ons*, and the preview opens. Adding an add-on offers to make one, and without a profile "…" of the first add-on leads there too.
- **Order** matters where add-ons change the same files: a grip at the left of the row under the pointer, *Move up* and *Move down* in "…", `Alt+Up` and `Alt+Down`. The muted line says what loses: "14 files come from Better Lighting instead".
- **One that does not fit** has its name in `fg_faint`, the toggle off and disabled, and the reason as its muted line with a dot. One that changes protected files can never be switched on; the tooltip names the files.
- "…" of an add-on: *Move up*, *Move down*, *Export add-on…*, *Delete add-on…*; an add-on in use cannot be deleted, and the entry says so.
- None yet: "Add-ons change some files, such as better textures." and *Add an add-on…*. Before a version is there: "Add-ons can be added once a version is in the folder."

#### Files

"What belongs to it?" A whole folder. First line: "1,204 files, 48 GB". Then *Leave out*: each pattern a row with ✕ (*Include again*), a field with *Add* and the help "* is any name, ** any folders below.", and "Often left out here:" with suggestions as quiet buttons. After a change the foot rises: "Not saved yet", "Saving reads the files again. None are deleted.", *Discard* and the main button *Save and read again*. *Details* holds examples of what is left out and what cannot be part of a version, with the reason.

The drawing shows "Changes since V1.4.0" with a size for each file. The engine cannot tell that, so it is not there.

### A folder that is not here

**Drawn.** "Where does it go?" The folder page of a folder that does not exist yet, opened by *Get it…* on Home or from *Add a folder*.

```text
╭ ←  Skyline Racers  ╲
│    Not on this PC…  ╲──────────────╮  ╭──────────────────────╮
│                                   ╱  ╱   (A) Alex offers      │
│     Goes to                      ▰▰▰▰    Season 3             │
│     E:\Games\Skyline Racers ⌄   ▰▰▰▰     Released October 2   │
│     A new folder, 212 GB free  ▰▰▰▰      [Get Season 3] Not now  31 GB
╰───────────────────────────────╯  ╰────────────────────────────╯
```

- No segmented control, no *Create patch*, no "…". The tab is not a menu; below the name it says "Not on this PC yet".
- **The left piece is hollow** until the folder exists.
- **The place** is a *name that can be changed*. Its menu: the folder that looks like it, if there is one, "Looks like the same folder"; new folders below the places where the user's folders are, each with "A new folder"; line; *Another place…*. The free space is that of the drive chosen. Not enough: a dot and "It needs 31 GB, 12 GB are free.", and the button is off. Another choice holds only while the page is open. A long path in a tight window keeps its drive and its last name: `E:\…\Skyline Racers`.
- **A folder looks like it** (`OfferedFolder::LooksLike`): it is chosen beforehand, the tab says "Check where it goes", the line "Looks like the same folder, with V1.4.0", and the left piece is filled. The size is then only what is missing. It is a suggestion, and never linked without this page.
- *Get Season 3* links the folder (`link_shared_item`) and starts. The page stays: "Getting it from Alex", the seam sews, *Cancel*. At the end it is the folder page of that folder.
- *Not now* leads Home, where the row is gone. Toast: "Alex is told: not now", "You can still get it under Add folder."
- A folder that somebody shares without an offer (an older UDM on their side) opens the same page from *Add a folder*, with "Available from Alex" and without *Not now*.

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
       About 1.4 GB instead of 48 GB  [Offer to a friend…] [Create patch]
       Stays on this PC, in D:\Patches ⌄
```

- **Each piece is one large button**, with the outline of the piece for the pointer and the focus. In it: tile, label, version (Old in `fg_muted`, New in `fg`) with a chevron, where it is, and its date or path in 13 muted. Old begins at `pad` and 48 below the top of the body (tight 28); New is anchored at the lower right with the same distances, its text at least 366 wide from the edge of the window's column. A name is at most 56% of the width.
- **Where it is:** "This PC", "Another folder on this PC", "From a version file", "Not on this PC, and not needed" for an old version of which only the list is left, and "What is installed now" for a folder of the library that is taken as it is. An empty piece says "Choose" with "A version or a folder on this PC", for Old also "or a version file".
- **The menus of the pieces:** the versions on this PC with their date, for Old also those whose files are gone but whose list is here, the installed one with the word "Installed"; *From another folder in UDM…*, a list with search; *Another folder on this PC…*; for Old also *A version file from somebody…*; *Swap old and new*, unless Old is a version file.
- **Filled in when it opens.** From a folder: New is the installed version, Old the one before it; from a version's row that version and the installed one. Nothing is filled in if it is not certain which came before. Choosing one side fills the other only where the choice is as good as made. From Home it opens for the folder that was opened last if that has two versions here, otherwise empty.
- **The foot** says about how large the patch will be: "About 1.4 GB instead of 48 GB" from `estimate_patch`, with "About" and "instead of" in `fg_muted` 400. It is always "About": it is worked out from the two lists of files, before anything is compressed. If a list is not here it says what the patch does: "Turns V1.4.0 into V1.4.1". The line button chooses the place: the last one, *Next to the folder*, *Documents*, *Choose place and name…*. If the name is taken the line reads "That name is taken, so this one gets a number."
- **Options…** is a dialog with *Speed or size* (Fast, Balanced, Smallest) and a line below that says what the choice means, *Name of the new version* and *What’s new*, then *Done*. What is typed goes into the patch and is shown to whoever applies it, also if the version was released under another name before; the piece of the new version says *Called “Winter” in the patch* from then on, and the result has the name. A name has at most 60 characters. Nobody has to open it.
- **Not ready:** the headline says what is missing ("Choose the old version"), both buttons are off. The same on both sides: "These are identical. There is nothing to patch." A side that cannot be used says why in its last line, with a dot.
- Choosing the folder is one thing, the order another: if New is known to be older than Old, the foot says "Goes back from V1.4.1 to V1.4.0" and it can still be made.
- ***Offer to a friend…***, big and neutral, stands left of the main button only while [there is somebody](#who-sees-what), if New is a version of a folder in UDM and Old is no version file. It opens the offer page with New; the arrow leads back here with both sides as they were. Alone, the page has only *Create patch*.

**Working.** The chevrons, *Options…* and both buttons go; the pieces stay and are no longer buttons. The seam is sewn. Foot: "Creating the patch", the amount below ("1.2 of 1.9 GB"), and *Cancel*, big and neutral. This is the picture the owner loves: large, calm, nothing else on it.

**Done.** The pieces become one, the seam goes grey. Upper left: tile with a file, "Patch file", "V1.4.0 to V1.4.1", its place. Lower right: "Size", "1.4 GB", "Instead of 48 GB". Foot: "Patch created", "312 files changed, 41 added, 9 removed" without what is zero, *Show in folder*, and the main button *Done*, which leads back to where one came from. If Old was another folder on this PC, *Apply it there…* stands before *Show in folder* and opens the apply page with both filled in. If a friend is known to have exactly the Old version and was not offered New yet, *Offer to Robin* stands before *Done*: one click offers it and shows the offer page. Of several, the one who is online; nobody, no button.

**Not done.** Cancelled: the page as before, with "Cancelled. Nothing was changed." as the line until something is changed. Failed: the failure's title and advice in the foot, *Details*, and *Try again*. Both sides turned out the same: "These are identical." and "There is nothing to patch."

**A version file as Old** moves the pieces apart, since the old version is on another PC: "Old", its file name, "From a version file". The line button then says "**A file to send back,** in D:\Patches ⌄", and afterwards "Patch created" with "Send it back. It opens in UDM."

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

The notice is the first that applies: a program holds files open (*Check again*); some of it is not available (who has it, *Check again*); not enough space (*Free up space…*, which leads back here); files of the user are in the way (the choice *Keep my copies* or *Replace them*, never decided beforehand; for add-ons [files changed here](#add-ons)); a restore that loses changes; add-ons that will be switched off. *Details* has the notes, the files that cannot be put back, the order of the two versions and how it is known, the space it needs, the change in size, where it comes from and how long it takes, and the changed files by kind with their names.

What cannot be put back when add-ons are switched is said above the notice.

The main button is a verb: *Update*, *Get it*, *Go back*, *Switch*, *Restore*, *Apply*. `Enter` presses it, except where files of the user would be lost. Pressing it closes the dialog; the page shows the work.

#### An interrupted update

On the folder page the left piece says it with the two buttons (see the table there). From Home the same choice is a dialog: "Update interrupted", "Updating Skyline Racers stopped halfway. Your files are safe.", *Details* with the path and the start, *Put everything back* and *Finish the update*. Neither is taken by `Enter`. Three damaged cases:

- Neither is possible: "UDM cannot read its own record of the update, so it can neither finish nor undo it. The files are left as they are." and *Remove from library…*.
- Only putting back: only that button.
- Only finishing: only that button, with "It takes what the folder holds now as its version."

### Activity

A page, reached from the line on Home, from Settings, and with `Ctrl+J`. "What is UDM doing?" A whole folder with rows:

- **Now:** title ("Getting Orbital Sandbox from Robin", "Robin is getting Project Meridian"), below it the step, the small seam, at the right "35%, 68 MB/s, 4 minutes left", *Pause*, ✕. A click goes to its page, where there is one.
- **Waiting for you:** interrupted updates (*Resume or restore…*) and what failed, with a dot, its reason and advice: *Try again*, *Look again* where the change must be compared afresh, *Details*, ✕ *Remove from the list*.
- **By day:** what is over, one line each: "Patch created for Project Meridian", "1.4 GB instead of 48 GB". At the end *Clear finished*.

Nothing yet: "What UDM does is listed here." No totals, no statistics.

### Settings

**A popup, not a page**, over the dimmed page one was on: 760 × 560 in the middle, `surface_raised`, corners of 14, no folder shape. At the left, 212 wide, "Settings" and the sections *General, Storage, Friends, Advanced, About & updates*, each 40 high with a glyph, the open one with the bar of 3; at the right the section's name, ✕, and its rows, which scroll on their own. A row has a name, at most one muted line, and the control at the right, with a 1 px line between rows. In a small window it keeps 24 to the edges; where that leaves less than 700, the sections stand above the rows without glyphs.

A click beside it, `Escape`, ✕ and `Ctrl+,` close it, and one is exactly where one was: nothing reloads, work goes on. The click beside it presses nothing below. **Everything is saved as it is changed**, and a value typed halfway is taken on closing if it is valid, so leaving never loses anything. *Free up space…*, *Keyboard shortcuts* and questions such as *Remove friend…* open in its place and lead back to it.

| Part | Rows |
| --- | --- |
| **General** | Theme: *Windows, Dark, Light* · Accent colour: first *Like Windows* by name with a dot of its colour, then a dot of 22 in a target of 34 for each other, named by its tooltip; the chosen one with a ring of 2 in `fg` and its name as the line of the row ("Your Windows colour" for the first) · Text size: *Normal, Large, Larger* · Reduce motion · 24 of space · Kept versions, for new folders, with the meaning of the choice as its line, and *How many* or *Space limit per folder* below it where the choice needs it · Patches are saved in, with the folder · Sharing, "Friends get what you offer them, and nothing else." or, when off, "Nothing is sent or received." · **Window:** *When I close the window: Keep running in the tray* (at the start), *Quit UDM* · *When I minimise the window: To the taskbar* (at the start), *To the tray* · *Start with Windows*, off at the start, "Starts quietly in the tray."; off as well where the Task Manager turned it off, and turning it on here undoes that |
| **Storage** | the data bar of the disk · "4.6 GB can be freed", *Free up space…* · *By folder*, closed, with what is kept named ("2 kept versions use 3.4 GB instead of 96 GB", "64 GB copy", "2 kept versions and a copy use 66 GB") · *Where kept versions are stored*, *Choose folder…*, *Use the default*, or that they are being moved |
| **Friends**, only while sharing is on | the friends and groups themselves, then what they see and the connection: see [Friends in Settings](#friends-in-settings) |
| **Advanced** | *Speed or size* · *Block size* · *Find friends on this network* · *Connect through a server when needed* · *A server of your own* · *File for somebody who helps you*, *Export diagnostics…* · *ID of this PC* |
| **About & updates** | the logo with the version, who made it and *View on GitHub* · the state with *Check now* or *Download and install* · *Get early versions*, "For trying out what comes next. Can be less reliable." · *When there is an update* · *Keyboard shortcuts* · *Activity* |

## Friends

UDM does not push anything to anybody. A version is **offered** to friends and groups; they get it when they want to, and their PC tells how far it is. Everything here follows from one picture, [a gap between the two pieces means another PC](#what-the-app-is): what comes from somebody is the new piece on the right, and when I give, mine is the new one and those who get it stand on the left. The thread runs across the gap while something goes over, the same thread on both PCs.

There is no friends page, no list of news and no number. **One direction, one place, one button:** getting happens where the version stands, giving on the offer page and nowhere else. The clicks to count when it is built, from the folder page or, where it says so, from Home:

| | Clicks |
| --- | --- |
| Get from a friend | 1 on Home, 2 through the folder page |
| Give to the likely friend | 2: *Offer…*, *Offer to Robin* |
| Give to another friend or a group | 3 |
| Give right after creating a patch | 1 |
| The first friend, with sharing off | 3: "…", *Offer to a friend…*, *Turn on and copy invitation*. On the other side: *Add folder*, *Paste invitation*, *Accept* |
| See who of a group has it | 1 |

### Who sees what

**There is somebody** while sharing is on **and** there is at least one friend or group, or an invitation that is still open (`AppStore::is_social`). Everything about friends shows only then.

| | Alone, or sharing off | There is somebody |
| --- | --- | --- |
| Home | nothing | disc and name at a button; what became of an offer in the second line |
| Folder, installed piece | "48 GB on this PC" | *Offer…* and one line |
| Folder, "…" | *Offer to a friend…* | the same |
| Row of a version | *Create patch*, *Go back* | also *Offer…* |
| Create a patch | *Create patch* | also *Offer to a friend…* |
| Settings | the row *Sharing*, "Nothing is sent or received." | also the section *Friends* |
| Add a folder | *Paste invitation* | the same |

So somebody alone meets the word "friend" twice: in one menu entry of a folder, and below *Paste invitation*, which has to be there for whoever is invited. No empty list, no hint, no dot, no dimmed entry. Turning sharing off hides all of it at once and deletes nothing.

### The offer page

**Drawn.** "Who gets it?" Reached by *Offer…*, by the line beside it, by *Offer…* on a version, by "…", from the create page and right after a patch. The arrow leads back to where one came from. In the tab "Offer to a friend" below the name; the steep seam at 60%, always apart; the foot at the normal text line.

```text
╭ ←  Project Meridian ╲
│    Offer to a friend ╲──────────────────────╮  ╭────────────────╮
│        Goes to                             ╱  ╱                  │
│ ▌(R)   Robin                         …    ▰▰▰▰    Installed      │
│ ▌      Online, has V1.4.0                ▰▰▰▰     V1.4.1 ⌄       │
│  (S)   Sam                      Waits   ▰▰▰▰      Released Nov…  │
│        Offline, has V1.3.9             ▰▰▰▰       ✎ Add a line…  │
│  (∷)   Friday Crew      3 of 5 have it ╱  ╱                      │
│        5 people                       ╱  ╱                       │
│        ⚇ Someone new…   ⚇ New group… ╱  ╱                        │
╰─────────────────────────────────────╯  ╰────────────────────────╯
       About 1.4 GB for Robin                       [ Offer to Robin ]
       Robin decides when to get it. Nothing changes there before that.
```

**Left: who.** "Goes to" at the text line, then *person rows*, 12 from the left edge of the piece (tight 8), 116 free at the right for the seam (tight 96): friends the folder is shared with, other friends, groups, and last an open invitation. Blocked people are not there. The list scrolls between "Goes to" and the two quiet buttons below it, *Someone new…* and *New group…*; its edge fades over 44 where it goes on.

- **Muted line:** "Online" or "Offline", then ", has V1.4.0" · ", has the newer V1.4.2" · ", has an unknown version" · ", not shared yet" · nothing, if it is shared and nothing was heard. A group: "5 people", without oneself. An invitation: "Someone new", "Invited, until January 4, 2027"; its "…" has *Copy again*, which copies the same text, and *Withdraw invitation*, which ends the offer that waits for it as well.
- **At the right**, only for rows that are not chosen, as the foot speaks about the chosen one: "Offered" · "Waits" · "0.6 of 1.4 GB" · "Has it" · "Not now" · "Offered V1.4.0" for another version · "3 of 5 have it".
- **Cannot be chosen:** somebody who has a newer version; a group with which this folder is not shared yet and in which one is only a member: "5 people. Only some may offer here."
- **Chosen when it opens:** the person of the line that was clicked; from the create page whoever has exactly the Old version. Otherwise the best match: online before offline, known to have an older version before not known, a person before a group, nobody who has it or was offered it already; with nobody, *Someone new*. It is a suggestion in a list, and nothing goes out before the button.

**Right: what.** "Installed" or "On this PC", the version, its date. The name can be changed if more than one version is complete here. Not while an offer to the chosen one is open: then this is the version that was offered. *Add a line…* turns into a field, 240 wide, 140 characters, "A line for Robin"; it goes out with the offer and stands there in quotes afterwards. A version without a name has a field *Name* in place of the date, since the friend would read "Unknown version" too; it can be offered without one.

**Newer than what?** Only whoever offers a version can know that, and whoever gets it reads *Update* instead of *Get it* only if it was said. So below *Add a line…* stands one quiet tick, *Newer than V1.4.1*, or "Newer than the version first seen December 28, 2026" for one without a name. It names the version that this one most likely follows (`SharePreview::suggested_predecessor`): of those that this folder held before, the one offered last, else the most recent. There is no tick if there is none, or if that one is known to be newer. It is set from the start only if the order is known already, from *Newer or older…* or from a release; otherwise UDM would claim something that nobody has said. Taking it out of a known order takes the order back. An offer that is out shows no tick: what it said is said.

#### The foot

It says every state once, in words that stay true when the page is left.

| State | Headline | Line | Buttons | Seam |
| --- | --- | --- | --- | --- |
| Not offered, their version known | "About 1.4 GB for Robin" | "Robin decides when to get it. Nothing changes there before that." | **Offer to Robin** | apart |
| Not offered, not known | "At most 48 GB for Kim" | "Less if Kim has an older version. Nothing changes there before Kim gets it." | **Offer to Kim** | apart |
| Not offered, offline | "About 2.6 GB for Sam" | "Sam is offline. It goes out once both PCs have UDM open." | *Create a file instead*, **Offer to Sam** | apart |
| Not offered, a group | "V1.4.1 for Friday Crew" | "Each of the 5 decides when to get it. Nothing changes there before that." | **Offer to Friday Crew** | apart |
| `NotReached` | "Waits for Sam" | "Sam is offline. It goes out once both PCs have UDM open." | *Take it back*, **Done** | apart |
| `Offered` | "Offered to Robin" | "Robin decides when to get it. Keep UDM open until then." | *Take it back*, **Done** | waiting |
| `Getting` | "Robin is getting it" | "0.6 of 1.4 GB" | *Take it back*, **Done** | sewing |
| `HasIt` | "Robin has V1.4.1" | – | **Done** | done |
| They have it without an offer | "Robin has V1.4.1" | "There is nothing to offer." | **Done** | done |
| `NotNow` | "Robin said not now" | "Robin can still get it for as long as you offer it." | *Take it back*, **Done** | apart |
| `AppTooOld` | "Offered to Robin" | "Robin's UDM is too old to answer, so you will not see here what becomes of it." | *Take it back*, **Done** | apart |
| `available` is false | "V1.4.1 is no longer on this PC" | "Robin cannot get it now." | *Take it back*, **Done** | apart |
| Offered with a group | as above | "Offered with Friday Crew." in place of the line | **Done** | as above |

- **The size** is `download_bytes` of `friend_versions` for the installed version, otherwise `estimate_patch` from their version to this one; if neither is known "At most" with the size of the whole version. Sizes and names in `fg` 600, "About", "At most" and "for" in `fg_muted` 400.
- While somebody who is online was not reached yet, the line of "Waits for Sam" is "It goes out in a moment."
- *Create a file instead* is there only if a patch from their version can be made here, which is when `estimate_patch` gives a size.
- *Offer to …* is also the yes to uploads (`allow_uploads`); the row *Sharing* in Settings says it once more. One person or one group at a time. Offering the folder to the same people again replaces the earlier offer, without a question.
- **Before the first offer of a folder** a dialog asks about files that look private, once, if `SharePreview::sensitive` is not empty.
- *Take it back* acts at once and asks nothing: nothing is lost by it, and it can be offered again. If it is being fetched, that stops.
- *Done* leads to the folder page. The offer goes on without the page, over a restart as well, for as long as UDM runs. One that everybody has answered goes by itself after two weeks.

#### A group

Offering to a group opens its members in place of the list; so does a click on a group with an open offer, and the line on the folder page.

```text
   ←    All friends
  (∷)   Friday Crew                        …
  (R)   Robin                         Has it
  (K)   Kim                           Has it
  (J)   Jo          ┃┃┃──────  0.5 of 1.4 GB
  (S)   Sam                Offline, it waits
```

"All friends" is a quiet row of 36 with an arrow; 10 below it the group with a disc of 44 and its name in 22 / 30; then *member rows*: first who has it, then getting, offered, not now, offline. The words at the right: "Has it", the amount, "Offered", "Not now", "Offline, it waits".

Foot: "Offered to Friday Crew", "Each of them decides when to get it. Keep UDM open until then." as long as nobody has begun; then "3 of 5 have it" with who is missing: "Jo is getting it, Sam is offline." Two names at most, then the number: "3 are getting it". "Nobody has it yet", "All 5 have it". *Take it back* takes it back from everybody and is gone when all have it.

#### Someone new, or sharing off

**Someone new** takes the place of the list; with friends there is "← All friends" above it.

| Moment | Left piece | Foot |
| --- | --- | --- |
| Sharing off, nobody known | disc with the glyph, "Someone new" as large as a version's name, "This turns on sharing: friends can then get what you offer them, straight from this PC, and nothing else.", "They see you as" and a field with the name, 180 wide | "An invitation for one person", "Send it in a chat. It works once, for 7 days.", *Create a file instead*, **Turn on and copy invitation** |
| Sharing on | the same; "You can then offer each other versions of your folders. Nobody gets anything else.", no name | the same with **Copy invitation**, without the file |
| Copied | "Waiting for your friend. The invitation can be used once, until January 4, 2027. Whoever has it can use it." | "Invitation copied", "Send it in a chat. V1.4.1 is offered as soon as your friend has used it.", *Copy again*, **Done**. Seam waiting |
| Used | the list, with the new friend chosen and offered to | "Offered to Robin", "Robin has used your invitation, and decides when to get it." |
| Sharing off, friends known | disc of a group, "Your friends", "They can get what you offer them, straight from this PC, and nothing else." | "Sharing is off", "Your friends and what you offered are still here.", **Turn on sharing** |

One click turns sharing on, makes the invitation, ties the offer to it and copies it (`flows/invitation.rs`). If one of these fails sharing stays as it was, and the foot says why in place of its line. The engine keeps the offer with the invitation and makes it when somebody uses it, also after a restart. *Create a file instead* opens the create page.

#### A file instead

For a friend who is offline, or from a person's "…", if their version is known. It is made on this page: seam sewing, "Creating a file for Sam", the amount, *Cancel*. Then done: "Patch file for Sam", "V1.3.9 to V1.4.1, 2.6 GB, in D:\Patches", *Show in folder*, **Done**. It is made for the version Sam was last heard to have; the line names both, because it fits only that one.

### Invitations

An invitation is one line of several hundred characters beginning with `udm1`. **It is never shown for reading or typing.** One button copies it, one button pastes it. It works once, for seven days, and whoever has it can use it.

- **What is copied**, so that the friend knows what to do with it: "Get versions of my folders with UDM. Open UDM, choose Add folder, then Paste invitation:", a line break, the invitation. The engine finds it inside a whole chat message of at most 64 KiB (`MAX_INVITATION_MESSAGE`); nothing longer is put into a field or handed on.
- ***Paste invitation*** is in *Add a folder*, in Settings and, as `Ctrl+V`, on Home. UDM looks into the clipboard only then. What it finds decides what the dialog says, and looking changes nothing and turns nothing on:

| Found | Title | Text and buttons |
| --- | --- | --- |
| Nothing | "There is no invitation to paste" | "Copy the whole message from the chat first, then try again.", *Cancel*, **Try again** |
| One that can be accepted | "Alex invites you" | "You can then offer each other versions of your folders. Nothing comes to this PC without your yes." While sharing is off also "This turns on sharing. Alex sees your answers, and which version you have of a folder you share." and "Alex sees you as" with the field. *Cancel*, **Accept** |
| Into a group | "Alex invites you to Friday Crew" | the same, and "Everybody in it sees who is in it." |
| One's own | "This is your own invitation" | "Send it to a friend, it works on their PC.", *Copy invitation*, *Close* |
| From a friend, or into a group one is in | "You and Robin are friends already", "You are in Friday Crew already" | *Close* |
| From somebody blocked | "You have blocked Robin" | *Unblock*, after which the same window says what holds now, *Close* |
| Too old | "This invitation has expired" | "Ask Alex for a new one.", *Close* |

- *Accept* stands only where `InvitationInfo.standing` is `Acceptable` and it is not expired. The name is what the inviter's PC says about itself.
- **Accepted:** "Connecting to Alex", "Alex's PC has to have UDM open now.", the small seam breathing, *Stop waiting*. The only place where a window waits for somebody else's PC.
- **Not reached:** "Alex's PC cannot be reached", "Ask Alex to open UDM, then try again. The invitation still works until January 4, 2027.", *Cancel*, **Try again**. **Refused** (used, too old, withdrawn): the engine's own sentence, which is in `Failure::detail`, *Close*.
- **Connected:** the window closes. What Alex offers stands on Home; only if that is nothing a toast: "You and Alex are friends now", "What Alex offers you shows up under Folders." On the inviter's side the offer page or the second line on Home says it, elsewhere a toast: "Robin is your friend now", "V1.4.1 is offered to Robin".
- **Without a folder**, from Settings: a dialog "Invite someone" with **Copy invitation**, then "Copied. Paste it in a chat. It can be used once, until January 4, 2027, by whoever has it.", *Copy again*, **Done**.

### Friends in Settings

The section stands between *Storage* and *Advanced*, only while sharing is on. From top to bottom:

1. The friends, then the groups, each at least 58 high, with a disc of 32, the name, one muted line and "…". The line of a friend names the folders that are shared with them or offered to them, so that "who can see this?" has an answer: "Project Meridian, Orbital Sandbox and Skyline Racers", or "No folder shared". A group: "5 people". Nobody: "Nobody yet." An open invitation: "Someone new", "Invited, until January 4, 2027", with *Copy again* and *Withdraw invitation* in "…".
2. *Invite someone…*, *Paste invitation*, *New group…*, side by side.
3. **Blocked**, only if there is somebody, each with *Unblock*.
4. **What friends see:** *Your name* · *Tell friends which version I have*, "Only of folders you share with them."
5. **Connection:** *Connection* ("Online", "Connecting", "On this network only") · *Download limit*, *Upload limit* · *Tell me about new versions*.

### Rare things

Everything about one person or group is in the "…" of their row, on the offer page and in Settings (`flows/people.rs`). All questions are asked once and say what stays.

| Entry | Where | Question | Said with it |
| --- | --- | --- | --- |
| *Create a file for Robin* | offer page, if Robin's version is known and older | – | – |
| *Stop sharing this folder…* | offer page, if it is shared | "Stop sharing Project Meridian with Robin?" | "What Robin has already stays there. You no longer see each other's version of it." For a group: "What people in it have already stays with them. They get nothing new of it from you." |
| *Block Robin…* | both | "Block Robin?" | "Robin gets nothing from this PC any more, not through a group either. Robin is not told." In `danger` |
| *Remove friend…* | both | "Remove Robin?" | "Offers between you end. The folders on both PCs stay as they are. You both stay in Friday Crew. To be friends again you need a new invitation." The third sentence only if it is so. In `danger` |
| *Who is in it…* | a group | the dialog *Group*: the members, "Online" or "Offline" | "What you offer to it, all of them can get." Roles, removing a member and handing over are in here |
| *Invite people…* | a group, only with the right to | *Someone new* with the group's name | "People in the group see who else is in it, and may get what is offered to it.", then "Send it to one person in a chat. The next one needs a new invitation." What they may do is under *Details*, *Member* at the start |
| *Leave group…* | a group | "Leave Friday Crew?" | "You get nothing from the group any more, and it nothing from you. Your folders stay as they are." In `danger`. The owner first chooses, in the same question, who looks after it then |
| *Delete group…* | a group with nobody else in it | "Delete Book club?" | "Invitations to Book club stop working. Your folders stay as they are." In `danger` |

**New group:** "What you offer to a group, everybody in it can get.", a name, *Create group*. It is empty then: "Nobody is in Weekend Builders yet", "Everybody joins with an invitation of their own.", **Invite people…**. Friends cannot be put into a group: each of them has to accept an invitation. **Unblock** makes somebody what they were before.

### What the other person sees

An offer pops up over nothing and asks for no answer. It stands on Home, on the page of the folder or on that of [a folder that is not here](#a-folder-that-is-not-here).

- **While *Tell me about new versions* is on** there is also a toast: "Robin offers Milestone 12", "Orbital Sandbox", *Open*. If the window is not in view it is a notification of Windows with the same words and "Click to open it."; the click opens that folder's page. One that Windows would not show is not repeated, since Home shows the offer in any case.
- **They follow with "install automatically":** a version is installed by itself if nothing has to be decided, otherwise it waits like any other.
- **The sender goes offline or closes UDM meanwhile:** the work fails with the engine's words, on the folder page with *Try again*. "Your files were not changed."
- **The sender takes it back meanwhile:** see "no longer offered" in the table of the folder page.

### Without a connection

- **They need an update from me and their version is known:** *Create a file instead* on the offer page, or *Create a file for Robin* in their "…".
- **It is not known, or they are no friend:** they save a version file (their folder, "…", *Save a version file…*), send it to me, and I choose it as Old on the create page or drop it on UDM.
- **They get my patch file:** a double click opens *Apply a patch* on their PC.

## Dialogs

Over a scrim, one at a time, never stacked. 460 wide for questions, 560 for forms and lists, `pad` inside, title 22 / 30, text muted 8 below. The buttons are at the right: the way out first, the main one last, at least 104 wide. A dialog that only shows something has ✕ in its title row and no buttons. The body scrolls, title and buttons stay. `Escape` and a click on the scrim close it; not the click if something typed or a running job would be lost with it. That click presses nothing below.

The focus starts in the first field, otherwise on the main button, and on the way out if the main button destroys something. If the main button is off, the reason stands left of the buttons. Failures stand above the buttons.

| Dialog | Question and content |
| --- | --- |
| **Add a folder** | 460 wide, rows of `row` with a tile: *Choose a folder…*, "Or drop it on the window"; *Choose a file…*; *Games found on this PC…*; the folders others offer that have no row on Home, with a disc: "Skyline Racers…", "Season 3, Alex offers it"; *Paste invitation*, "From a friend, copied from a chat". After a folder was chosen: the path with ✕, *Name*, a problem or "This is already in your library." with *Open it*. *Add* closes it: the row on Home shows the first reading; *Stop adding* is ✕ there and forgets the folder |
| **The decision** | see [above](#the-decision) |
| **Update interrupted** | see [above](#an-interrupted-update) |
| **Options for this patch** | *Speed or size* with what the choice means, *Name of the new version*, *What’s new*, *Done* |
| **Private files** | once, before the first offer of a folder in which some look private: "2 files look private", their names, "They are offered too, unless you leave them out.", *Review files*, *Cancel*, **Offer anyway** |
| **Add an add-on** | which folder, if not known; *Choose folder* or *Other ways* (a modified copy, what changed in this folder, an add-on file); then the files by kind with ticks and search, private-looking ones unticked, *Name*, *Add add-on*; then which profile gets it: "It is not switched on yet." |
| **New, rename, duplicate a profile** | *Name*, and for a new one the add-ons that fit |
| **Edit version** | *Name*, *Version number*, *Release date*, *Notes*; "Which release date is right?" with who says so; *Details*: where each value comes from |
| **Newer or older** | *Compared with*, then "V1.4.2 is": *Newer, Older, An alternative, On a separate line, Not known*. A contradiction is explained and not saved |
| **Invite someone**, **Accept invitation** | see [Invitations](#invitations) |
| **Group**, **New group** | see [Rare things](#rare-things): members with role and presence, *Invite people…*, *Leave group…*, remove, change role, make owner, each with its question in the same dialog |
| **Free up space** | "You cannot go back to these afterwards:" and the versions by folder, with "The copy for going back after updates" where a copy goes ("You switched these copies off:" if there is nothing else); what is left over from downloads; a warning if the wanted version is among them; *Free up 4.6 GB*, never by `Enter` |
| **Keyboard shortcuts** | the list; no buttons |
| **Confirmations** | a question as title, what will be gone and what stays as text, the verb as button. In `danger` if something is lost |

Confirmed are: removing a folder from the library, removing a kept version, keeping fewer versions, keeping changes as a version, deleting an add-on or a profile, blocking or removing a friend, stopping to share a folder with somebody, leaving a group, installing automatically, everything about members and owners of a group, closing while work runs.

*Accept invitation* is the only window that waits for another person's PC. What waits for a person elsewhere breathes on its page and lets one go.

## Start and end

- **Starting:** the window appears with title bar and the faint logo. Nothing for 200 ms, then empty rows.
- **It could not start:** in the middle a whole folder without a tab, at most 560 wide: "UDM could not start", what happened, "Your folders are not affected.", *Try again* as main button, *Save details…*, *Details*. If the data belongs to another UDM that is open: "UDM is already running" with what to do. *Settings* and all else are not there.
- **After an update of the app** a toast: "UDM was updated to version 1.4" or "Version 1.4 of UDM did not start, so the previous version is back."
- **The tray.** Closing the window keeps UDM running in the tray unless *Quit UDM* is chosen; minimising goes there only if chosen. The first time, a notification of Windows says "UDM is still running" and "It is in the tray, beside the clock. You can change this in Settings, General."; a click on it opens those settings. While Windows shows no notifications, as during a full-screen game, it is kept for the next time. The icon is the logo on its dark tile. A click opens the window as it was left. Its menu is Windows' own: *Open UDM*, a quiet line for work that runs ("Updating Project Meridian, 43 %", also the tooltip), *Settings*, *Quit UDM*. Work, watching folders and sharing go on; nothing is drawn. A second start and a file opened from outside bring the window up, on a screen that is there. Without a tray closing quits, and the setting says why; if the taskbar goes and does not come back, the window comes up by itself. With sample data the icon is called "UDM, sample data".
- **Quitting while work would be lost** brings the window up and asks "Quit while UDM is working?" with one sentence for each of the first three tasks ("The patch for Project Meridian is not saved.", "The update of Skyline Racers stops. The folder is put back as it was, or you are asked to finish it next time."), "2 more stop as well.", *Cancel* and *Quit UDM* in `danger`. Going to the tray never asks. Work that loses nothing (reading, comparing, sending to others) is not mentioned. Afterwards, if it takes more than 300 ms, the window dims: "Closing. Tasks are being stopped safely…", and the icon says "Quitting. Tasks are being stopped safely.". When Windows shuts down UDM stops its tasks by itself and asks Windows to wait. Windows waits only for a window that can be seen; from the tray there are about five seconds, and what is not at a safe point by then is put back or finished at the next start. A downloaded update of the app is installed when UDM quits, and it comes back in the tray if that is where it was. As closing does not quit, *About & updates* has *Quit and install* for it.
- **Drafts are not asked about:** two versions chosen on a page are quickly chosen again.

## Words

Folder, version, patch, version file, add-on, profile, friend, group, invitation. *Create patch*, *Apply patch*, *Get V1.4.2*, *Not now*, *Go back*, *Update*, *Switch*, *Restore*, *Check files*, *Free up space*, *Offer*, *Take it back*.

| Say | Not |
| --- | --- |
| Old, New (a patch); Installed, Available, Before (a folder) | From, To, source, target, base |
| Stays on this PC, in D:\Patches | local, output folder |
| Offer to Robin; Robin offers; Take it back | send, push, share with, cancel offer |
| Get V1.4.1; Getting it from Robin | download, accept, receive |
| Robin is getting it; Robin has V1.4.1 | uploading, sent, delivered, seen |
| Robin said not now; *Not now* | declined, rejected, no |
| Waits for Sam; it goes out once both PCs have UDM open | pending, queued, unreachable |
| Invitation; Copy invitation; Paste invitation; Accept (only here) | code, link, key, token |
| Someone new; friend; group; 5 people | contact, user, peer, member count |
| Online, Offline | direct, relayed, connected |
| Version file | file list, manifest, version information |
| Kept on this PC | recorded, archived, retained |
| Not available; Robin is offline | missing blocks, no peers |

Never: manifest, hash, chunk, delta, build id, peer, device, sync, retention, payload. An own second PC is a friend like any other, since the engine knows no difference. Names stand at the beginning of a sentence where that is possible: "Robin decides when to get it."

**For every sentence with a name in it:** does UDM know this right now, or did it know it once? What was heard once is a version ("Robin has V1.4.0"), never a behaviour ("Robin still has", "is behind", "has not answered").

Sentence case. No exclamation marks, no full stop after labels and headlines. Buttons are verbs; "…" follows when a question or a choice comes first. Between a value and its place stands a comma, not a dot or a dash: "1.9 GB from Robin", "1.2 of 1.9 GB". Sizes and dates come from `udm_api::format`, `VersionLabel` and `DateLabel`. "Newer" and "older" only when `Relationship` says so. A date that is not a release date, or only an estimate, says so.

**Sentences that are only sometimes true** are written from the facts, never from habit: "V1.4.1 stays on this PC" only if it is kept (by default UDM keeps only the installed one); "On this PC" only if all of it is here; "from Robin" only if it can be got from there now.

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
| `Ctrl+V` | on Home, outside a field: *Paste invitation* |
| `F1` | Keyboard shortcuts |
| Arrows, `Home`, `End`, `Page` keys | through lists, menus and segments. On the offer page they choose the person at once |
| `Enter` | opens a row or menu; outside a control, the main button of the foot or dialog. On the chosen person and in the field for a line or a name: the main button of the foot. On a group with an open offer: its members |
| `Space` | the same as a click |
| `Alt+Up`, `Alt+Down` | moves an add-on |
| `Escape` | closes the menu, then the dialog, then the toast, then the details, the field for a line, the members of a group or *Someone new*; then goes back |

- **`Escape` never cancels work.** Neither does `Enter` start something that can lose files, take an offer back or say *Not now*.
- Everything is reachable with `Tab` in visual order: arrow, name, commands, old piece, new piece, list, foot. A list is one stop. What appears under the pointer also appears with the focus.
- The focus is a ring of 2 in `fg`, outside a control, inside a row, and along the outline of a piece. After a button that had it is gone, the focus goes to the next thing to do, never nowhere. On the offer page it stands on the chosen person at first, on *Done* after offering, and on *Offer…* after coming back.
- Pieces are buttons with full names: "Old: V1.4.0, this PC, released October 14, 2026". The seam is a progress indicator with the name of the work and its value; its step is announced, the percentage is not. A person row reads "Robin, online, has V1.4.0, offered", *Get* on Home "Get V1.4.2 from Robin". Tiles, discs, the chain and the faint logo are decoration.
- Text has 4.5:1 in both themes with every accent, controls and their states 3:1. Nothing is told by colour or by the seam alone: the words beside it say the same.
- Nothing smaller than 28 × 28 to click; rows and pieces are large on purpose.

## What cannot be promised

Where a drawing shows more than the engine can do, or where one would like to say more than is known, this is what the app says instead. When the engine learns it, the line can go.

| Not | Because | So the app |
| --- | --- | --- |
| "1.4 GB instead of 48 GB" as a fact before the patch is made | it is worked out from two lists of files, before anything is compressed; and only if both lists are here | says "About 1.4 GB"; without the lists, what the patch does. The exact size afterwards |
| "Sent", "Delivered", "Seen" | an offer is known to have reached their PC; nobody knows if somebody read it | says "Offered to Robin" |
| "Robin has not answered" | they may have got it another way, or told UDM not to say what they have | says "Offered to Robin", forever if need be |
| "Sam gets it when he is online" | both PCs have to run UDM at the same time; there is no server between them | says "It goes out once both PCs have UDM open." |
| "Robin has V1.4.0" for any folder | told only of folders the two share, only if Robin allows it, only as of the last contact, and by somebody who was only offered a version only after getting it | says "Online" and nothing after it; the tooltip has "Heard December 27, 2026". The first offer to somebody mostly says "At most 48 GB" |
| "Robin still has V1.4.0", "is behind" | only a known order allows older and newer | names the version, and nothing if the order is not known |
| A time ("in 5 minutes") or a percentage for somebody else's download | not known | shows bytes of bytes |
| "Robin took it back", as a fact | an offer also goes when the version is gone from that PC; the engine tells no difference | says "V1.4.2 is no longer offered" and names both reasons |
| Undo after *Not now* | the engine has none; getting it ends it | says "You can still get it here." |
| What others in a group answered, to its members | only the sender hears it | says nothing |
| That a file for Sam fits | it is made for the version last heard | names both versions |
| That *Take it back* undoes a finished download | what they have stays theirs | takes the button away once they have it |
| "V1.4.1 stays on this PC", about a friend's PC | depends on what their UDM keeps | says nothing |
| "V1.4.1 stays on this PC", about this one | only if it is kept | says it only then |
| "Update that folder right away" | there is no single step; a patch is made, then applied | offers *Apply it there…* afterwards |
| "Changes since V1.4.0" with a size for each file | only counts and names, for a change that is about to be made | leaves it out |
| A list of patches to choose from | patch files are not remembered | opens a file |

## Where everything went

Every function of the app before this design, and its place now. Nothing is left out on purpose except what the last table says.

| Before | Now |
| --- | --- |
| Home: cards *Create a patch*, *Apply a patch*, *Add a folder* | Home header and lower edge; as large rows when there are no folders |
| Folder list, search, order, placeholders, error | Home |
| Notice about an interrupted update | the folder's row, first in the list |
| Tabs, `+` and its chevron | pages, the arrow, the folder list in the tab, Home, the shortcuts |
| *People* button with a dot, side panel | the offer page and Settings, Friends |
| Folders on offer in People, *Get a shared folder* | Home, [a folder that is not here](#a-folder-that-is-not-here), *Add a folder* |
| Following somebody's versions | *New versions from Robin* in the folder's "…" |
| Top part of People about the open folder | the offer page: its rows and their "…" |
| *Turn on sharing* | Settings, the offer page, accepting an invitation |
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
| *Create patch*, *Share* | tab row; *Offer…* in the installed piece, *Offer to a friend…* in the "…" menu and on the create page |
| Check files, keep as a new version, export version information, keep previous versions, free up space, remove from library | "…" menu; *Export version information* is now *Save a version file* |
| Notices of a folder (seven kinds) | the pieces, by the table on the folder page |
| Versions list: value, one action, disputed dates, twins of one day, separate ways | the folder and *Other versions* |
| Details of a version, *Advanced*, *Always keep on this PC*, settling a disagreement | details below the row or the folder |
| Add-ons, profiles, order, fit, *Apply changes…* | Add-ons |
| Files: count, left out, suggestions, details | Files |
| Preview dialog | the decision, only when there is something to decide or to lose |
| Progress dialog with pause, cancel, amount, speed, time left | folder page, create and apply page; speed in Activity |
| Recovery dialog | folder page; the dialog from Home and Activity |
| Settings dialog, five sections | the same popup in the new look, the same rows. *What to keep* and the switch for sharing are in General, *Friends* stands in place of *Sharing* |
| All other dialogs | the same dialogs in the new look |
| Share dialog: with whom, private files, consent, ending access | the offer page; the question about private files; *Offer to …* is the consent; *Stop sharing this folder…* |
| Share dialog: name, number, date, channel, notes, what it follows | *Edit…* and *Newer or older…* of the version; on the offer page the name of a version without one, and *Newer than V1.4.1* |
| Invitations sent and received, groups, blocking, removing | [Invitations](#invitations), [Rare things](#rare-things) |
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
- Long names and paths, an unknown version, a disputed date, a hundred versions.
- Alone, with sharing off: the word "friend" twice, and nothing else. With friends: two with the same first letter, a name of 40 characters, twelve friends and three groups, a group of fifty, a line of 280 characters in Arabic, an offer for a folder that looks like one here and is another.
- Two copies with their own data folder: count the clicks against the table in [Friends](#friends). The friend goes offline in the middle, the sender closes UDM, both start again: the words are true before, during and after.
- Count: filled buttons, boxes, sentences. Remove one of each and look again.
- Read every word aloud. Is it true in this very state? Delete what nobody would miss.
- Go through [Where everything went](#where-everything-went) for the part that was rebuilt.
