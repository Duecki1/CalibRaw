# UI consistency and phone-space plan

Follow-up to [UI_REWORK_PLAN.md](UI_REWORK_PLAN.md), written 2026-11-30
against `b30e7325`. Implemented on `ui-rework-part0` the same day; section 8
records the choices made on the open questions and where the build differs
from the items.

Sources:

- The full review run `~/calibraw-baselines/2026-11-30-b30e7325d-ui-consistency-review`
  (1,539 captures). Each finding was checked in Plain Grey Dark, the default
  theme: Modern `desktop-1280x800`, Compact `plain-grey-dark-compact`, and
  Portrait `phone-412x915` and `phone-360x800`. German (`obsidian-blue-de`)
  was checked for text length. The design themes are not compared with each
  other.
- Two device screenshots from 2026-11-30 (1440×2992 px, about 411×855 dp):
  the Android Library and Develop › Edit › Light.
- The code paths named in each item.

Items have IDs (P = phone space, S = scale setting, C = consistency,
U = clutter and UX), so each one can be approved, changed or declined
separately. Section 6 orders them into changes.

## 1. Summary

The rework's structure works: five tools, the context bar, flat sections,
pickers as sheets, the floating mask list. What remains is mostly drift
between parts built at different times:

1. **Portrait gives the photo less space than before the rework.** The two
   labelled bottom bars take 136 dp, compared with about 93 dp before
   (section 2).
2. **The same thing looks or reads differently in different places:** units
   (opacity 1.00 compared with 100 %), section disclosures (chevron or
   triangle), title case and sentence case, tab names that differ from
   section names, two mask-list designs, and buttons with mismatched sizes.
3. **The default theme hides the primary action.** Plain Grey Dark's accent
   is `#707070`, so Export, Export… and Import look like disabled or
   secondary buttons. This is visible in both device screenshots.
4. **Some panels carry noise:** a switch on every collapsed section, hint
   lines in panels, a lone tile on its own row, and badges on every
   thumbnail.
5. **There is no interface scale.** egui's own zoom is turned off
   (`ui/theme.rs:153`), because Ctrl +/- zoom the photo.

## 2. Portrait: give the photo its space back (P)

### Where the height goes today

Measured from the code (`develop_viewport.rs`, `navigation/mobile.rs`,
Moduwu `rail.rs`) and checked against the device screenshot on an 855 dp
tall screen:

| Part | Today | Before the rework (fastlane `2-edit.jpg`) |
|---|---|---|
| Top bar (`toolbar_height` 40 + 12) | 52 dp | 48 dp |
| Context bar (labelled `rail_item` 60 + 2×4) | 68 dp | ≈46 dp, icons only |
| Tool bar (same) | 68 dp | ≈46 dp, icons only |
| Sheet at its half stop (34 % of the screen) | ≈291 dp | ≈245 dp (33 % of a 748 dp screen) |
| Of that: handle 24 + section header 48 | 72 dp | handle only |
| **Photo** | **≈376 dp (44 %)** | **≈361 of 748 dp (48 %)** |

Most of the loss is in the bottom bars. Labels now default to on
(settings migration version 4), and each labelled item is 60 dp tall. A
second, smaller loss is inside the sheet: the handle and the section header
("Light", switch) take 72 dp before the first slider, so the half stop shows
four sliders where the old sheet showed four slider rows plus a profile
row.

### Changes

- **P1. Context bar as a row of horizontal chips.** Show each tab's icon to
  the left of its label instead of above it, in a 40 dp chip with a 48 dp
  hit row (section 6 of the rework plan). The bar becomes 48 dp instead of
  68. This keeps decision 2: with labels turned off, the chips show icons
  only. Chips size to their labels, so German "Kopierstempel" or
  "Farbmischer" no longer clips at the fixed 64 dp `CONTEXT_TAB_WIDTH`.
  Pinned Add stays as an icon-and-label chip. **Saves 20 dp.**
- **P2. A shorter tool bar.** Drop the labelled touch `rail_item` from 60 to
  52 dp and its bar padding from 4 to 2. Keep the 52×30 pill and a 12 sp
  label, and tune the gap between them against the captures. **Saves
  12 dp.**
- **P3. Top bar at 48 dp.** Use `toolbar_height + 8`; the 34 dp icon buttons
  still get 48 dp hit rows. **Saves 4 dp.**
- **P4. Put the handle in the section header.** Draw the 36×4 handle in the
  top 10 dp of the section header row, so the header (title, switch, reset)
  starts right below it. A drag on the title area moves the sheet, while the
  switch and reset keep their taps. Tools without a header (Crop, Retouch,
  Export, Presets) keep a 16 dp handle strip. This frees 14–24 dp of the
  sheet.
- **P5. Half stop from content, not a screen share.** Size the half stop to
  show the header plus five slider rows (about 48 + 5×48 = 288 dp), capped
  at 34 % of the screen. Together with P4 it shows five sliders, not four. On
  the 855 dp phone the sheet stays about the same height but shows one more
  control. On tall phones (915 dp and more) it no longer grows past five
  rows.
- **P6. Remember the stop.** `OpenStop` is stored as egui temp data
  (`develop_viewport.rs:41-48`), so every launch starts at Half. Persist it
  with the other Develop preferences (a new key, defaulting to `half`), so
  people who prefer a big photo can keep the sheet collapsed.
- **P7. The mask strip must not cover the photo.** In `masks-populated`
  (412×915) the strip covers the lower fifth of a photo that already only
  gets about 250 dp. Reserve the strip's height when fitting the photo, as
  the sheet's height is reserved. The photo shrinks slightly, but nothing of
  it stays hidden. Alternatively, let the strip collapse to the selected
  thumbnail and New when the photo is shorter than about 280 dp. See the
  open question in section 7.

**Result:** P1–P3 return 36 dp to the photo (376 → 412 dp, 48 %). With P5 the
sheet shows five sliders at a similar height. With labels off, the photo
gets about 450 dp.

### Library (first device screenshot)

My reading of the red marks: the side margins are uneven and wasted, and the
two floating buttons at the bottom do not belong together. Please correct me
if the marks meant something else.

- **P8. Even edges, no gutter on touch.** The grid has 16 dp on the left and
  about 32 dp on the right, because the solid scroll-bar gutter (6 + 6 pt,
  rework section 6) sits outside the content. On touch layouts, use an
  overlay scroll indicator that shows only while scrolling, as Android does,
  and give the grid 8 dp edges, equal to the gap between thumbnails. Keep
  the solid gutter on desktop.
- **P9. One bottom action, one height.** Today Link a folder is a 48 dp
  outlined, icon-only `floating_action_button`, and Import is a 40 dp filled
  `primary_button` (`library/view.rs:217-260`). They differ in height, style
  and labelling, and the icon-only button breaks the label rule. Replace
  them with one extended action, "Add photos", 48 dp tall with an icon and a
  label. It opens a sheet with **Import photos** (copy) and **Link a
  folder**. Link a folder also stays in the Folders sheet that the header's
  sidebar button opens. Reserve the action's height at the end of the grid's
  scroll content, so the last row can scroll clear of it.
- **P10. Quieter thumbnails.** Every thumbnail shows an "edited" badge (the
  sliders glyph) and a format badge, which turns the grid into rows of
  chips. Show the edited mark as a small dot in the corner, show the format
  only for non-RAW files, and keep the rating chip. The grid's corner radius
  drops from the 20 dp surface radius to the 12 dp control radius, which
  shows more of each photo at thumbnail size.
- **P11. Empty state with its action.** "No photos here yet / Import photos to
  start editing." has no button, so the action sits at the bottom of the
  screen, away from the text. Put a primary Add photos button under the text
  (rework section 7, Library) and hide the bottom action while the state is
  empty.

## 3. Interface size setting (S)

No setting exists. `zoom_with_keyboard` is off because Ctrl +/- zoom the
photo (`app/shortcuts.rs:280`), so there is no way to scale the interface
other than the operating system's display scale.

- **S1. The setting.** Settings › Appearance › **Interface size**: 80 %,
  90 %, 100 %, 110 %, 125 %, 150 % on desktop; 85 %, 90 %, 100 %, 110 %,
  120 % on phones and tablets, because larger steps push a 360 dp phone below
  the width Portrait is designed for. Use a `combo_box`, which opens as a
  sheet on touch, rather than a slider: rescaling while the finger is down
  would move the control under it. It also belongs in first-run setup
  (`OnboardingStep::Appearance`).
- **S2. Persistence.** Add a new key `ui_scale` (a percentage, `u16`) to
  `PerformanceSettings` beside `ui_design`, `ui_density` and
  `preview_backdrop`, with a serde default of 100. Older files without the
  key read as 100, so no migration is needed. Clamp values outside the
  platform's list to the nearest step when the file is read.
- **S3. Applying it.** Apply it in `ui::theme::install`, and whenever the
  setting changes, with `ctx.set_zoom_factor(scale)`. egui then multiplies
  the native pixels per point, so text stays sharp. Settle the change on the
  next frame (`request_repaint`). Code that sizes the GPU preview already
  uses physical pixels (`preview/mod.rs` `physical_pixels_per_point`), so
  render resolution does not change.
- **S4. Places that read point sizes to choose a layout.** These must be
  checked and decided one by one:
  - `DevelopArrangement::of` (`ui/layout.rs:34`) compares the screen in
    points with the 600 dp tablet breakpoint. Proposal: decide *device
    class* (phone or tablet) from the unscaled size, `content_rect *
    zoom_factor`, and *fit* (Docked or Overlay on desktop) from the scaled
    size. A tablet set to 125 % then stays a tablet.
  - Android insets and the keyboard inset divide by `pixels_per_point`
    (`eframe_impl.rs:166-174`). They already follow the zoom.
  - Library thumbnail density (`library/catalog.rs:73`) uses
    `pixels_per_point`. Use the native value, so a larger interface does not
    decode bigger thumbnails.
  - `ScreenLayout::from_size` breakpoints and `develop_sidebar_max_width`
    work in scaled points, which is intended: a larger interface fits fewer
    columns.
- **S5. Verification.** Add a scale dimension to `gpu_ui_review` for two
  sizes only (`desktop-1280x800` at 150 %, `phone-360x800` at 120 %) instead
  of multiplying every case. Check the Portrait minimum photo height, the
  picker columns, the top bar's overflow and German at 120 % on 360 dp.
- **S6. iOS.** It uses the same egui path, so it gets the setting without
  iOS-specific work.

## 4. Consistency fixes (C)

### Components

| ID | Problem (where seen) | Fix |
|---|---|---|
| C1 | **Units differ.** Masks: Component opacity 1.00, Feather 0.55, Mask opacity 1.00 (`masks/properties.rs:457,651`). Retouch: Size 5.5 %, Feather 50 %, Opacity 100 %. | Show every 0–1 amount (opacity, feather, mask amounts) in percent, as Retouch does. The stored value does not change, so this is display only, and it follows the rework's "Brush Size 0.055 → 5.5 %" decision. |
| C2 | **Decimals differ.** Transform shows Vertical 0.0, Horizontal 0.0, Aspect 0; Angle shows 0.0°. | One decimal rule per spec in `FloatParamSpec`: integers for amounts shown in percent or −100…100, one decimal for degrees and stops. Audit Transform. |
| C3 | **Two disclosures.** Core sections use Moduwu's chevron (`section_disclosure_icon`). Effect sections (Grain, Sharpen and their "Texture details") use `egui::CollapsingHeader`'s triangle (`mask_effects/controls.rs:23`), as do Point Color's "Refine range" and Settings › About and Diagnostics. | Every disclosure uses `section_header_row` with the chevron. A nested group ("Texture details") uses a lighter sub-heading row with the same chevron. Add a `ui-lint` rule against `egui::CollapsingHeader` in `ui/`. |
| C4 | **Effect headers order their actions differently.** Core section: title • … switch reset. Effect section: title … ⋯ switch. | One order for all: chevron, title, edit dot, then right-aligned reset (only when edited), ⋯ (only when the section has a menu), switch. |
| C5 | **The Portrait sheet header's switch is not aligned with the values.** The Light switch ends about 30 dp left of the value column (`adjustments.png` at 412). | Right-align the header's last control with the slider values. Reserve the reset slot only when reset shows. |
| C6 | **Title case remains.** "Radial Gradient", "Linear Gradient" (component rows), "ORIGINAL" (`preview/viewport.rs:937`). | Sentence case: "Radial gradient", "Linear gradient", "Original". The pill and the Compare chip then use the same word. Default component names stored in sidecars stay as stored, so only new names change. |
| C7 | **The tab name differs from the section name.** Portrait tabs say Curve, Grading and Lens, while their sections and the desktop say Tone curve, Color grading and Lens corrections. The picker says Linear and Radial; the rows say Linear Gradient and Radial Gradient. | The rework's rule 5 says one name per tool. Either the short name everywhere (section title "Curve"), or the short name only where width is short and the long name in the sheet header. Proposal: keep the long section titles, and use the short ones in tabs, the picker and the strip, recorded as an approved pair in section 8 of the rework plan. Rows use the picker's name plus "gradient" consistently. |
| C8 | **Primary buttons are invisible in the default theme.** Plain Grey Dark and Plain Grey Light use a grey accent, so `ButtonKind::Primary` reads as a disabled button (Export, Export…, Import, Save preset). | Give the Plain Grey themes a primary fill in the strong neutral: near-white with dark text in dark themes, near-black in light themes. Slider fill and selection keep the grey accent. This is a Moduwu palette change. Check the 4.6:1 text rule. |
| C9 | **Buttons of one row have different heights.** The Library's 48 dp FAB beside a 40 dp Import. Export's footer has a 40 dp replay button, a 32 dp Export… and a 40 dp share button (`export.png` at 412). "Reset local adjustments" uses 15 pt text in an outlined button, while other buttons use 13. | One height per row; icon buttons in a footer match the primary's height. Size and text come from `labelled_icon_button` and `ghost_icon_button` metrics only. |
| C10 | **Tile grids leave one tile on its own row.** Crop's Custom (3 columns, 7 tiles), the mask picker's Object and Fullscreen, Range's Depth. | Crop: Custom becomes a full-width secondary row under the six ratio tiles (two rows of three). Picker: keep the groups, which carry meaning, and accept a short last row. |
| C11 | **Hint lines in panels**, against rule 7: "Double-tap to add a point. Long-press a point to remove it." (`tone_curve_editor.rs:422`), "No Clone strokes yet." (Retouch), "1 setting selected" (New preset). | The curve hint becomes a one-time tip or a status chip shown on first use. The empty stroke history hides its heading instead of explaining. The preset counter moves into the Save button ("Save preset · 1 setting") or goes away. |
| C12 | **Instructions on the photo use two styles.** Retouch uses the status chip ("Choose a source…"). The radial mask's "Drag from the center to create a radial gradient" is plain text in the top left (`masks/overlay.rs:536`). | Every on-photo instruction uses the status chip, centred at the top of the exposed photo. |
| C13 | **Icon-only tools in Modern and Portrait**, against the label rule: brush quick controls (vertical pill of four icons), Rotate and flip (four icons), Library's Link a folder, the export replay button, the filmstrip toggle (`⇕`). | Brush quick controls: labels below the icons on Portrait, tooltips with names on desktop. Rotate and flip: keep the conventional icons under the "Rotate and flip" heading (decision 6), and check that each has an accessible name and a tooltip. Replay: "Replay" label on Portrait. Filmstrip toggle: use a filmstrip glyph, not arrows. |
| C14 | **The Info table's label and value sizes are far apart.** Labels are about 11 pt, values 15 (`info.png`). | Labels at caption size in the weak colour, values at body size: 13/11 on desktop, 15/12 on touch, the type scale in rework section 5. |
| C15 | **Settings rows use two text sizes.** Switch rows ("Show Develop navigation labels") are smaller than form rows ("Default preset") on phone and desktop. | One row label size: body. A section title ("Copy & paste adjustments") stays a heading. |
| C16 | **One section label looks like a heading and the next does not.** Export: File and Size are headings, Quality is a weak caption between them. German falls back to a drop-down labelled "Qualität / JPEG-Qualität", which repeats the label. | Quality is a row label inside File, styled like other row labels. The narrow fallback drops the repeated "JPEG-Qualität" label. |
| C17 | **The mask list has two designs.** Floating: full-width "+ New" row, a large preview above the selected mask's name, Dock and Collapse icons in the header. Docked: "+ New" in the header, inline thumbnails, a detach icon. | One header in both: title, New, Dock/Float, Collapse. One row design in both; the floating list may keep the larger preview of the selected mask (decision 6), but the docked list then uses it too. |
| C18 | **The Settings top bar differs from other destinations.** Desktop Settings replaces the Library/Develop switch with "← Settings" and search. On Library the top bar is empty apart from the switch and the gear. | Keep Library/Develop in the bar on Settings, with Settings shown as selected (the gear toggled), and put search in the Settings header. Library's grid header could move into the empty top bar on desktop, but that is optional. |
| C19 | **Desktop and Portrait present presets differently.** Desktop lists every group with its own ⋯; Portrait shows one group at a time with a segmented selector. Rows on Portrait use 17 pt text, on desktop 13. | The group structure stays as decided (decision 6). Text size follows the type scale (15 on touch). |
| C20 | **Layout is offered on phones.** Settings › Appearance shows Modern/Compact on a phone, where Portrait ignores almost all of it (touch metrics override density). | Show Layout only where the Docked arrangement can occur: desktop and tablets. Phones get Interface size (S1) instead. |

### Names (with all 16 locales in the same change)

- C6 and C7 above.
- "Hinzufügen" overflows the pinned Add tab in German (`obsidian-blue-de`
  360). P1 fixes this, since the chip sizes to its label.
- "Choose edits to copy…" in the ⋯ menu sits beside "Copy edits". Name it
  "Copy some edits…" or move it into Copy edits as a submenu.

## 5. Clutter and UX (U)

- **U1. Switches on collapsed sections.** Modern and Compact show a switch on
  every section, so eight white switches line up down the panel in
  `adjustments.png`. Show the switch only on sections with edits (when it has
  something to switch) and on an open section. Untouched collapsed sections
  show only chevron and title. The edit dot already marks edited sections.
- **U2. The section header in Portrait repeats the tab.** The selected tab
  says Light, and the header says Light again. With P4, the header row keeps
  switch, reset and ⋯ but drops the title when the selected tab already
  shows it. It keeps the title for effects with long names, which the chip
  may ellipsize.
- **U3. The Compare indicators are redundant.** While on, the chip reads
  "Original" and a pill reads "ORIGINAL" in the corner. Keep the chip; drop
  the pill in Portrait, where the chip shows.
- **U4. The mask sheet repeats the strip.** In Portrait the strip shows the
  masks and their names, and the sheet starts with a bordered card repeating
  the selected mask's thumbnail and name before its components. Start the
  sheet with the component list, and put the mask's eye and ⋯ on its strip
  thumbnail (long press for the menu, as in the strip today) or in the
  sheet's header row (P4).
- **U5. The masks panel's first block lacks structure.** Desktop shows
  "+ Radial Gradient Added · Invert", then Component opacity, Feather, Mask
  opacity, then Light. Component and mask controls run together. Put a thin
  divider between component controls and mask controls, with Mask opacity
  first in the mask group, without bringing back the old headers that
  decision 6 merged.
- **U6. Export's "Create Edit Replay…".** A secondary full-width button in the
  middle of the panel competes with Export…. Move it into the panel's ⋯ menu
  on desktop. On Android it already has the footer's replay button.
- **U7. The picker popover covers the mask list.** On desktop, New mask's
  popover opens over the floating list it came from (`mask-picker.png`).
  Anchor it to the list's left edge, opening to the left over the canvas.
- **U8. Crop handles clip at the screen edge** in Portrait and at the canvas
  edge on desktop (`crop.png`). Inset the fitted photo in Crop by half a
  handle (about 12 pt), as the desktop photo is kept 18 pt clear elsewhere.
- **U9. The selection bar in the Library** (`library-selecting.png`) packs
  "0 selected", select all, rating and flag, share, ⋯ and close into one
  pill. On phones keep count, select all, share, ⋯ and close; rating and flag
  move into ⋯.

## 6. Order of changes

Each line is one change. "Appearance" means the screenshot baselines change
and behaviour, numbers and persisted formats do not.

1. **Interface size** (S1–S6). New setting key, behaviour change. Needs the
   review-harness scale cases first. Moduwu is unchanged.
2. **Portrait space** (P1–P6, U2). Appearance plus the persisted sheet stop
   (P6, a new preference key). Moduwu: the touch `rail_item` height and a
   horizontal chip variant for the context bar.
3. **Library on touch** (P8–P11, U9). Behaviour: "Add photos" groups Import
   and Link a folder.
4. **Components** (C3, C4, C5, U1). Moduwu section header plus the
   `ui-lint` rule; appearance.
5. **Units, decimals and names** (C1, C2, C6, C7, the menu name).
   Appearance; translations in all 16 locales.
6. **Primary in the Plain Grey themes** (C8). Moduwu palette; appearance.
7. **Buttons, tiles and hints** (C9–C13, U3, U6, U8). Appearance, apart from
   the curve hint becoming a tip (a new `Tip` with its demorec clip, per
   DEVELOPMENT.md › Feature tips).
8. **Masks** (C17, U4, U5, U7, P7). Behaviour: list header and sheet start.
9. **Settings and Info** (C14, C15, C16, C18, C19, C20). Appearance; C20
   hides a row on phones.

Every change runs `cargo xtask baseline-run` before and after,
`baseline-compare` at tolerance 0, and checks Modern, Compact and Portrait
(412 and 360) plus German at 360. Then it runs the checks in AGENTS.md.
Device checks for 2, 3 and 1 on a real phone: a vertical photo, the
keyboard open for value entry, the sheet at each stop, and 120 %.

## 7. Open questions

1. **Library marks.** Did the red lines mean uneven or too-wide margins (P8)
   and the bottom buttons (P9), or something else, such as wanting the
   grid edge to edge?
2. **Context-bar chips (P1).** Is a horizontal icon-and-label chip acceptable
   for the second bar? It is the largest saving that keeps labels on. The
   alternative is labels in the tool bar only, which would change decision 2.
3. **Mask strip (P7).** Reserve its height (smaller photo, nothing covered),
   or collapse it on short photos?
4. **Interface size steps (S1).** Are the steps and per-platform limits
   right, and should first-run setup ask for it?
5. **Tab and section names (C7).** Long titles with short tabs as an approved
   pair, or short names everywhere?
6. **Plain Grey primary (C8).** Near-white primary buttons in Plain Grey
   Dark, or keep grey and accept the weaker cue?

## 8. As implemented

All nine changes of section 6 are in. Open questions, decided as proposed
until reviewed:

1. **Library marks:** read as P8 and P9.
2. **Context-bar chips:** horizontal chips (`moduwu_design::rail_chip`); the
   tool bar keeps its labels.
3. **Mask strip:** its height is reserved; the photo is fitted above it.
4. **Interface size:** the steps of S1, offered in first-run setup.
5. **Names:** long section titles with short tabs, recorded in section 8 of
   the rework plan. With labels on, the Portrait header leaves out the title
   (U2), so the two rarely show together.
6. **Plain Grey primary:** near-white (#ececec, dark text) in Plain Grey
   Dark, near-black (#1e1e1e, white text) in Plain Grey Light, as the new
   `primary`/`on_primary` palette roles; the accent stays grey.

Where the build differs from the items:

- **P4/P5:** the collapsed stop is a 16 dp handle strip for every tool. The
  Mask tab pins a header too: the mask's ⋯ and eye (U4). A tap on the
  header's empty area folds or unfolds the sheet like the handle.
- **P10:** the format badge already showed only on rendered photos; the
  radius change applies to touch layouts, since the desktop hover card nests
  in the 16 pt tile corner. A stale thumbnail keeps its refresh pill.
- **C1/C2:** mask opacities, feathers, grow, edge refine and flow show in
  percent; units moved out of labels (Watermark, Carousel, Scale,
  Temperature); Transform's degree sliders got "°". Decimals of stored
  values did not change, since a slider's decimals round what it stores.
- **C6:** every mask kind's default name is now sentence case. The v1.0
  Background migration renames to the current default, so four
  `data/formats` goldens were re-blessed.
- **C11:** the curve's gestures show in the status chip while the shown
  curve has no point of its own, rather than as a tip with a clip. The
  empty Retouch history is hidden; the preset dialog explains only an empty
  selection.
- **C13:** the quick-control rail labels its buttons on touch (Add and
  Subtract for the refinement brush); desktop keeps its tooltips.
- **C18:** Library's grid header stays where it is.
- **U9:** the phone selection bar shows Export and More labelled where they
  fit.
- **S5:** `desktop-1280x800-largest` (150 %) and `phone-360x800-largest`
  (120 %), in Plain Grey Dark and German.
