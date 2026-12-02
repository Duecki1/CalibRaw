# UI and UX rework plan

Design handoff, reviewed 2026-11-29 against `3b7b15cd` (original proposal
`f9899ab9`). Sections 4–7 specify the intended Develop design. Section 12
records the decisions taken and the reviews still outstanding.
The twelve mock captures were reviewed on desktop. The mock uses a synthetic
landscape, English labels and simplified controls. Real photo geometry, input,
commands and saved edits follow the production editor.

[Modern and Compact review captures](ui-rework/desktop.jpg) ·
[Portrait Masks, Curve and picker captures](ui-rework/portrait.jpg)

The rework has four aims:

1. People understand what a control does without hovering or guessing, on a
   desktop and on a phone.
2. The photo gets the space, and the panels show more controls in less room.
3. One visual language: a clear order of importance, the accent colour used
   for one purpose, readable contrast in all six themes.
4. Three layouts built from the same components: **Modern** (the desktop
   default), **Compact** (dense desktop) and **Portrait** (phones).

Preserve edit results, history, sidecars, presets and existing settings.
The mask-list placement and overlay colour are application preferences with
backward-compatible defaults. Keep the density keys `comfortable` and
`compact`. Each part in section 10 identifies its interaction changes.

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
| Portrait | Two stacked bottom rows: seven tools, then the Edit categories or mask kinds (`ui/sidebar/navigation/mobile.rs`), plus a histogram row when its overlay is on. The tool sheet shows four or five sliders. Autosave has a 900 ms interval and defers writes during an active edit (`SIDECAR_AUTOSAVE_INTERVAL`), yet Save takes a toolbar slot. |
| Library | Open Folder… is in the toolbar and the empty state, a folder-plus icon in the Folders header. The empty-state text is justified. On Android every thumbnail always shows a selection box. |
| Settings | A message meant for developers shows to users (`CALIBRAW_DISCORD_APPLICATION_ID is not configured`). Settings is a tab next to Library and Develop. |
| User reports | Tighter spacing and calmer switches (#200), active filmstrip thumbnail hard to see (#160, #212), mask overlay always blue (#212), file name in the toolbar (#189), compare on Android (#201), Open Folder position (#75). |
| Review harness | `gpu_ui_review` captures seven theme/density combinations across six themes × 3 sizes × 11 states, all with `PlatformCaps::DESKTOP` (`app/ui_review_tests.rs:249`). Its "portrait" captures are a narrow desktop window, not the phone layout. No state has several masks, a populated library or a long translation. |
| Translations | 2,217 keys in each of 16 locale files. Every renamed or new label needs its translations in the same change. |
| Earlier plan | `docs/rework/PLAN.md` proposes stable widget IDs (Part 2), commands (Part 3) and a Settings screen (Part 8). Customisable shortcuts have landed (`app/shortcuts.rs`); stable IDs and the Settings screen have not. Moduwu's `Slider` still scopes its ID by label (`slider.rs:272`) and cards by title (`ui/sidebar/adjustment_cards.rs:620`). |

The review covered desktop mock captures, existing real-app screenshots,
code and issue reports. Physical-device and usability checks are in section 11.

## 2. What we borrow, and from whom

Projects chosen because reviewers, awards or research single out their ease of
use or design. Sources are listed at the end.

| Project | What is praised | What CalibRaw takes | What it avoids |
|---|---|---|---|
| Darkroom (Apple Design Award 2020) | Apple calls its editing interface "a master class in elegant simplicity". Photo on top, tools below, custom controls that feel fluid. | Portrait: the photo above, one tool's controls below, nothing stacked between. | — |
| Snapseed | Reviewers call it "a breeze to use". Swipe up or down on the photo to pick a setting, left or right to change it; the picker shows only while the finger is down; each tool's illustration shows the gesture. | Gestures get a visible equivalent and are shown, not left to be discovered. Adjusting a slider by dragging on the photo is a later option (part 11). | Gestures with no visible control. |
| Lightroom mobile, 2023 editor | Grouped fifteen options into five tools and moved less frequent actions into ⋯. | Five primary tool destinations and a visible Compare command alongside hold-to-compare. | — |

| Lightroom Classic and Lightroom desktop | Solo mode (opening a panel closes the others), a Comfortable/Compact spacing setting for the Edit panel, panel on/off switches, clipping warnings in the histogram corners. | The Modern/Compact pair; single-open sections (already a setting, #158); clipping toggles in the histogram's corners. | — |
| Capture One | Tool tabs with an "Icons only (compact)" mode, saved workspaces, advice not to overcrowd one tool tab. Version 22 moved to larger icons for ease of access and kept a legacy workspace. | Compact rail shows icons only, Modern shows labels; each tool's panel stays short. | Free docking of every tool, which is a lot to build and to test. |
| Apple Photos | One slider per group (Light, Color) with Auto; finer sliders behind a disclosure triangle. | Progressive disclosure: Light open by default, the other sections closed, advanced controls behind "Custom". | — |
| Photomator | App Store editors say it "hits the sweet spot" between power and ease. | Neutral dark chrome so the photo carries the colour. | — |
| Blender 2.80 | The interface overhaul made defaults conventional (left-click select, workspaces as tabs) and is credited with making Blender approachable. Experienced users pushed back on some changes. | Change defaults toward convention and keep an escape hatch for heavy users: Compact, unchanged shortcuts. | — |
| Figma UI3 | Figma started with floating panels and reversed them after feedback, because they hindered people who spend hours a day in the tool. | Ship each part in a pre-release, ask for feedback, be ready to revert. Give the floating Masks list a local Dock action. | Mandatory floating panels. |
| Nielsen Norman Group research | Icons need text labels; tooltips work only with a mouse; labels shown only on hover make icons harder to use. | Visible labels on icon tools in Modern and Portrait. | Explanations only in tooltips. |
| Material Design 3 | Layout by window size class rather than device; standard (non-modal) bottom sheets for tools used alongside the content; side sheets in landscape. | The Portrait tool sheet is a standard sheet with stops; a phone held sideways gets a side sheet. | Modal sheets for tool panels. |

## 3. Principles

1. **The photo first.** Chrome is neutral and quiet. Colour comes from the
   photo.
2. **Accent.** Use it for the primary action, selected controls and slider fill.
3. **Labels.** Modern and Portrait show short tool labels. Supply accessible names
   for icon actions and keep tooltip help off dragged controls.
4. **State.** Show edits in section headers. Make the current photo’s save state
   available in every layout and surface failures immediately.
5. **Commands.** Give each frequent action a predictable location and preserve
   its keyboard, touch and overflow routes.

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
| Top bar | 48 pt | 40 pt | 52 dp |
| Tool rail | 64 px; 20 px icon and 11 pt label, always shown | 44 pt; icon only, tooltip with name and shortcut | One bottom row of five tools with icon and, unless the saved preference hides them, label; 66 dp |
| Panel width | 320 px default | 284 pt default | full-width sheet |
| Slider row | Two lines (label and value, then track); 44 px | One line (label, track, value); 24 px | One line; 48 dp |
| Section header | 36 px | 28 pt | 48 dp |
| Histogram | Edit and Masks only; 88 px; can be collapsed | Edit and Masks only; 56 px | Off by default; when on, it floats in the photo's corner |
| Filmstrip | 84 px thumbnails | 62 pt | none |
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

- **Top bar.** Library and Develop, filename and capture summary opening Info
  (#189), Undo, Redo, Compare, zoom, Export and Settings. Ellipsize the name
  first and drop optional capture fields as space runs out. Keep the full
  name in Info. Move rating and flags into the photo menu and zoom choices
  into overflow when they no longer fit. Reserve room for active task progress
  and its cancel menu on platforms using the background task indicator.
- **Save status.** Derive the status from the open document generation, its
  current edit revision and the existing sidecar writer. Show unavailable
  without a writable target, pending while a dirty edit waits for autosave,
  saving when its write is queued or running, saved when that revision is
  recorded as saved, and failed when its write fails. Completion of an older
  write must not mark a newer edit or another photo saved. Preserve Save now,
  its shortcut, and the existing failure dialog with retry and recovery.
  See `app/sidecar_persistence.rs` and `ui/background_tasks.rs`.

- **Rail:** editing tools only: Edit, Presets, Crop, Masks, Retouch. Export
  moves to the top bar, since it is an action rather than a way of editing.
  Info becomes a popover. The sidebar and filmstrip toggles leave the rail and
  become neutral toggles at the top bar's right edge and the filmstrip's edge.
  They are never filled with the accent.
- **Panel:** title and ⋯ (Copy edits, Paste edits, Reset all, Show
  histogram). The histogram appears only in Edit and Masks. Sections are flat,
  separated by a line, not boxed.
- **Filmstrip:** the active photo gets a 2 px accent border, and hovering a
  photo shows its full name, horizontally (#160, #189, #212). Pair the border
  with a neutral keyline so selection stays visible on accent-coloured photos.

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
| Exposure   ------o-----   +0.35    |
| Contrast   -----o------       0    |
| Highlights ---o--------     -12    |
| Shadows    -------o----     +20    |
| Whites     -----o------       0    |
+------------------------------------+
| [Light] Color Curve Detail  > | Add|
+------------------------------------+
|  [=]   (o)    [#]    [:]    (+)    |
| Edit Presets  Crop  Masks Retouch  |
+------------------------------------+
```

- **Top bar.** Back, Undo, Redo, Export and ⋯. The full-width overflow sheet
  holds Info, rating and flags, zoom choices, Copy/Paste edits, Reset all,
  histogram, save status with Save now, and Settings. Keep existing progress
  and failure surfaces reachable during active work.
- **Photo.** Tap Compare to toggle the original and show “Original” while
  active. Hold on the photo remains momentary. Preserve the existing hold
  exclusions for Crop, mask strokes and handles, and multi-touch navigation.
  Curve points, clone-source selection and overlay controls keep their input.
  Compare sits at the lower left, moving to the top right in Masks above the
  mask strip. Place tool instructions in the exposed photo area.
- **Navigation.** Keep the five tools along the bottom, labelled unless
  `show_develop_navigation_labels` is off. Edit and Masks
  have a second bar directly above it with scrolling icon-and-label tabs and
  Add pinned on the right. Reveal the selected tab after adding an effect.
  Other tools keep their selector at the top of the sheet.
- **Sheet.** Use rounded top corners and collapsed, half (default) and tall
  stops. Keep the bars accessible at the collapsed stop. Preserve width-fit
  scaling and the user's zoom when the sheet moves. Calculate the area that
  can receive photo gestures after system/keyboard insets, bars, sheet and
  overlays. Keep the existing 160 pt minimum photo height where space allows.
  Use the curve fallback in section 6 when its free square cannot fit. Later change:
  every tool's half stop reaches as high as Edit's three slider rows, and the photo reaches under a shaded
  top bar, to leave tall photos more room. Each tab and section then rises
  above that stop until its leading block shows whole (Grading's wheel), with
  the photo staying where Edit's stop places it; Crop fits the whole photo
  above the sheet instead of the width.
- **Menus and choices.** Every menu Portrait opens is a full-width sheet over
  a scrim: the top bar's ⋯, a mask's or an effect's ⋯, New mask, Add component
  and Add effect. The sheet's title and close button stay fixed while its
  contents scroll. Destructive rows (Delete mask, Remove effect) use the
  destructive colour. Drop-downs with up to three short options (Retouch
  source alignment, Export colour space) become segmented controls; longer
  lists open as a sheet. No popup menu or drop-down list opens on Portrait.
- **Compact controls.** Headings are at most 36 pt tall, the crop ratios fit
  one row of six, Compare is about 104 × 34 pt and picker tiles are 64 pt
  tall. Hit areas stay 48 × 48 dp (section 6).
- **Sliders.** Keep one-line controls where the label fits, tap-to-type,
  vertical movement for fine adjustment, and the value above the dragging
  finger. Keep sheet scrolling locked for the duration of the slider drag.
- **Histogram.** Off by default on phones. When shown in Edit or Masks it
  floats at the top left. In the Curve tab prefer the overlay when the saved
  placement allows it and the free area fits.
- **Sideways phone.** Keep the side sheet and right tool rail with the context
  choices at the sheet's top.

## 5. Visual language

The tokens live in Moduwu, and every preset defines every role (Moduwu's
AGENTS.md).

| Token | Rule |
|---|---|
| Surfaces | Three: the canvas around the photo (`PreviewBackdrop`, unchanged), the panel (sidebar, sheet, top bar) and raised (menus, popovers, dialogs, the histogram's background). |
| Dividers | A 1 px line between sections replaces card borders. Cards remain only for things you select (mask rows, presets, thumbnails) and for dialogs. |
| Accent | Selection fill (rail item, segmented choice, chip), the primary button and the filled part of a slider. A switch that is on uses the strong neutral colour, as #200 asked; icons are never accent-coloured. |
| Text | Strong, normal and weak roles in every Moduwu palette. Target body text ≥12:1 and weak text ≥5.4:1 on the panel. White text on primary fills ≥4.6:1 in every enabled state. |
| Non-text contrast | Slider tracks, switch outlines and focus indicators reach 3:1 against adjacent colours. Check focus and selection over real photos. Decorative dividers may stay subtle. |
| Status colours | Orange only for warnings that need action, red for destructive actions and clipping. Never for hints. |
| Type | One typeface, tabular figures for values (the zoom readout loses its monospace font). Sizes 11 caption, 13 body, 15 section title, 17 panel title. Sentence case. |
| Spacing | 4 px grid. Panel padding 14 px in Modern, 10 px in Compact, 16 dp in Portrait (the mock's values, decision 6). |
| Radius | Modern / Compact / Portrait control radii 10 / 8 / 12 pt, surface radii 16 / 12 / 20 pt and surface gaps 8 / 6 / 0 pt. Round the inset desktop surfaces, thumbnails and rail selections. |
| Icons | Phosphor Bold provides a consistent stroke weight: 18 px in rails, 16 px in labelled buttons. Every rail and tool-row icon has a label in Modern and Portrait. |
| Motion | Sections and sheet stops animate in 150 ms. Nothing animates during a slider drag. |
| Themes | All six stay with their serialized names. Use the reviewed base hues and surfaces. Give primary buttons a hover fill that preserves white-text contrast. |

Reviewed base colours (sRGB hex). Keep these roles in Moduwu.

| Theme | Panel | Accent | Strong text | Normal text | Weak text |
|---|---|---|---|---|---|
| Obsidian Blue | #181a1f | #4477ab | #f4f6fa | #d6dbe3 | #969da8 |
| Obsidian Red | #191618 | #a64656 | #faf4f6 | #e2d6da | #a6969c |
| Plain Grey Dark | #1b1b1b | #707070 | #f6f6f6 | #dadada | #9e9e9e |
| Porcelain | #f8f5f6 | #d82e6d | #1c1418 | #342a2f | #685a61 |
| Daylight Blue | #f4f7fb | #1670e8 | #101824 | #263040 | #566274 |
| Plain Grey Light | #f2f2f2 | #747474 | #141414 | #2c2c2c | #626262 |

Across these palettes, body-on-panel measures 12.32–12.77:1, weak-on-panel
5.45–6.43:1 and plain track-on-panel 3.23–3.32:1. Start tracks at a panel-to-text
blend of 0.55 in light themes and 0.42 in dark themes. Lightening the accent
by 12% on hover misses 4.6:1 in all six themes (Porcelain 3.98:1, Plain Grey
Light 3.69:1). Check hover, press and keyboard focus in the Moduwu gallery.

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

**Histogram and curve.** In Edit and Masks, preserve separate visibility and
placement choices. Desktop users can float or dock each widget in place and
can also change histogram placement in the panel menu. Keep clipping toggles
in the histogram corners and channel choice in its menu. On touch, put
labelled clipping and channel choices in the menu if separate targets cannot
fit. Preserve `develop_histogram_open` and the existing placement preferences.

Reuse `ui/components/tone_curve_editor.rs` for global and mask curves. When
floating, centre its transparent square in the usable region after reserving
the histogram, Compare, mask list/strip and quick controls. The 140 pt minimum
edge plus two 16 pt insets requires **172 pt free in both dimensions**.
Below that threshold use the editor's existing in-panel/sheet fallback.
The largest square is 400 pt.

**Touch and scrolling.** Give each actionable control a non-overlapping
48 × 48 dp hit area on touch layouts. A small switch can use its labelled
row. Check clipping controls, eyes, swatches, the top bar and sheet dismissal.
Keep a solid scrollbar gutter (about 6 pt bar plus 6 pt margin) outside the
content. Horizontal tab strips can hide the bar while retaining scrolling
and a visible cue that more tabs follow; the edge fade is that cue.

Scroll areas fade their edges where content continues (Moduwu's
`SCROLL_FADE`: full strength over 28 pt): the panel, the mask column, the
Portrait sheet, full-width sheets and the Portrait tab bar. egui paints the
fade in the background colour of the enclosing frame (`ui.stack().bg_color()`),
so each scroll area sits inside an `egui::Frame` filled with its surface
colour. On a surface painted directly with a painter the fade silently does
nothing. Translucent surfaces (the floating mask list, the Portrait mask
strip) do not fade, since content cannot dissolve into a translucent colour.

**Pickers.** Use grouped icon tiles for New mask, Add component and Add effect.
Use a full-width dashed add row in panel content and the compact New or Add
entry in strips and bars. Desktop opens a popover. Portrait opens a
full-width sheet over a scrim. Adapt columns to available width, including
the scrollbar gutter. Allow two-line labels and fewer columns when necessary.
“Camera match” clips even in the English mock. Verify “Kamera-Abgleich”
in German. Keep focus, Back/Escape and existing dismissal behavior.

**Buttons.** Use the same corner radius as segmented tabs for compact primary
(accent, one per screen), secondary (neutral) and destructive actions, with
ghost utility controls. Touch hit areas extend above and below the visible
button. Mode and tool rows use a Phosphor icon and a text label. Examples
include Auto, Guided and Draw line in Crop and Add, Subtract and Intersect
in Masks.

**Rail item.** A 20 px icon above an 11 pt label in Modern, icon only in
Compact. Give the selected item an accent-tinted pill and legible neutral
foreground. Hover uses a neutral tint.

**Selection.** A selected photo or thumbnail (filmstrip, Portrait mask strip,
collapsed mask list) gets a 3 pt ring with a 2 pt gap in the selection colour:
the accent in light themes, and the accent lightened 35% towards white in dark
themes, so it stands out on dark surfaces and photos. The filmstrip dims the
other photos slightly (black at about 30%), except under the pointer. A
selected preset row gets a 2 pt border in the same colour and a check. Check
the ring against the canvas and over photos in all six themes.

**Bottom sheet.** A handle, three stops and scrolling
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
- Place a dashed Add effect row after the photo-wide sections. Use the real
  picker, effect families, styles, eligibility and capacity rules. Camera
  match and Film negative use their existing photo-specific commands and
  offered/already-added states. Derive tabs from the real cards, including
  profile, LUT, grading, mixer and calibration where applicable. Added effects
  have removable sections on desktop and individual tabs on Portrait.
  Announce the pinned Add action as “Add photo effect”.

### Masks

**Desktop.** Float a translucent mask list 176 pt wide (264 pt on touch
layouts, whose rows are finger-sized) at the top right of the canvas by
default, as tall as its rows. Put Dock / Float on the list
itself and remember the choice in application settings. Docking places it
between canvas and adjustment panel. Collapse is a separate action in either
placement and reduces the list to thumbnails. Keep New mask reachable when
collapsed or when the stack is empty.

The list has no header. Masks keep their stack order as flat rows: a small
photo-backed coverage thumbnail, ellipsized name and enable eye; the menu
opens with a secondary click, and on touch layouts from a ⋯ on the row. The
selected mask opens in place into a coverage preview across the list,
rounded like the list's surface, with
its name, eye and ⋯ on a scrim along the preview's lower edge and the
overlay switch and colour dot at its top right. Below the preview its
components follow as indented rows with their combine operation, kind icon,
name and enable eye, then Add, Subtract and Intersect buttons that always
show their names. The last row holds New mask, Dock / Float and Collapse.
The adjustment panel is titled Masks and starts with two flat sections, each
headed by its name, ⋯ menu and eye: the selected component (operation,
Invert, opacity, kind-specific controls), then the mask (Invert, opacity).
Follow with mask adjustments, removable effect sections and Add effect
([MASK_UI_PLAN.md](MASK_UI_PLAN.md)). Preserve mask opacity, reorder, duplicate and invert,
rename/delete dialogs, both clipboards, undo and existing availability limits.

**Portrait.** Float the horizontal mask strip at the bottom of the exposed
photo, with New first. Strip cards are thumbnails only; a card's name is
its tooltip and accessible label. The selected mask opens in place in the
strip: its card, a smaller card per component (coverage thumbnail in the photo's shape,
with its combine glyph on the top-left corner from the second on) and labelled Add, Subtract and Intersect
tiles share one surface tinted like a selected row, so the components stay
in reach on every tab. A tap on a component selects it and
keeps the tab; a tap on the selected one opens the Mask tab. The Mask tab
starts with the selected component's heading (name, ⋯, eye) and controls,
then the mask's; it lists the components as rows only while the strip is
hidden.
Keep overlay controls reachable in the Mask tab. The context bar holds Mask, the actual
adjustment sections, each added effect and the pinned “Add mask effect”
action. Keep brush quick controls available while drawing.

**Adding.** Group Subject, Background, Sky, People and Object under Select, Brush,
Linear, Radial, Path and Fullscreen under Draw, and Color, Luminance and Depth
under Range. Keep
platform availability and experimental badges from the production picker.
Components are added from three buttons, Add, Subtract and Intersect, as on
main: each shows its mode's Phosphor glyph in the mode's colour and opens the
kind picker for a component combined that way. Reuse the effect picker for local effects with
photo-only tiles hidden. Exercise the limits of 32 masks, 64 components per
mask and 12 effect places per list, including disabled Add and selection
after a removal.

**Enabled and overlay.** Each eye invokes the existing Enabled edit for its
group or component, participates in history and has an accessible action
such as “Disable Sky mask”. Label the independent preview switch “Keep
overlay visible”. Off restores today's automatic display for neutral masks,
selection flashes and brush/refinement feedback. On uses the existing forced
overlay behavior. Keep Point Color's visualization precedence.

**Colour and thumbnails.** Preserve today's component colours and composite
as the default (Auto). Offer red, green, blue, yellow and white as global
preferences for the whole-mask coverage tint. Component inspection, selection
flashes that identify a component, and handles retain the component colour.
Swatches affect preview appearance only. Update visible coverage immediately
on a colour change and discard stale worker results. The current cache stores
RGBA and its key omits tint. Either recolour reusable coverage at draw time
or include the resolved colour in cache invalidation. Preserve thumbnail
reuse during drags and refresh after release, since feathered AI coverage can
scan the full-resolution mask. See `ui/preview/tools/masks/overlay.rs`,
`ui/preview/overlays.rs` and `ui/sidebar/masks/thumbnails.rs`.

### Crop

- Aspect ratio buttons show Phosphor glyphs and ratio labels. Keep the full ratio choices and label the orientation switch. On Portrait they fit one row of six.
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
- Pin the action footer outside the scrolling controls on Portrait as well.
  Opening Export must expose the command that writes the file immediately.
- JPEG quality offers Small / Default / Max / Custom with the numeric slider
  for Custom. Derive the displayed choice from the saved quality. Preserve
  format-specific precision, colour spaces, metadata and existing constraints.
- Keep all resize modes (original, long edge, short edge, width, height and
  percentage), exact input and upscaling. Use the existing Size selector where
  segments would crowd out these choices.
- The other groups become sections; only File starts open.

### Presets

- Modern and Portrait: each preset is a rounded, outlined row with a
  thumbnail of the open photo in that preset's look, and its name. The
  selected row has the selection border and a check (section 6).
- Compact: no thumbnails. Each group is one outlined list with 28 pt rows
  separated by dividers; the selected row is tinted and checked.
- The thumbnails are new rendering work: render each preset on the open photo
  at thumbnail size off the UI thread, cache them per photo and preset, and
  show the row without its thumbnail until it arrives. They land as their own
  change; the rows work without them.
- Where group names fit, show a segmented group selector.
  For many or long user-named groups, provide a selector listing every group,
  including empty ones. Preserve creating, renaming and deleting groups and
  selecting a group after its neighbour is removed.
- New preset is one dashed add row at the end of the list (section 6), plus
  "New preset in this group" in each group's menu, instead of a button under
  every group.
- Previewing a preset by hovering or tapping is part 11.

### Info

Opens as a popover from the capture summary on desktop and from ⋯ in
Portrait. Its contents (`ui/sidebar/info.rs`) do not change.

### Library

Part 8 builds the Library destination alongside the Develop shell.

```text
+---------------------------------------------------------------------------------------------------+
| [Library|Develop]                                                                        (gear)   |
+----------------------------+----------------------------------------------------------------------+
| Folders   [Open folder]    | Morioka  (412)      [Search filenames...]   Size v  Sort & filter v  |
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

- The Folders header gets a labelled Open folder button (#75). The toolbar's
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

Part 9 uses a standalone Settings destination with categories and pages.

## 8. Names and units

| Today | After | Where |
|---|---|---|
| Mask (rail), Masking (panel) | Masks | Rail, panel title, Portrait navigation |
| Remove (rail), Inpaint (panel) | Retouch; its tools stay Remove, Clone, Heal | Rail, panel title, tips |
| Sub-mask, Component | Component | Masks panel, menus, dialogs |
| Mask group; Copy Mask Group, Duplicate & Invert | Mask; Copy mask, Duplicate inverted (2026-12-02) | Mask and component menus, dialogs |
| Comfortable | Modern (serialized `comfortable` stays) | Settings |
| Brush Size 0.055 | 5.5 % | Retouch, mask brushes |
| Small / Default / Max | Small / Default / Max / Custom | Export |
| Tone curve, Color grading, Lens corrections | Section titles keep these; tabs, pickers and strips use Curve, Grading, Lens (an approved pair, consistency plan C7) | Sheet tabs, section headers |
| Radial Gradient, Linear Gradient (new component names) | Radial gradient, Linear gradient: the picker's Radial and Linear plus "gradient"; other kinds in sentence case | Component rows |
| Component opacity 1.00, Feather 0.55 | 100 %, 55 % | Masks, as Retouch |
| ORIGINAL | Original | Compare pill |
| Choose edits to copy… | Copy some edits… | ⋯ menu, shortcuts |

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

Capture the current layout before changes to widget identity. Small to medium.

1. Extend `gpu_ui_review` through its existing harness. Keep narrow desktop
   captures and add 412×915, 360 dp-wide and sideways phone cases. Use mobile
   capabilities for shell selection, theme metrics, curve touch handling and
   mask-thumbnail input. Theme and widgets currently consult
   `PlatformCaps::CURRENT` independently of the injected fake platform.
   Check mobile controls and defaults in the captures.
2. Include a vertical photo, several masks with multiple components and
   effects, and an open, populated filmstrip (the harness currently forces it
   closed). Include long German labels. Use a populated Library when reviewing
   that destination. Record the pre-change run in the persistent baseline
   directory with `cargo xtask baseline-run ui-rework-before`.
3. After that baseline, give controls being moved or renamed stable keys.
   Scope keys by the parameter and its owning card, mask, component or effect.
   Check focus, value entry and expanded state after rename, reorder, delete
   and undo. Preserve existing remembered states where possible and record
   any one-time reset. The repository-wide ID registry, core identity changes
   and clipboard lifetime changes in PLAN.md Part 2 require separate review.
4. Apply repository rule changes only after the approvals in section 12.

### Part 1: visual tokens

Appearance only. Medium. Moduwu first, then CalibRaw's pinned `rev`.

- Surface and divider roles; contrast fixes for tracks, weak text and
  Porcelain; switches that are on use the strong neutral; the type scale; radii.
- In Moduwu, use the existing solid scroll style and tile/button controls.
  Add shared roles and controls there, with the existing gallery and accessibility
  checks. Keep domain state and command handlers in CalibRaw. Follow
  DEVELOPMENT.md for the local path override and final published revision pin.
  Adding fields to the public `Palette` breaks struct literals and requires
  a Moduwu major version if that API design is used.
- The scroll style (solid gutter, edge fade) and the selection colour and
  ring (section 6). Every scroll area sits in a frame filled with its surface
  colour, or the fade does not show.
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
- Panel header: title and ⋯ only. The ⋯ menu holds the panel's reset or
  clear, Import presets and, in Edit and Masks, Show histogram. Copy and
  Paste edits follow as their own change: their confirmation dialog and
  status line live in the Library view today.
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

As built: the Modern rail honours `show_develop_navigation_labels`, like
Portrait. The zoom slider stays beside its Fit/100% menu. The filmstrip
toggle floats at the canvas's bottom right corner, above the filmstrip, so it
stays reachable when the filmstrip is closed. With the Export panel open,
the top bar's Export takes a neutral selected style. Copy and Paste edits
are still to come (Part 3).

### Part 5: Portrait shell

Build the two bottom bars, sheet stops, Compare and the exposed photo region
from section 4, the full-width sheets with their fixed header for every
Portrait menu, segmented controls in place of short drop-downs, and the
compact control sizes. A sideways phone uses the side sheet. Keep the
`show_develop_navigation_labels` preference and honor it in both bottom bars
(section 12, decision 2).

As built: the bottom bars sit below the sheet, which rests at a collapsed
stop (handle and the tool's selector), a half stop (34% of the screen) and a
tall stop that leaves the 160 pt photo; a drag settles at the stop its speed
points to, and the bars and sheet rise above an on-screen keyboard. Both bars
use Moduwu's `rail_item`. Info shows in the sheet from ⋯, which shows as
selected meanwhile. ⋯ also holds the tool's actions from its panel menu, so
the sheet's footer keeps only the shown section's reset, removal and switch.
A tapped Compare stays on across a hold; the hold still shows the original
only while held. The floating histogram opens its channel, clipping and
placement menu when tapped, replacing the row of channel buttons. Moduwu
menu sheets show their title in a fixed header with a close button, and
`combo_box` dropdowns and the effect picker open as sheets on touch. The
alignment (four options) and colour space (five) drop-downs exceed the
three-option rule, so they open as sheets rather than segmented controls.
Picker tile heights and the crop ratio row change with Parts 6 and 7, which
redesign those controls; Compare moves above the mask strip in Part 6.

### Part 6: masks

Build the floating list, docked column, Portrait strip, pickers and overlay
controls from section 7. Keep the existing mask commands, undo, clipboards,
menu dismissal and tips. Verify swatch changes while coverage is in flight
and thumbnails during a brush drag in a populated document.

As built: the desktop list floats by default and can dock or collapse.
The Portrait strip keeps mask selection and reordering on the photo, and
since 2026-12-01 opens the selected mask's components in place there (option
A of the Portrait comparison). A held component card drags to reorder or onto
another mask's card, and the strip scrolls at its ends, as on main. The Mask
tab contains the component settings and overlay controls. Swatches recolour the most recent whole-mask coverage with its existing
alpha, including while a raster is in flight. Component inspection and
handles keep their original colours. The two preferences default to Floating
and Auto when absent from settings.

### Part 7: tool panels

Behaviour change: Crop's labelled buttons, Retouch's name and status chip,
Export's quality choice, the preset rows (outlined rows in Modern and
Portrait, one list per group in Compact) and the New preset add row. Medium.
The preset thumbnails follow as their own change.

As built: the six common crop ratios share the Portrait context row;
Custom and Landscape/Portrait are in the sheet. Retouch uses the existing
Remove, Clone and Heal commands and shows source placement on the photo.
Export keeps the write action pinned and the numeric quality in the
existing export settings. Custom exposes its exact value. Presets shows
one selected group at a time, including empty groups, and retains group
management in its menu. The rows are ready for the later thumbnail work.

### Part 8: Library

Behaviour change: where folders are opened, search in the grid header,
selection boxes on hover or in selection mode, the Android Import button.
Medium.

As built: the Folders sidebar has Open folder (named Add folder until
2026-12-02) and retains folder creation and refresh in its menu. The grid
header holds the selected folder, photo count, filename search, and Size and
Sort & filter as icon-and-label buttons as tall as the search. The narrow desktop header puts
search and its combined filter menu in a second row. The desktop folder tree
and grid use the same inset surfaces as Develop. On Android, Folders opens a
full-width list and selection checks show while selection mode is active. A
narrow Android library keeps a one-row header; search and Sort & filter sit
in a bottom bar beside a field-height Add photos, which rises above the
keyboard and gives way to the selection bar.

### Part 9: Settings

After the Settings destination review, coordinate its pages with PLAN.md
Part 8. Hide the Discord row when unavailable. The shell entry point ships
in Parts 4 and 5 if approved.

As built: Settings has ten categories, a desktop category column and an
Android category list that opens each page. Desktop uses a single Settings
header with search and inset surfaces for the category and page columns.
Narrow desktop windows use the
list layout. Search draws matching controls from all pages, using the same
descriptions and handlers as the pages. First-run setup shares the controls
it asks for. Back returns to the category list on a phone, then to the
previous destination. Discord appears in builds that support it and have an
application ID.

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
shells), then 6 and 7, Library in 8 and Settings in 9. Refresh the affected
tips and screenshots in Part 10. The proposed release
rhythm is one pre-release per group with before/after captures in a GitHub
discussion and feedback before the next group starts. Keep sidecar and
preset formats stable. Version the Moduwu API separately.

## 11. Verification

- Every part: a `cargo xtask baseline-run` before and after,
  `baseline-compare`, and a look at every theme in all three layouts. The
  change lists the captures it expects to change.
- The usual checks from AGENTS.md, including `ui-lint`. When a part adds a
  shared control, `ui-lint` gets a rule that flags code bypassing it.
- Accessibility: every control keeps its role, label, value and actions;
  keyboard focus order follows the visual order; a check with a screen reader
  where AccessKit supports one.
- Review the real app at 1280×800, 1920×1080 and 1.5× scale, on a 360 dp
  Android phone, a larger phone and a sideways tablet. Check German and
  Japanese. On hardware, exercise touch targets, system Back, the keyboard,
  screen-reader focus where supported and returning focus after a picker.
- Start device review with a vertical photo. Mask a subject near its edge,
  subtract with a brush, inspect the edited result with the forced overlay
  off, tap Compare, return to the edit and undo. Repeat at a tall sheet stop,
  with the keyboard open for value entry and with the phone sideways. Verify
  that zoom stays stable, gestures land on the intended control and both
  global and mask curves fall back into the sheet when space runs out.
- Check a long filename during export with the toolbar crowded. Reach rating,
  flags, zoom, task cancellation and save recovery. Switch photos with a save
  in flight. Open Export on a phone and reach its footer without scrolling.
  Try long preset groups, an empty group and full mask/effect lists.
- Record expected baseline differences per part. Show before/after captures,
  compare at tolerance zero for unintended changes, and report device or
  accessibility checks still outstanding. In pre-release feedback, also have
  people open a folder, adjust shadows, crop and straighten, and export a
  smaller JPEG without assistance.

## 12. Decisions

Decided on 2026-11-29:

1. Approved: the desktop Settings gear, top-bar Export and the Info popover
   (Part 4).
2. Declined: Portrait navigation labels stay a user preference.
   `show_develop_navigation_labels` and its saved value are kept (Part 5).
3. Approved: the user-facing names Component and Retouch (Parts 6 and 7).
4. Applied: the AGENTS.md and DEVELOPMENT.md changes in section 9, with the
   Portrait context-bar convention from section 4 and the label preference
   from decision 2.

Decided on 2026-11-30:

5. Part 9 uses the standalone category and page layout (option A in PLAN.md).

6. The `develop_preview` mock in Moduwu decides the look; existing
   behaviour stays. Where the mock drops a feature it moves, as built:
   - Desktop canvas, filmstrip, mask column and panel are rounded surfaces
     inset by the surface gap; top bar and rail sit on the window colour.
     The Dark grey backdrop is #16171a.
   - The zoom slider moves into the top bar's Fit menu. Below 1440 pt the
     rating and flag move into the Info popover.
   - The Component, Mask and Edit headers of the Masks panel become one flat
     block (operation menu, Invert switch, opacities). Their resets move to
     the panel's ⋯ menu; mask Invert stays in the mask's menu. Superseded
     on 2026-12-02: a Component and a Mask section, each with its heading,
     and mask Invert as a switch in its section
     ([MASK_UI_PLAN.md](MASK_UI_PLAN.md)).
   - The overlay switch shows "Overlay" (accessible name "Keep overlay
     visible"). Auto stays as the first swatch, drawn in the add and
     subtract colours. The floating desktop list gives the surface a clear
     outline.
   - Decided later on 2026-11-30, after comparing seven layouts: the desktop
     list becomes the "mini list" in section 7. It is 176 pt wide and as
     tall as its rows, with no header. The selected mask opens in place
     with its preview, and its components stay in the list. On desktop the
     overlay switch is a drop glyph on the preview, and the colour dot
     beside it opens the swatches.
   - The Portrait sheet shows the section's header (switch, reset, effect
     menu) instead of a footer.
   - Desktop Presets lists every group under its name with a group menu;
     New group joins Import in the panel menu. Preset thumbnails render the
     open photo with its edit and the preset applied, kept per photo and
     preset (`app/presets/thumbnails.rs`).
   - Section titles are sentence case (Tone curve, Color grading, Color
     mixer, Lens corrections). Body text is 15 pt on touch and 12 pt at
     Compact density.
   - As built after a pixel comparison with the mock: the docked panel
     320 pt wide (284 in Compact) with its scroll bar at the panel edge and
     the histogram scrolling with the controls, slider values
     right-aligned, picker titles beside a close button, the photo 18 pt
     clear of the canvas edge, and the docked mask column 244 pt wide (212
     in Compact, 300 on touch layouts).
   - As built after the Develop comparison in all three layouts: Phosphor
     supplies the icons in CalibRaw and the mock. Moduwu `Icon` maps shared
     roles to Phosphor glyphs. Panels follow the mock's heights
     and gaps (44 pt two-line and 24/48 pt one-line slider rows, 36 pt
     headings, half the padding before a divider); the scroll bar shows
     only when the panel scrolls; the top bar is 48 pt (40 in Compact) with
     34 pt icon buttons; a toggle that is on is tinted with the accent, as
     is Export while its panel shows; a switch that is off is an outline.
     Wording follows the mock: Rotate and flip, Source, Quality, Photo
     info, Copy edits, Paste edits, Reset all, Histogram, a component's
     Added/Subtracted/Intersected, and the capture summary shows the
     exposure only. Crop's ratios sit in the Portrait sheet under Aspect
     ratio. Export groups File, Size, Color space, then Watermark, Carousel
     and Metadata behind header switches. Features the mock leaves out
     stay: Custom and orientation in Crop, Set source on canvas and the
     stroke history in Retouch, per-group preset menus, Dock / Float on the
     mask list, the per-channel curve reset.

Publication of pre-releases and the feedback channel still await review.

Dock / Float belongs on the list. Stable IDs for affected controls follow
the baseline. Neither choice depends on a Settings redesign.

## 13. Not in this plan

- New editing features, effects or algorithms.
- Changes to the edit model, sidecars, presets or the default card order.
- Arbitrary panel docking or custom workspaces. The mask list, histogram and
  curve have the specific placements described in sections 6 and 7.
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
- Moved controls can inherit a neighbour’s widget state. Check the scoped
  IDs in Part 0 before renaming or reparenting them.
- Touch gestures compete: sheet stops, scrolling and slider drags. The
  existing `slider_scroll_locked` handling must keep working in every part.

## Sources

- Adobe, [Lightroom Classic masking and panel docking](https://helpx.adobe.com/lightroom-classic/desktop/process-and-develop-photos/masking.html)
- Android Developers, [accessible touch targets](https://developer.android.com/guide/topics/ui/accessibility/apps) and [window size classes](https://developer.android.com/develop/ui/compose/layouts/adaptive/use-window-size-classes)
- W3C, [contrast of controls, states and adjacent colours](https://www.w3.org/WAI/WCAG22/Understanding/non-text-contrast.html)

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
