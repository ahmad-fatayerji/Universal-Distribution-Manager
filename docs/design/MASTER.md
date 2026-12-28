# Design system

Source of truth for every screen. The owner rejected the first design as cluttered, ugly and too much about friends. This one follows the look of their own app **Veil** (https://github.com/ahmad-fatayerji/veil, MIT, same author, same toolkit). When a rule below leaves something open, do what Veil does.

## What the app is

A quiet Windows tool for people with big folders. In this order of importance:

1. **Make a patch** from two versions on this PC.
2. **Apply a patch** to a folder.
3. **Keep versions** of a folder and go back at any time.
4. **Add-ons** on top of a folder.
5. Exchange versions with friends. Useful, optional, and out of the way until someone asks for it.

Everything from 1 to 4 works alone, offline, without ever reading the word "friend".

## The rules against clutter

These are checked in review. A screen that breaks one is not done.

1. **One question per screen.** If it cannot be named in five words, split the screen.
2. **At most one filled accent button** in view. Everything else is a neutral button, an icon button or a menu entry.
3. **No box inside a box.** A surface holds rows, separated by space or a 1 px line, never by more borders.
4. **No badges or pills.** State is a word in muted text, with a 7 px dot in front of it only when it needs attention.
5. **Say only what is not normal.** No "Ready", "Up to date", "None", "0 files", "Nobody else has this". No empty sections.
6. **A row has two texts:** a name, and one muted line or one muted value. The rest is one click away.
7. **Helper text only where someone could lose something** or cannot guess the consequence. One sentence, at most 60 characters where possible. Never explain a label by repeating it.
8. **At most one notice per screen**, the most urgent one.
9. Details (space needed, lists of files, who has it, ids) live behind **Details**, closed by default.
10. When in doubt, leave it out and leave space.

## Colour

Veil's tokens, exactly. Neutral greys, one accent, and the accent is **the user's Windows accent colour**, corrected to 4.5:1 as in Veil's `accent_shades`; without one it is the blue below.

| Token | Light | Dark | Use |
| --- | --- | --- | --- |
| `bg` | `#f3f3f3` | `#1c1c1c` | Window |
| `surface` | `#ffffff` | `#242424` | Cards, lists |
| `surface_raised` | `#ffffff` | `#2c2c2c` | Dialogs, menus, side panel popovers |
| `surface_sunken` | `#ebebeb` | `#171717` | Title bar, track of a segmented control |
| `fg` / `fg_muted` | `#1a1a1a` / `#5c5c5c` | `#f0f0f0` / `#a8a8a8` | Text / everything secondary |
| `border` / `border_strong` | `#e5e5e5` / `#d1d1d1` | `#333333` / `#454545` | Lines / inputs, keys |
| `hover` / `pressed` | `#0000000a` / `#00000012` | `#ffffff0f` / `#ffffff17` | Overlays |
| `accent`, `accent_hover` | `#0f62d6`, `#0d55bb` | `#6ea8ff`, `#8cbaff` | Main action, selection |
| `on_accent`, `accent_soft` | `#ffffff`, `#e8f0fc` | `#0b1a33`, `#1f2f47` | On it / tinted tiles |
| `danger` | `#c42b1c` | `#ff99a4` | Destructive, failed |
| `success` / `warning` | `#0f7b0f` / `#9d5d00` | `#6ccb5f` / `#fce100` | Dots and callouts only |
| `scrim` | `#00000066` | `#00000099` | Behind dialogs |

There are no other colours: no tinted initials, no teal and orange bars. The data bar uses `accent` for what must be fetched or written and greys for the rest.

## Type

`Segoe UI Variable Text`; `Segoe UI Variable Display` for the two largest; `Cascadia Code` for ids and paths in details. Weights 400, 500, 600.

| Role | Size / line |
| --- | --- |
| Home title | 28 / 36, 600, Display |
| Page and dialog title | 20 / 28, 600, Display |
| Card title | 16 / 22, 600 |
| Row name, body, button | 14 / 20, 500 for names and buttons |
| Section label | 14 / 20, 600 |
| Muted line, segmented control | 13 / 20 |
| Tabs, status bar, values at the right | 12 / 16 |

The text size setting multiplies all of it.

## Shape and space

Grid of 4. Radius 8 for cards, lists, dialogs 12; 6 for buttons, inputs and rows; 4 for small things. Buttons 32 high with 14 at the sides, small ones 28; icon buttons 32 with a 16 px glyph. Rows in lists 44, 56 with a second line. Cards have 16 of padding, a 40 px `accent_soft` tile with a 20 px glyph in `accent`, the title, one muted line, and the shortcut as a key at the bottom right. Content column 760 at most, centred; at least 24 of space around it. Shadows only on hovered cards, menus and dialogs.

Motion is Veil's `motion.rs`: 120 ms and 180 ms, `cubic-bezier(0.2, 0, 0, 1)`, critically damped springs for hover, cards rising 10 px one after another when Home first appears, the segmented control's thumb stretching to its next place. None of it with *Reduce motion*.

## The window

1120 × 760, at least 760 × 560. No sidebar.

```text
┌──────────────────────────────────────────────────────────────┐
│ ⌂ │ Project Meridian ✕ │ New patch ✕ │ + ⌄      👥  — ▢ ✕   │ 40, surface_sunken
├──────────────────────────────────────────────────────────────┤
│                                                              │
│                       one tab's content                      │ bg
│                                                              │
├──────────────────────────────────────────────────────────────┤
│ Updating Project Meridian · 38%                           ⚙  │ 36, bg, line above
└──────────────────────────────────────────────────────────────┘
```

- **Tabs** as in Veil: a home icon, then one tab per open folder or patch, 200 wide and shrinking, middle click and `Ctrl+W` close. The active one is `bg` with an accent outline at the top and sides. `+` makes a new patch, the chevron offers *Apply a patch…* and *Add a folder…* with their keys. Tabs are restored at the next start.
- **People** (`👥`) toggles the side panel. A dot on it when something arrived. It is the only place in the frame that hints at friends.
- **Status bar:** what is running, in words with a percentage; a click opens the *Activity* side panel. Nothing running: the last result for a minute ("Patch created, 1.4 GB"), then nothing at all. The gear opens Settings.
- **Side panel**, 300 wide at the right with a line on its left, one at a time: *People* or *Activity*. Title, close button, content without cards.
- **Settings** and short decisions are dialogs over a scrim. Dialogs never stack.
- The brand mark, two overlapping rounded squares (the old and the new version; the overlap is what stays), lies large and faint behind Home, as Veil's V does.

## Home

"What do you want to do?"

```text
UDM
Small patches for big folders.

┌ ▣ ────────────────┐ ┌ ▣ ────────────────┐ ┌ ▣ ────────────────┐
│ Create a patch    │ │ Apply a patch     │ │ Add a folder      │
│ From two versions │ │ Update a folder   │ │ Keep its versions │
│ on this PC  Ctrl+N│ │ with a file Ctrl+O│ │ and go back Ctrl+D│
└───────────────────┘ └───────────────────┘ └───────────────────┘

Folders                                                        🔍
┌──────────────────────────────────────────────────────────────┐
│ 🗀 Project Meridian                       ● V1.4.2 available │
│ 🗀 Hollow Reach                             Changed · Build 2231 │
│ 🗀 Brand Design Kit                              Winter refresh │
└──────────────────────────────────────────────────────────────┘
```

- A row opens its tab. At the right only the installed version's name, before it one word if something is not normal: *Changed*, *Not found*, *Interrupted*, *38%*. When another version is on offer, that one is named instead, "V1.4.2 available", never beside the installed one. The dot is for what waits for a decision. Path and size are in the tooltip.
- The order is most recently opened first. The search field appears when the icon is clicked or `Ctrl+F` is pressed.
- Without folders the list is absent, not empty. Something may be dropped anywhere: a patch, an add-on, a folder; two folders at once start a patch between them.
- An interrupted update is the one notice Home can show, above the list.

## New patch

"Which two versions?" A page, because it is the main thing the app does.

```text
New patch
From is the old version, To is the new one.

From                              To
┌──────────────────────────┐      ┌──────────────────────────┐
│                          │      │ ▣                      ✕ │
│    Drop a folder here    │  ⇄   │ V1.4.2                   │
│ [Choose folder]          │      │ Project Meridian · 49 GB │
│ [Choose version ⌄]       │      │                          │
└──────────────────────────┘      └──────────────────────────┘

Save to D:\Patches  Change                        [ Create patch ]
▸ Options
```

- Each side takes a dropped or chosen folder, or, with *Choose version*, any version of a library folder whose files are on this PC, grouped by folder and searchable. *From* also takes a version information file, for when the old files are elsewhere. The arrow button swaps the sides.
- **Two versions of one folder are two choices, not four:** once one side is a version of a library folder, the other is filled in with the obvious counterpart, the installed version or the one before it. It is a suggestion and can be changed. Nothing is suggested when it is not certain which one came before.
- *From* is what people have, *To* is what they get. That sentence is the only help text, shown until both sides are set.
- What is below the sides appears only when both are set. *Options* holds *Speed or size*, a name and notes; nobody has to open it.
- Both sides the same: "These are identical. There is nothing to patch."
- Progress replaces the bottom part in place. The result is one big line, "1.4 GB instead of 49 GB", with *Show in Explorer* and *New patch*.
- It opens filled in from a folder's tab: *Create patch* takes the installed version as *To* and the one before it as *From*; two versions ticked in the list fill both.

## Apply a patch

The mirror image: *Patch* → *Folder*. The folder is filled in when one in the library fits. What changes is one sentence ("V1.4.1 becomes V1.4.2"), the space needed is behind *Details*, conflicts are the one notice. Then *Apply*, progress in place, and "Project Meridian is now V1.4.2".

## A folder's tab

"What is in it, and what was?"

```text
Project Meridian                       [Create patch] [Share]  …
V1.4.1 · 48 GB · D:\Games\Project Meridian

ⓘ V1.4.2 is available                                 [ Get it ]     ← the one notice
  1.9 GB to download from Robin

[ Versions | Add-ons | Files ]

○ V1.4.2                 Released December 28, 2026          1.9 GB
● V1.4.1                 Released November 30, 2026       Installed
○ V1.4.0                 Released October 14, 2026       On this PC
○ Unknown version        Shared December 28, 2026            5.0 GB
```

- **Versions** is a plain list on one surface: dot, name, date, and at the right what it takes: *Installed*, *On this PC*, a size to download, or *Not available*. A date always comes with its word ("Released", "Shared"), and one that people disagree about is a dot with "Release date disputed" instead. An unknown version is "Unknown version" in muted text.
- Hovering or focusing a row shows its one action at the right in place of the value: *Go back*, *Switch* or *Get it*. *Go back* only for versions that are known to be older. A click opens the row's details below it: notes, all dates with what they are, who has it, space for keeping it, *Edit…*, *Newer or older…*, *Remove from this PC…*, and the rest, down to the id, under *Advanced*.
- Hovering also turns the dot into a checkbox. With two ticked, a bar rises at the bottom: "V1.4.0 → V1.4.1 ⇄ [Create patch]". It goes from the older to the newer one where that is known, and otherwise up the list, whichever was ticked first.
- When others have something different, the notice offers it; nobody's version is called newer without evidence.
- ***Share* is a button only while sharing is on.** Until then it is an entry of the "…" menu, and the page has nothing to do with other people.
- **Add-ons:** one dropdown names the profile, *Original files* among them, with "In use" or *Use this…* beside it; below it the add-ons with a switch each. Without profiles there is no dropdown. One *Apply changes…* button rises at the bottom when something was switched. An add-on that does not fit is dimmed with the reason as its muted line.
- **Files:** what is left out, as an editable list. The count of files is one muted line.

## Switching versions

One dialog for getting, going back, changing add-ons and restoring. From top to bottom: the title says it all ("Go back to V1.4.0"), a muted line with both names ("Project Meridian is V1.4.1 now"), the data bar with "47 GB Already on this PC, 1.9 GB To download", the tick *Keep V1.4.1 so I can come back (2.0 GB)*, **Details** (closed), and the buttons. A notice only if something is in the way: changed files, no space, a program that is open, an add-on that will be switched off. Afterwards the dialog turns into its progress and then into one sentence.

## People

The side panel. Sharing is off by default: one sentence and *Turn on sharing*. When on: friends as in Veil (avatar with an initial, name, one muted line), *Invite* and *Enter invitation…*; groups below as collapsed names; folders on offer that are not on this PC. In a folder's tab the top of the panel is about that folder: who has access, and *Share*. *Share* itself is a dialog with three things: with whom, the version's name and date (filled in), and the button. Permission to download, version number, channel, notes and predecessor are in its *Details*.

## Activity

The other side panel. What runs is a title, a thin bar and one line ("35% · 68 MB/s · less than a minute left"); what is over is a title and one line, by day. A dot marks what failed or waits for a decision, with what to do about it. No totals and no statistics.

## Settings

Veil's dialog: 760 × 600, sections at the left (General, Storage, Sharing, Advanced, About & updates), at the right rows on one surface per group: label, at most one muted line, control. Saved as they change. A dialog opened from here leads back here when it is closed.

## States

Loading keeps the layout and shows nothing for 200 ms, then quiet placeholder rows. An error stands where the content would be: what happened, what to do, *Try again*, *Details*. Finished work is one line in the status bar, not a toast; a toast only for what failed or arrived while the user was elsewhere.

## Words

Folder, version, patch, add-on, friend. *Create patch*, *Apply*, *Go back*, *Get it*, *Free up space*, *Check files*. A version is *kept*, not recorded; people *get* it, they do not receive it. Never: manifest, hash, chunk, delta, build id, peer, sync, retention, payload. Sentence case, no exclamation marks, no full stop after labels. Buttons are verbs. Sizes and dates come from `udm_api::format`, `VersionLabel` and `DateLabel`. "Newer" and "older" only when `VersionStatus` says so. A date that is not a release date, or only an estimate, says so.

## Keyboard and accessibility

`Ctrl+N` new patch, `Ctrl+O` apply a patch, `Ctrl+D` add a folder, `Ctrl+F` search, `Ctrl+W` close tab, `Ctrl+Tab` next tab, `Ctrl+,` settings, `F1` all of them. Everything is reachable with Tab in visual order, lists with arrows and Enter; what appears on hover also appears on focus. A 2 px accent ring shows the focus. Roles, names and values are set. Text has 4.5:1, controls 3:1. Nothing smaller than 28 × 28 to click.

## Before calling a screen done

- Put its screenshot next to Veil's (`docs/media` in the Veil repository). Would someone believe that one person made both?
- Count: filled buttons, boxes, sentences. Remove one of each and look again.
- Light and dark, 760 × 560 and 1440 × 900, text size *Larger*, keyboard only.
- Read every word aloud. Delete what nobody would miss.
