# Design system

Source of truth for every screen. Derived from the `ui-ux-pro-max` design system search ("Flat Design" for light, "Dark Mode" for dark, palette "Folder blue + file amber"), adapted to a Windows desktop tool and to the spec: both themes are first-class, and the app must not look like a developer tool or imitate a game store.

## Character

Calm, exact, friendly. A well-made desktop utility that happens to know about games. Flat surfaces, one accent colour, generous spacing, real numbers. Nothing glows, bounces or decorates.

**Signature element: the data bar.** One horizontal bar that splits a version into *already on this PC* and *to download*. It is the product's promise in one glance, and appears wherever a version could be installed, while it is being installed, and afterwards as the actual saving. The storage page uses the same bar for space. Always with written amounts; never colour alone.

## Colour tokens

Components use tokens, never literal colours. Text pairs meet 4.5:1 and control outlines 3:1 in both themes.

| Token | Light | Dark | Use |
| --- | --- | --- | --- |
| `background` | `#F6F8FB` | `#0B1120` | Window |
| `surface` | `#FFFFFF` | `#131C2E` | Lists, cards, sidebar panel |
| `raised` | `#FFFFFF` | `#1B2740` | Dialogs, menus, toasts |
| `muted` | `#EDF1F7` | `#1E2A42` | Hover, wells, neutral badges |
| `foreground` | `#0F172A` | `#F1F5F9` | Text |
| `foreground-secondary` | `#475569` | `#A3B1C6` | Supporting text |
| `border` | `#D5DDE8` | `#2A3852` | Dividers and card edges |
| `control-border` | `#75839A` | `#66768F` | Inputs, checkboxes |
| `primary` / on it | `#2563EB` / `#FFFFFF` | `#2F6BF0` / `#FFFFFF` | The one main action, selection |
| `link`, focus ring | `#1D4ED8` | `#7FB0FF` | Links, 2 px focus ring with 2 px offset |
| `success` | `#047857` | `#4ADE9B` | Finished, healthy |
| `warning` | `#9A4A05` | `#FBBF4A` | Needs attention |
| `danger` | `#B91C1C` | `#FF8A8A` | Failed, destructive |
| `bar-here` | `#0F766E` | `#14A394` | Data bar: already on this PC |
| `bar-download` | `#D97706` | `#FBBF4A` | Data bar: to download |
| `bar-kept` | `#4F9C94` | `#0F766A` | Data bar: kept versions, a quieter tone of *already on this PC* |
| `bar-other` | `#6B7A90` | `#7D8CA3` | Data bar: anything else |

Status is always icon + word + colour. Bar segments are separated by a 2 px gap and labelled below in the same order.

## Type

System UI font (Segoe UI Variable on Windows); numbers in columns, speeds and sizes use tabular figures.

| Role | Size / line / weight |
| --- | --- |
| Page title | 24 / 32 / 600 |
| Section title | 16 / 24 / 600 |
| Item name | 15 / 22 / 600 |
| Part of a dialog | 14 / 21 / 600 |
| Body | 14 / 21 / 400 |
| Supporting | 13 / 19 / 400 |
| Badge, column header | 12 / 16 / 500 |

Nothing below 12. Sentence case everywhere. Text scale setting multiplies all of it by 1.0, 1.15 or 1.3; layouts must survive 1.3.

## Space, shape, motion

- 4 px grid: 4, 8, 12, 16, 24, 32, 48. Page padding 24 (32 from 1200 px). Content column at most 960 px, centred from there on.
- Radius 6 for controls, 10 for cards and dialogs. Shadow only on `raised`.
- Controls 32 px high, main actions 36 px, list rows at least 64 px, 8 px between targets.
- Motion 150 ms for state changes, 200 ms for entering, 120 ms for leaving, ease-out. Nothing moves when *Reduce motion* is on. Progress bars never jump backwards.

## Structure

- Window 1120 × 760 by default, 860 × 560 at least. Custom title bar with the app name.
- Sidebar 208 px: **Library, Friends & groups, Transfers, Settings**, each icon + label. Transfers shows a count while something runs. Selection is a filled row plus weight, not colour alone.
- Page: title row (title, short status line, at most one primary button), then content. Detail pages start with a back button that restores scroll position.
- Item detail tabs: **Overview, Versions, Profiles, Files**.
- Short decisions use a dialog, multi-step creation uses a dialog with steps. Never stack dialogs. Escape cancels, Enter confirms the primary action unless it is destructive. A main button that cannot be pressed yet has the reason next to it, as a short phrase.
- Notices have an icon and a border: warning or danger where something needs a decision or failed, the neutral `border` where it is only information.

## Versions

- A version row is: title (or *Unknown version*, in secondary colour), labelled date, status badge, who has it, availability, size to keep, size to download.
- Titles and dates come from `VersionLabel` and `DateLabel`; screens never format their own. *Newer* and *Previous* appear only when `VersionStatus` says so. An uncertain date carries its confidence ("estimate") in words.
- **Direction is explicit** wherever two versions meet: current version on the left, arrow, chosen version on the right, each with name and date, and a sentence such as "Your folder will change from *V1.4.1* to *December Update*." Going back is called "Go back to", not "Update".
- When somebody has something different, offer both directions with equal weight: *Share my version* and *Receive this version*. Do not preselect the newer one.
- Conflicting version numbers or dates show as a quiet notice with "Choose which is right"; they never block an update.

## Profiles and add-ons

- The Profiles tab lists *Original files* first, then the user's profiles, as a single choice. The active one is marked. Choosing another opens the normal preview ("Switch to *HD textures*"), which says how little has to be written.
- A profile shows its add-ons as rows with a switch, in order, with "used instead of …" where two change the same file. Changing a switch on the active profile shows one *Apply changes* button; nothing changes on disk before that.
- An add-on that does not fit the installed version has its switch off and disabled, with the reason and what to do in one sentence. One that touches protected files says so and offers only *Remove*.
- After an update, a notice names add-ons that were switched off, with *Review*.

## States every screen needs

1. **Empty**: one sentence about what will be here, one button to get there.
2. **Loading**: keep the layout, use skeleton rows, only after 200 ms.
3. **Error**: next to its cause: title, advice, *Try again* when it can help, *Details* for the technical text. Errors stay until dismissed; only confirmations may be toasts.
4. **Busy**: name the step, percentage, speed, time left, and what pausing or cancelling does ("Cancelling puts everything back").
5. **Offline**: sharing pages say that everything local still works and offer an offline patch.

## Words

| Say | Not |
| --- | --- |
| Folder, item | Collection, repository |
| Version, version information | Build, manifest |
| Update, Receive this version | Sync, delta |
| Friend, device | Peer, node |
| Check files | Verify integrity |
| Keep previous versions | Retention policy |
| Free up space | Garbage collection |
| Already on this PC / To download | Reused chunks / payload |
| Add-on | Package, overlay |
| Patch | Delta file |

Buttons are verbs that say what happens: "Receive this version", "Keep my files", not "OK" or "Yes". Numbers are honest: if an update needs almost the full size, say so.

## Keyboard and accessibility

Every action works from the keyboard in visual order with a visible focus ring. Lists use arrow keys, Enter opens. `Ctrl+N` adds a folder, `Ctrl+O` opens a patch, `Ctrl+1…4` switches pages, `Ctrl+F` searches the library, `Alt+Left` goes back. Icon-only buttons have a label and tooltip. Roles, names and values are exposed through AccessKit; finished and failed jobs are announced politely.

## Before calling a screen done

- [ ] Both themes, at 860 × 560 and 1440 × 900, and at text scale 1.3, looked at in a screenshot
- [ ] Empty, loading, error and busy states exist
- [ ] Keyboard only: reachable, visible focus, Escape works
- [ ] Long names, "Unknown version", 0 bytes and 1 TB all look right
- [ ] No literal colours, no text below 12, no jargon, no emoji as icons
