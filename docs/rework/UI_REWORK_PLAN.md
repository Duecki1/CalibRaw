# UI and UX rework plan

Status: proposal, nothing implemented. Written 2026-11-29 against commit
`f9899ab9` (workspace version 1.5.1).

The rework has four aims:

1. People understand what a control does without hovering or guessing, on a
   desktop and on a phone.
2. The photo gets the space, and the panels show more controls in less room.
3. One visual language: a clear order of importance, the accent colour used
   for one purpose, readable contrast in all six themes.
4. Three layouts built from the same components: **Modern** (the desktop
   default), **Compact** (dense desktop) and **Portrait** (phones).

This is a presentation rework. No part changes edits, sidecars, presets,
settings files or render output, and serialized names stay (`UiDensity`
keeps `comfortable` and `compact`). Each part in section 10 is its own change
and says what behaviour it changes. AGENTS.md still applies: one concern per
change, no mixed formatting, moves and numerical changes.

## 1. Where the UI stands

Measured on the review captures of 2026-11-28
(`~/calibraw-baselines/2026-11-28-d413c596a-egui036-after`), the real-app
captures in `docs/images/demos/` and
`fastlane/metadata/android/en-US/images/phoneScreenshots/`, the GitHub issues
and the code.

| Area | Finding |
|---|---|
| Slider rows | A desktop slider takes 83 px in Comfortable density: label and boxed value, then the track (Moduwu `SliderMetrics::new`: 32 + 4 + 28 + 7 px plus item spacing). Compact takes 48 px. Six sliders fit in the panel at 1280×800. Phones use one-row sliders with a boxed value. |
| Panel overhead | On desktop the panel header, the All/R/G/B/L chips and the histogram take about 210 of the panel's 740 px before the first control, in every tool, Export, Presets and Remove included. The histogram is open by default on desktop (`performance_settings.rs:409`). |
| Nesting | Header card, histogram block, section card, scroll area: four frames before the first slider. Every group of controls sits in a bordered card. |
| Order of importance | Export… is a plain egui button (`moduwu_design::full_width_button`, `ui/sidebar/export.rs`). The tool rail fills the active tool, the sidebar toggle and the filmstrip toggle with the same accent. The logo sits centred in the toolbar and looks like a slider handle next to the zoom slider. The zoom readout uses a monospace font. |
| Help only in tooltips | Shadow and highlight clipping (`ui/sidebar/histogram.rs:14-19`), draw straighten line, auto straighten, auto and guided perspective (`ui/sidebar/crop.rs:98-166`) are icons explained only by tooltips. Touch screens have no hover, so on Android they are unexplained. Holding the photo to compare is not discoverable (#201). |
| Names | The rail says Mask, the panel title says Masking, which is also the name of a sharpening slider (`ui/sidebar/develop.rs:691`). The rail says Remove, the panel says Inpaint, and Remove is one of its three tools. Sub-mask and Component name the same thing (`ui/sidebar/masks/menus.rs`). Brush Size reads 0.055 next to Feather and Opacity in percent. |
| Contrast | Slider tracks without a gradient (Straighten, Vertical) and the unfilled part of plain tracks almost disappear against the card. Porcelain's selected chip and its R/G/B labels have low contrast. Rail labels are 10 pt grey (`ui/sidebar/navigation.rs:308`). |
| Portrait | Two stacked bottom rows: seven tools, then the Edit categories or mask kinds (`ui/sidebar/navigation/mobile.rs`), plus a histogram row when its overlay is on. The tool sheet shows four or five sliders. Edits save automatically every 900 ms (`SIDECAR_AUTOSAVE_INTERVAL`), yet Save takes a toolbar slot. |
| Library | Open Folder… is in the toolbar and the empty state, a folder-plus icon in the Folders header. The empty-state text is justified. On Android every thumbnail always shows a selection box. |
| Settings | A message meant for developers shows to users (`CALIBRAW_DISCORD_APPLICATION_ID is not configured`). Settings is a tab next to Library and Develop. |
| User reports | Tighter spacing and calmer switches (#200), active filmstrip thumbnail hard to see (#160, #212), mask overlay always blue (#212), file name in the toolbar (#189), compare on Android (#201), Open Folder position (#75). |
| Review harness | `gpu_ui_review` captures 6 themes × 3 sizes × 11 states, all with `PlatformCaps::DESKTOP` (`app/ui_review_tests.rs:249`). Its "portrait" captures are a narrow desktop window, not the phone layout. No state has several masks, a populated library or a long translation. |
| Translations | 2,217 keys in each of 16 locale files. Every renamed or new label needs its translations in the same change. |
| Earlier plan | `docs/rework/PLAN.md` proposes stable widget IDs (Part 2), commands (Part 3) and a Settings screen (Part 8). Customisable shortcuts have landed (`app/shortcuts.rs`); stable IDs and the Settings screen have not. Moduwu's `Slider` still scopes its ID by label (`slider.rs:272`) and cards by title (`ui/sidebar/adjustment_cards.rs:620`). |

Not verified: I did not run the app on a phone or watch anyone use it. The
findings come from screenshots, code and issues.

## 2. What we borrow, and from whom

Projects chosen because reviewers, awards or research single out their ease of
use or design. Sources are listed at the end.

| Project | What is praised | What CalibRaw takes | What it avoids |
|---|---|---|---|
| Darkroom (Apple Design Award 2020) | Apple calls its editing interface "a master class in elegant simplicity". Photo on top, tools below, custom controls that feel fluid. | Portrait: the photo above, one tool's controls below, nothing stacked between. | — |
| Snapseed | Reviewers call it "a breeze to use". Swipe up or down on the photo to pick a setting, left or right to change it; the picker shows only while the finger is down; each tool's illustration shows the gesture. | Gestures get a visible equivalent and are shown, not left to be discovered. Adjusting a slider by dragging on the photo is a later option (part 11). | Gestures with no visible control. |
| Lightroom mobile, 2023 editor | Cut the options on screen from 15 to 5 by grouping tools and moving rare ones to a ⋯ menu. Hold the photo to compare, double-tap a slider thumb to reset. Users criticised two or three stacked menu bars. Shipped first as an opt-in "New editor". | Five tools in one bottom row, rare actions in ⋯, never two stacked tab rows. Hold to compare stays and gets a button. | Stacked bars. |
| Lightroom Classic and Lightroom desktop | Solo mode (opening a panel closes the others), a Comfortable/Compact spacing setting for the Edit panel, panel on/off switches, clipping warnings in the histogram corners. | The Modern/Compact pair; single-open sections (already a setting, #158); clipping toggles in the histogram's corners. | — |
| Capture One | Tool tabs with an "Icons only (compact)" mode, saved workspaces, advice not to overcrowd one tool tab. Version 22 moved to larger icons for ease of access and kept a legacy workspace. | Compact rail shows icons only, Modern shows labels; each tool's panel stays short. | Free docking of every tool, which is a lot to build and to test. |
| Apple Photos | One slider per group (Light, Color) with Auto; finer sliders behind a disclosure triangle. | Progressive disclosure: Light open by default, the other sections closed, advanced controls behind "Custom". | — |
| Photomator | App Store editors say it "hits the sweet spot" between power and ease. | Neutral dark chrome so the photo carries the colour. | — |
| Blender 2.80 | The interface overhaul made defaults conventional (left-click select, workspaces as tabs) and is credited with making Blender approachable. Experienced users pushed back on some changes. | Change defaults toward convention and keep an escape hatch for heavy users: Compact, unchanged shortcuts. | — |
| Figma UI3 | Figma started with floating panels and reversed them after feedback, because they hindered people who spend hours a day in the tool. | Ship each part in a pre-release, ask for feedback, be ready to revert. Docked panels on desktop. | Floating panels over the photo on desktop. |
| Nielsen Norman Group research | Icons need text labels; tooltips work only with a mouse; labels shown only on hover make icons harder to use. | Visible labels on icon tools in Modern and Portrait. | Explanations only in tooltips. |
| Material Design 3 | Layout by window size class rather than device; standard (non-modal) bottom sheets for tools used alongside the content; side sheets in landscape. | The Portrait tool sheet is a standard sheet with stops; a phone held sideways gets a side sheet. | Modal sheets for tool panels. |

## 3. Principles

1. **The photo first.** Chrome is neutral and quiet. Colour comes from the
   photo.
2. **One meaning per look.** Accent fill marks the current selection; the
   accent button is the one primary action on screen. Nothing else uses the
   accent.
3. **Say it on screen.** An icon tool shows a short label in Modern and
   Portrait. Tooltips add detail and shortcuts; they are never the only way to
   learn what a control does.
4. **Show state.** A section with edits shows a dot, reset appears only where
   there is something to reset, and the save state is always visible.
5. **One way to do a thing, in one place.** Opening a folder, exporting and
   comparing each have one entry point per layout, always in the same place.
6. **One set of components, three layouts.** Modern, Compact and Portrait
   arrange the same components and commands; they are not three interfaces.
7. **No paragraphs in panels.** The current rule stays: no explanatory text or
   hint lines in panels and tool rows. A one- or two-word label is not an
   explanation.

## 4. The three layouts

`DevelopArrangement` (`ui/layout.rs`) already separates Docked (landscape
desktop windows and tablets) from Overlay (portrait screens and phones held
sideways), and `UiDensity` (`appearance.rs`) chooses Comfortable or Compact.
The rework names the three combinations and gives each its own spec.

| | Modern | Compact | Portrait |
|---|---|---|---|
| Where | Docked with `UiDensity::Comfortable`; the default on desktop and on tablets held sideways | Docked with `UiDensity::Compact`; chosen in Settings | Overlay on phones; a phone held sideways puts the same controls in a side sheet |
| For | Most people, and every first run | Small laptop screens, people used to Lightroom Classic or Capture One (#200) | Phones |
| Settings label | "Modern" (serialized `comfortable`) | "Compact" (serialized `compact`) | not a setting |
| Top bar | 44 px | 36 px | 48 dp |
| Tool rail | 64 px; 20 px icon and 11 pt label, always shown | 40 px; icon only, tooltip with name and shortcut | One bottom row of five tools with icon and label, 64 dp |
| Panel width | 320 px default | 280 px default | full-width sheet |
| Slider row | Two lines (label and value, then track); 44 px | One line (label, track, value); 24 px | One line; 48 dp |
| Section header | 36 px | 26 px | 48 dp |
| Histogram | Edit and Masks only; 88 px; can be collapsed | Edit and Masks only; 56 px | Off by default; when on, it floats in the photo's corner |
| Filmstrip | 84 px thumbnails | 60 px | none |
| Body / caption text | 13 / 11 pt | 12 / 11 pt | 15 / 12 sp |

The numbers are starting values to tune against the captures. Modern fits
about twice as many sliders as today's Comfortable (44 against 83 px per row),
Compact about three times (24 px). Touch tablets held sideways get Modern with
touch control heights (`Metrics::touch_layout`), as today. iOS uses the same
egui code, so it gets Portrait from the same changes; no iOS-specific work is
planned.

### Modern

```text
+--------------------------------------------------------------------------------------------------+
| [Library|Develop]  DSC08062.ARW  f/5.6 1/125s ISO100  Undo Redo  Compare  Fit v  [Export] (gear) |
+------------------------------------------------------------+---------------------------+---------+
|                                                            | Edit                   ...|   [=]   |
|                                                            | +-----------------------+ |  Edit   |
|                                                            | | __/\_/\___        ^ ^ | |         |
|                                                            | +-----------------------+ |   (o)   |
|                                                            | Profile    Adobe Color v  | Presets |
|                                                            | ------------------------- |         |
|                                                            | v Light  *      (on)  R   |   [#]   |
|                                                            |   Exposure        +0.35   |  Crop   |
|                            photo                           |   ---------o----------    |         |
|                                                            |   Contrast            0   |   [:]   |
|                                                            |   ---------o----------    | Masks   |
|                                                            |   Highlights        -12   |         |
|                                                            |   ------o-------------    |   (+)   |
|                                                            |   Shadows           +20   | Retouch |
|                                                            |   -----------o--------    |         |
|                                                            |   ...                     |         |
|                                                            | ------------------------- |         |
|                                                            | > Tone curve              |         |
|                                                            | > Color  *                |         |
| ---------------------------------------------------------- | > Detail                  |         |
| [img] [img] [IMG] [img] [img] [img]    filmstrip           | > Effects                 |         |
+------------------------------------------------------------+---------------------------+---------+
```

Key: `*` the section has edits, `(on)` the section switch, `R` reset (shown
only when the section has edits), `...` the panel's menu, `^ ^` the shadow and
highlight clipping toggles, `(gear)` Settings.

- **Top bar:** Library | Develop; the file name and capture summary, which
  open Info when clicked (#189); Undo, Redo, Compare, zoom; rating and flags
  when the window is wide enough, otherwise in the photo's menu; Export as the
  screen's one primary button; Settings. Save becomes a status indicator
  ("Saved", "Saving…") that still saves when clicked, because edits already
  save automatically.
- **Rail:** editing tools only: Edit, Presets, Crop, Masks, Retouch. Export
  moves to the top bar, since it is an action rather than a way of editing.
  Info becomes a popover. The sidebar and filmstrip toggles leave the rail and
  become neutral toggles at the top bar's right edge and the filmstrip's edge.
  They are never filled with the accent.
- **Panel:** title and ⋯ (Copy edits, Paste edits, Reset all, Show
  histogram). The histogram appears only in Edit and Masks. Sections are flat,
  separated by a line, not boxed.
- **Filmstrip:** the active photo gets a 2 px accent border, and hovering a
  photo shows its full name, horizontally (#160, #189, #212).

### Compact

```text
+--------------------------------------------------------------------------------------------------+
| [Lib|Dev] DSC08062.ARW f/5.6 1/125s ISO100  Undo Redo Compare Fit v [Export] (gear)              |
+--------------------------------------------------------------+-----------------------------+-----+
|                                                              | Edit                     ...| [=] |
|                                                              | | _/\_/\__ histogram  ^ ^ | | (o) |
|                                                              | Profile      Adobe Color v  | [#] |
|                                                              | v Light  *          (on) R  | [:] |
|                                                              |  Exposure   ---o----  +0.35 | (+) |
|                                                              |  Contrast   ----o---      0 |     |
|                                                              |  Highlights --o-----    -12 |     |
|                                                              |  Shadows    -----o--    +20 |     |
|                                                              |  Whites     ----o---      0 |     |
|                             photo                            |  Blacks     ----o---      0 |     |
|                                                              | > Tone curve                |     |
|                                                              | v Color  *           (on) R |     |
|                                                              |  White bal.  As shot v  (/) |     |
|                                                              |  Temp       ----o---   5600 |     |
|                                                              |  Tint       ----o---      0 |     |
|                                                              |  Vibrance   -----o--    +10 |     |
|                                                              |  Saturation ----o---      0 |     |
|                                                              | > Detail                    |     |
|                                                              | > Effects                   |     |
| [i][i][I][i][i][i][i][i]  filmstrip                          | > Color mixer               |     |
+--------------------------------------------------------------+-----------------------------+-----+
```

The same structure with one-line sliders, smaller padding, an icon-only rail
and the histogram as a short strip.

### Portrait

```text
+------------------------------------+
| <-   Undo  Redo   [Export]   ...   |
+------------------------------------+
|                                    |
|                                    |
|                                    |
|                                    |
|              photo                 |
|                                    |
|                                    |
|                                    |
| (Compare)                          |
+------------------------------------+
|               ====                 |
| [Light] Color  Curve  Detail  Eff> |
| Exposure   ------o-----   +0.35    |
| Contrast   -----o------       0    |
| Highlights ---o--------     -12    |
| Shadows    -------o----     +20    |
| Whites     -----o------       0    |
+------------------------------------+
|  [=]   (o)    [#]    [:]    (+)    |
| Edit Presets  Crop  Masks Retouch  |
+------------------------------------+
```

- **Top:** Back, Undo, Redo, Export (primary), ⋯. The menu holds Info (file
  name and capture summary), Copy and Paste edits, Reset all, Show histogram,
  the save state and Settings. A failed save still raises its error dialog.
- **Photo:** a Compare button sits in the photo's lower left corner, and
  holding the photo still compares (#201). Instructions such as "Drag from the
  center to create a radial gradient" stay as a status chip at the top of the
  photo.
- **Sheet:** a standard bottom sheet with three stops: collapsed (only the
  context row), half (the default) and tall (the photo keeps at least 160 pt,
  as `MIN_PHOTO_HEIGHT` does today). The context row holds the current tool's
  choices: Edit categories, masks, crop ratios or retouch tools. It replaces
  today's second bottom row.
- **Navigation:** one row with Edit, Presets, Crop, Masks and Retouch, each
  with a label.
- **Sliders:** one line. Tapping the value types a number, and moving the
  finger up or down while dragging makes it finer (#109), as today. While a
  slider is dragged its value is drawn above the finger, which covers the
  value field.
- **Histogram:** off by default, as today. When it is on it floats in the
  photo's top right corner, so it never takes sheet space.
- **Phone held sideways:** the same five tools in a labelled rail on the right
  and the sheet as a side sheet, with the context row at its top.

## 5. Visual language

The tokens live in Moduwu, and every preset defines every role (Moduwu's
AGENTS.md).

| Token | Rule |
|---|---|
| Surfaces | Three: the canvas around the photo (`PreviewBackdrop`, unchanged), the panel (sidebar, sheet, top bar) and raised (menus, popovers, dialogs, the histogram's background). |
| Dividers | A 1 px line between sections replaces card borders. Cards remain only for things you select (mask rows, presets, thumbnails) and for dialogs. |
| Accent | Selection fill (rail item, segmented choice, chip), the primary button and the filled part of a slider. A switch that is on uses the strong neutral colour, as #200 asked; icons are never accent-coloured. |
| Text | Strong, normal and weak. Anything people need to read (rail labels, values) is at least 4.5:1 against its background; 3:1 only for disabled text. |
| Non-text contrast | Slider tracks, switch outlines and dividers at least 3:1 against the panel (WCAG 2.2, 1.4.11). This fixes the invisible tracks. |
| Status colours | Orange only for warnings that need action, red for destructive actions and clipping. Never for hints. |
| Type | One typeface, tabular figures for values (the zoom readout loses its monospace font). Sizes 11 caption, 13 body, 15 section title, 17 panel title. Sentence case. |
| Spacing | 4 px grid. Panel padding 12 px in Modern, 8 px in Compact, 16 dp in Portrait. |
| Radius | 6 px controls, 8 px list items, 12 px sheets and dialogs. |
| Icons | Phosphor regular, as today: 20 px in rails, 16 px in rows. Every rail and tool-row icon has a label in Modern and Portrait. |
| Motion | Sections and sheet stops animate in 150 ms. Nothing animates during a slider drag. |
| Themes | All six stay with their serialized names. Each is checked against these roles; Porcelain needs a darker accent wherever text sits on it. |

## 6. Shared components

**Slider row.** The value is plain text in tabular figures, right-aligned, and
becomes a field when clicked or tapped (Moduwu's value entry). The track is
always visible. A slider centred on zero fills from the centre and shows a
centre mark; others fill from the left; temperature, tint and hue keep their
gradients. Double-clicking the label or thumb resets, as today. Units appear
where the number alone is unclear: K, °, %. In one-line layouts the label
column is as wide as the section's longest label, up to 45% of the row; a
longer label, as in some translations, falls back to the two-line row instead
of being cut off, since a dragged control cannot have a tooltip.

**Section.** The header has a disclosure arrow, the title, a dot when the
section has edits, then a small neutral switch, reset only when there are
edits, and the section's menu. The content has no frame. Single-open
sections stay a setting, and the card order (`DevelopCardOrder`) does not
change.

**Panel header.** The title and ⋯. The sun, moon and histogram icons leave the
header.

**Histogram.** Shown in Edit and Masks only. The shadow and highlight clipping
toggles sit in its top left and top right corners, where Lightroom users
expect them. The channel choice (RGB, R, G, B, Luminance) becomes a small menu
in its corner instead of a row of chips. Clicking its title collapses it, and
`develop_histogram_open` remembers that.

**Buttons.** Primary (accent, one per screen), secondary (outlined), ghost
(icons in toolbars) and destructive. Mode and tool rows use an icon with a
text label: Auto, Guided and Draw line in Crop; Add, Subtract and Intersect in
Masks.

**Rail item.** A 20 px icon above an 11 pt label in Modern, icon only in
Compact. Selected: an accent tint behind the icon, and the icon and label in
the accent colour. Hover: a neutral tint.

**Bottom sheet.** A handle, three stops, the context row, and scrolling
content that respects `slider_scroll_locked`.

**Status chip.** A small pill over the photo for instructions such as setting
a clone source. Status lines are allowed by the UI rules; the orange text in
Retouch moves here.

## 7. Screens

### Edit

- The camera profile card becomes a compact row at the top of the panel,
  with its menu and actions on one line where they fit.
- Sections keep today's default order and which ones start open.
- In Portrait, the categories (Light, Color, Curve, Detail, Effects…) are the
  context row and one is shown at a time, as today.

### Masks

```text
+-----------------------------------+
| Masks                       ...   |
| [ + New mask ]       Overlay (on) |
| +------------------------------+  |
| | [sky] Sky          (eye)  ... | |
| |   + Sky (AI)           (eye)  | |
| |   - Brush              (eye)  | |
| |   [Add] [Subtract] [Intersect]| |
| +------------------------------+  |
| | [fg] Foreground light  (eye)  | |
| +------------------------------+  |
| --------------------------------  |
| Brush                 Invert [ ]  |
|   Size  (% of photo)       5.5 %  |
|   ---o------------------------    |
|   Feather                  50 %   |
|   -----------o----------------    |
| --------------------------------  |
| v Light                    (on) R |
|   Exposure              +0.35     |
|   ------------o---------------    |
+-----------------------------------+
```

- The vertical mask strip between the photo and the panel goes away. The list
  of masks sits at the top of the Masks panel, and its column goes back to the
  photo.
- Each mask row shows the mask over a small copy of the photo instead of a
  black square, its full name (double-click to rename), an overlay toggle and
  its menu (duplicate, invert, copy, delete).
- The selected mask lists its components with their operation (`+` add, `−`
  subtract, `∩` intersect) and kind. Add, Subtract and Intersect are labelled
  buttons that open the kind picker for that operation.
- Below the list come the selected component's settings, then the mask's
  adjustments as sections, as in Edit.
- One term: **component**, matching `MaskComponent` in the code. "Sub-mask"
  leaves the interface.
- The overlay colour becomes a preference (red, green, blue, yellow, white) in
  the Masks menu and Settings (#212). A colour per mask would be a sidecar
  field and is part 11.

The kind picker groups by purpose under short headings instead of by tile
size:

```text
+--------------------------------------------------+
| New mask                                   (x)   |
| Select                                           |
|  [Subject] [Background] [Sky] [People] [Object]  |
| Draw                                             |
|  [Brush] [Linear] [Radial] [Path] [Fullscreen]   |
| Range                                            |
|  [Color] [Luminance] [Depth]                     |
+--------------------------------------------------+
```

In Portrait the masks are chips in the context row, and the selected mask's
components and operations come first in the sheet:

```text
+------------------------------------+
|               ====                 |
| [+ New] [Sky*] [Train] [Road]   >  |
| Sky              (eye) (color) ... |
|  + Sky              AI     (eye)   |
|  - Brush                   (eye)   |
|  [ Add ]  [ Subtract ] [Intersect] |
| ---------------------------------- |
| [Light] Color  Curve  Detail  Eff> |
| Exposure   ------o-----   +0.35    |
+------------------------------------+
|  [=]   (o)    [#]    [:]    (+)    |
| Edit Presets  Crop  Masks Retouch  |
+------------------------------------+
```

### Crop

- Aspect ratio chips stay; the orientation switch gets a label.
- Rotate and Flip keep their icon buttons, which are conventional, under the
  labels Rotate and Flip.
- Straighten gets the labelled buttons Auto and Draw line; Transform gets Auto
  and Guided. The longer explanations in `crop.rs` stay as desktop tooltips.

### Retouch (today "Remove")

- The rail and the panel title both say Retouch. The tools are a segmented
  Remove | Clone | Heal. Retouch also fits the Retouch tab on the roadmap.
- The orange "Choose a source with Set source on canvas" becomes a status chip
  on the photo.
- Size is shown in percent (0.055 shows as 5.5 %). The stored value and the
  brush do not change.

### Export

- Export… is a primary button pinned to the bottom of the panel. The top
  bar's Export opens this panel; while the panel is open, the top bar button
  shows as selected, so the screen still has one primary button. On Android
  the replay and share buttons keep their places beside Export….
- Quality becomes Small | Default | Max | Custom, and the quality slider shows
  only for Custom. Today the three buttons and the slider set the same value.
- The other groups become sections; only File starts open.

### Presets

- Groups become sections and presets stay rows.
- New preset appears once, in the panel menu, plus "New preset in this group"
  in each group's menu, instead of a button under every group.
- Previewing a preset by hovering or tapping is part 11.

### Info

Opens as a popover from the capture summary on desktop and from ⋯ in
Portrait. Its contents (`ui/sidebar/info.rs`) do not change.

### Library

```text
+---------------------------------------------------------------------------------------------------+
| [Library|Develop]                                                                        (gear)   |
+----------------------------+----------------------------------------------------------------------+
| Folders    [+ Add folder]  | Morioka  (412)      [Search filenames...]   Size v  Sort & filter v  |
| v Japan 2026               | +--------+ +--------+ +--------+ +--------+ +--------+               |
|    Tokyo                   | |        | |        | |        | |        | |        |               |
|  > Sendai                  | |  ****  | |        | |   [x]  | | edited | |        |               |
|    Morioka                 | +--------+ +--------+ +--------+ +--------+ +--------+               |
|                            | +--------+ +--------+ +--------+ +--------+ +--------+               |
|                            | |        | |        | |        | |        | |        |               |
|                            | +--------+ +--------+ +--------+ +--------+ +--------+               |
|                            |                                                                      |
+----------------------------+----------------------------------------------------------------------+
```

- The Folders header gets a labelled Add folder button (#75). The toolbar's
  Open Folder… disappears once a folder is open; the empty state keeps its
  primary button.
- The filename search moves from the top bar into the grid header, next to
  Size and Sort & filter. Refresh moves into the header's menu.
- Selection boxes show on hover and in selection mode, not on every
  thumbnail.
- The empty state has a title, one line and a primary Open folder button. The
  text is never justified.
- Android: selection boxes show only in selection mode, which a long press or
  the header's Select action starts. The + button becomes a labelled Import
  button.

### Settings

PLAN.md Part 8 covers the structure (categories on the left, a page on the
right; on Android a list that opens pages). This plan adds:

- Settings opens from the gear in the top bar (desktop) or from ⋯ (Portrait,
  Library header) and leaves the tab bar.
- Appearance holds Layout (Modern or Compact), Design and Preview background.
- The Discord row is hidden in builds without an application ID.

If Part 8 has not landed when this plan gets to Settings, the two are built
together.

## 8. Names and units

| Today | After | Where |
|---|---|---|
| Mask (rail), Masking (panel) | Masks | Rail, panel title, Portrait navigation |
| Remove (rail), Inpaint (panel) | Retouch; its tools stay Remove, Clone, Heal | Rail, panel title, tips |
| Sub-mask, Component | Component | Masks panel, menus, dialogs |
| Comfortable | Modern (serialized `comfortable` stays) | Settings |
| Brush Size 0.055 | 5.5 % | Retouch, mask brushes |
| Small / Default / Max | Small / Default / Max / Custom | Export |

Every change in this table carries translations for all 16 locales in the same
change.

## 9. Rule changes

These need your approval. Once approved they go into AGENTS.md (UI) and
DEVELOPMENT.md (UI conventions) in Part 0.

1. Replace "Help goes in a tooltip, and only when a control is not
   self-explanatory" with: no paragraphs or hint lines in panels; icon tools
   in Modern and Portrait show a one- or two-word label; tooltips add detail
   and shortcuts but never carry the only explanation, because touch screens
   cannot show them. The rule that dragged controls get no tooltip stays.
2. The accent is used for selection, the primary action and slider fill, and
   nothing else. One primary button per screen.
3. Panels use flat sections. Cards are for things you select and for dialogs.
4. Every view is checked in Modern, Compact and Portrait (phone) captures.
5. The rail, the panel title, menus and tips use the same name for a tool.
   The names are listed in section 8.

## 10. Parts

Each part is one change, or a few, and lists what it changes. "Appearance
only" means features, interactions, numerical output and persisted formats are
unchanged; the screenshot baselines change.

### Part 0: groundwork

No visible change. Small to medium.

1. Strongly recommended first: PLAN.md Part 2 (stable widget IDs). This plan
   renames labels and moves sections; while IDs come from translated labels,
   each rename moves or collides IDs.
2. Extend `gpu_ui_review` with phone captures that use mobile `PlatformCaps`
   at 412×915, and with a state that has three masks with several components.
   Add a populated library and a German-language run if the harness can do
   them with what it already generates; otherwise check those by hand. This
   extends the existing harness and adds no new one.
3. Record a baseline before anything changes:
   `cargo xtask baseline-run ui-rework-before`.
4. Write the approved rule changes (section 9) into AGENTS.md and
   DEVELOPMENT.md.

### Part 1: visual tokens

Appearance only. Medium. Moduwu first, then CalibRaw's pinned `rev`.

- Surface and divider roles; contrast fixes for tracks, weak text and
  Porcelain; switches that are on use the strong neutral; the type scale; radii.
- CalibRaw: the zoom readout drops its monospace font; the logo leaves the
  centre of the toolbar (the window title and app icon still carry it).

### Part 2: slider rows

Appearance only; value entry, reset, keyboard, touch precision and scroll
locking keep working. Medium. Mostly Moduwu `Slider`.

- Plain value text that becomes a field on click.
- Layout chosen from density and input: two lines in Modern, one line in
  Compact and Portrait (today one line only in compact portrait).
- Label column per section, falling back to two lines; centre fill and centre
  mark for sliders centred on zero; value above the finger while dragging on
  touch.
- CalibRaw: units for brush size and feather.

### Part 3: panel structure

Behaviour change: the histogram leaves Export, Presets, Crop and Retouch, and
its controls move into it. Medium to large, but mostly through shared helpers.

- `section_card` becomes a flat section; the section header gains the edit
  dot, reset only when edited and the small switch.
- Panel header: title and ⋯ only.
- Histogram: Edit and Masks only, clipping toggles in its corners, a channel
  menu instead of the chip row.

### Part 4: desktop shell (Modern and Compact)

Behaviour change: Settings, Export and Info open from new places; shortcuts do
not change. Large. Depends on Part 3. PLAN.md Part 3 (commands) makes this
easier but is not required.

- Top bar as in section 4; Settings becomes the gear; file name and capture
  summary; Info popover; Export as the primary button; save status.
- Rail with editing tools only, labels in Modern, the new selection style;
  panel toggles out of the rail.
- Filmstrip: active border and horizontal name on hover.
- Settings shows Layout: Modern | Compact.

### Part 5: Portrait shell

Behaviour change: one navigation row, categories in the context row, Export in
the top bar, a Compare button, sheet stops, the histogram only as an overlay.
Large. Can be built before or after Part 4.

- `show_develop_navigation_labels` goes away and labels are always shown, if
  you agree (section 12). Settings files that still contain it load as
  before, because serde ignores unknown fields; no migration is needed.
- Phones held sideways get the side sheet.

### Part 6: masks

Behaviour change: the mask list moves into the panel; labelled operations; the
kind picker grouped by purpose; one term; an overlay colour preference. Large.

- Keep every menu's close behaviour, the rename and delete dialogs, the mask
  clipboards, undo and the mask tips (DEVELOPMENT.md, UI conventions).
- The overlay colour is a preference and does not touch sidecars.

### Part 7: tool panels

Behaviour change: Crop's labelled buttons, Retouch's name and status chip,
Export's quality choice, one New preset entry. Medium.

### Part 8: Library

Behaviour change: where folders are opened, search in the grid header,
selection boxes on hover or in selection mode, the Android Import button.
Medium.

### Part 9: Settings

With PLAN.md Part 8. Behaviour change: Settings opens from the gear and ⋯;
pages; the Discord row hidden when unavailable. Medium to large.

### Part 10: tips, screenshots and documentation

Small to medium, but the recordings take time.

- Re-record the tip clips whose interface changed (masks tab, object, path,
  colour range, luminance range, depth range, remove) with `demorec`, which
  takes over the mouse and screen for about a minute per clip.
- Replace `docs/images/demos/`, the fastlane phone screenshots and the README
  images.
- Release notes with before and after captures of each layout.

### Part 11: later features, each its own change

Not part of the rework; listed so they are not mixed into it.

- Preset preview: hover a preset on desktop, or tap it on touch, to see it on
  the photo before applying it.
- A search field for tools and sliders (Ctrl+K), like darktable's module
  search.
- Portrait: with a slider selected, drag sideways on the photo to change it,
  as in Snapseed, when the photo is fitted.
- Clipping toggles that light up when the photo clips.
- An overlay colour per mask (a sidecar field, so it needs a format fixture).
- Swiping between photos in Portrait.

### Order and releases

Part 0, then 1, 2 and 3 (the look and the density), then 4 and 5 (the
shells), then 6 and 7, then 8, 9 and 10. Each group ships in a pre-release
with a GitHub discussion that shows before and after captures, so feedback
arrives before the next group starts (Figma's and Lightroom's lesson). No
part changes a persisted format, so the rework does not need a major version.

## 11. Verification

- Every part: a `cargo xtask baseline-run` before and after,
  `baseline-compare`, and a look at every theme in all three layouts. The
  change lists the captures it expects to change.
- The usual checks from AGENTS.md, including `ui-lint`. When a part adds a
  shared control, `ui-lint` gets a rule that flags code bypassing it.
- Accessibility: every control keeps its role, label, value and actions;
  keyboard focus order follows the visual order; a check with a screen reader
  where AccessKit supports one.
- By hand: desktop at 1280×800, 1920×1080 and a 1.5 scale factor; an Android
  phone of 360 dp width and a larger one; an Android tablet held sideways;
  German and Japanese.
- With people: after each pre-release, a handful of people try five tasks
  without help: open a folder and a photo; brighten the shadows and compare
  with the original; mask the sky and darken it; crop to 4:5 and straighten;
  export a smaller JPEG. Note where each person hesitates.

## 12. Decisions for you

1. The rule change on visible labels (section 9, item 1). Recommended.
2. Settings: move it from the tab bar to a gear (recommended), or keep three
   tabs.
3. Export: a primary button in the top bar instead of a rail tool
   (recommended), or keep it in the rail and only restyle it.
4. Info: a popover from the capture summary (recommended), or keep it as a
   tool.
5. The name for the parts of a mask: component (recommended, matches the
   code) or sub-mask.
6. Rename Remove to Retouch (recommended).
7. Portrait navigation labels always on (recommended), or keep the setting.
8. Mockups first: clickable mockups of the three layouts, to review before
   Part 4 and to show the author of #200, who offered to help with mockups.
   Recommended.
9. The pre-release rhythm and where feedback is collected.

## 13. Not in this plan

- New editing features, effects or algorithms.
- Changes to the edit model, sidecars, presets or the default card order.
- Free docking or floating panels.
- iOS-specific layouts.
- New themes.

## 14. Risks

- Every screen changes, so every baseline churns. Capturing part by part keeps
  the diffs reviewable.
- Existing users lose the Settings tab, Export in the rail and the mask strip.
  Release notes with before and after captures help; shortcuts do not change,
  and Compact stays close to today's density for heavy users.
- Translations: each part carries its renames for 16 locales.
- The tip clips go out of date until Part 10.
- Widget IDs taken from labels move when labels change, until PLAN.md Part 2
  lands.
- Touch gestures compete: sheet stops, scrolling and slider drags. The
  existing `slider_scroll_locked` handling must keep working in every part.

## Sources

- Apple, [2020 Apple Design Award winners](https://www.apple.com/newsroom/2020/06/apple-honors-eight-developers-with-annual-apple-design-awards/) and the [Apple Design Awards story on Darkroom](https://apps.apple.com/story/id1521324925)
- Sketch, [interview with Darkroom's developers](https://sketch.com/blog/darkroom); The Sweet Setup, [best photo editing app for iPhone](https://thesweetsetup.com/apps/best-photo-editing-app-iphone/)
- TidBITS, [Snapseed displays innovative touch techniques](https://tidbits.com/2012/01/06/snapseed-displays-innovative-touch-techniques/); Tom's Guide, [Snapseed review](https://tomsguide.com/us/snapseed,review-4400.html); Laptop Mag, [Snapseed review](https://laptopmag.com/reviews/apps/snapseed-mobile)
- Adobe, [Lightroom has a new mobile interface](https://blog.adobe.com/en/publish/2023/07/26/adobe-photoshop-lightroom-has-new-mobile-interface-make-editing-even-easier-on-go); [Lightroom mobile gestures](https://helpx.adobe.com/lightroom/mobile/get-started/gesture-controls-in-lightroom-for-mobile.html); [community feedback on the new interface](https://community.adobe.com:443/t5/idea-lightroom/interface/idi-p/14176404)
- Adobe, [Lightroom Classic workspace basics](https://helpx.adobe.com/lightroom-classic/help/workspace-basics.html) (Solo mode); [Customize your Lightroom workspace](https://helpx.adobe.com/lightroom/desktop/introduction/customize-lightroom-workspace.html) (Comfortable and Compact)
- Capture One, [how to optimise your workspace](https://www.captureone.com/blog/how-to-optimise-your-workspace) and [support: user interface](https://support.captureone.com/hc/en-us/sections/360000662757-User-Interface)
- Apple, [Photos: adjust light, exposure and more](https://support.apple.com/guide/photos/pht806aea6a6)
- Digital Camera World, [Photomator review](https://www.digitalcameraworld.com/cameras/photomator-review); [App Store story on Photomator](https://apps.apple.com/us/story/id1701920365)
- Blender, [2.80 user interface release notes](https://wiki.blender.org/release_notes/2.80/ui/); BlenderNation, [left click select is now the default](https://www.blendernation.com/2018/11/28/left-click-select-is-now-the-default-in-blender/)
- Figma, [Our approach to designing UI3](https://www.figma.com/blog/our-approach-to-designing-ui3/)
- Nielsen Norman Group, [Icon usability](https://www.nngroup.com/articles/icon-usability/) and [Tooltip guidelines](https://nngroup.com/articles/tooltip-guidelines)
- Material Design, [Bottom sheets](https://material.io/components/sheets-bottom)
