# Mask UI fixes

Status: implemented 2026-12-02 as decided in section 6; section 5 describes
what was built. Follows Part 6 of [UI_REWORK_PLAN.md](UI_REWORK_PLAN.md).
Nothing here changes sidecars, presets, settings or rendering. Only the
user interface changes.

## 1. Reports

1. Desktop list: the component row's trailing controls (AI badge, ⋯, eye) are
   tiny, and making them bigger alone will not fix the row.
2. Portrait strip: the combine badge (add, subtract or intersect) covers most
   of a component's thumbnail.
3. The ⋯ / right-click menu is far too big on a phone and hard to read, on
   desktop too.
4. Mask settings are mixed up: it is hard to tell what acts on the mask and
   what acts on the component.
5. Mask previews and thumbnails only work for landscape photos, not
   vertical ones.

## 2. Findings

Each finding was checked in the code at `0693ab7c` and in the review
captures of `~/calibraw-baselines/2026-12-01-b7be1213a-audit-fixed`
(`masks-populated`, `masks-vertical`; desktop 1280×800, phones 360×800 and
412×915).

### F1. Desktop component rows have no room for their name

`list.rs`: list 176 pt wide (`LIST_WIDTH`), 6 pt margin, 10 pt component
indent, so a component row is 154 pt wide. In Modern it is 26 pt tall, so
the eye and ⋯ are 20 pt squares (`edge = height - 6`). Before the name the
row spends 44 pt (`NAME_LEFT`: combine sign + kind icon). After it come a 10 pt
"AI" badge, ⋯ (selected row only) and the eye. That leaves the name about
45 pt, which is why the capture shows "Select…" and "Radial gr…". Bigger
buttons would take the name's space. The row shows too many things.

- The AI badge repeats what the kind icon says (Subject, Sky, People and so on).
- ⋯ repeats the right-click menu. On desktop it appears only on the selected
  row, so the row's layout changes when the selection changes.
- The three Add/Subtract/Intersect buttons below share 154 pt, which is
  ~50 pt each, so `combine_button_width` drops their labels in every locale.
  What remains are three coloured glyphs on 26 pt tiles.

### F2. Combine mode has four visual languages, and colour means two things

| Place | Add | Subtract | Intersect |
|---|---|---|---|
| Desktop component row (`list.rs` `component_row`) | `+` (Icon::Plus), text colour | `−` | `∩` |
| Panel header (`properties.rs` `combine_icon` / `combine_past`) | `+` and the weak word "Added", which is a hidden dropdown | `−` "Subtracted" | `∩` "Intersected" |
| Add buttons (`kind_picker.rs` `combine_button`) | unite-square glyph, **green** | subtract-square, **red** | intersect-square, **blue** |
| Strip card badge (`mod.rs` `paint_card_badge`) | white unite-square on **green** | on **red** | on **blue** |

On the photo, colour means something else. The Auto overlay and the handles
colour each component by its *index* (`MASK_COMPONENT_COLORS`: blue, coral,
green, yellow, …; `overlays.rs:151`, `overlay.rs:32`), and the brush's
erase cursor is red (`MASK_SUBTRACT`). So an added second component shows
coral on the photo with a green "add" badge in the strip, and blue means
Add on the photo but Intersect on the buttons. The component colour never
appears in the list or strip, so nothing connects a tint on the photo to a
row. The user's phone screenshot shows this: red-pink coverage, green
badges.

The panel's mode control is weak text that opens a menu
(`combine_menu`). Nothing marks it as a control.

### F3. The strip badge covers the component

`thumbnails.rs`: a component thumbnail is 44×30 pt. The combine badge
(`badge_metrics` Submask) is 22×16 pt in its bottom-right corner: half its
width and more than half its height. Coverage often sits there. On touch,
cards have no visible names: "a card's name is its tooltip"
(`mask_thumbnail_card`, `component_thumbnail_card`), and touch has no
hover. In the strip, a component can only be told apart by a 44×30
thumbnail that is mostly badge.

### F4. The menu combines two targets and repeats the panel

On Portrait the Mask tab's ⋯ (`strip.rs` `show_sheet_mask_components`)
puts the component's full menu above the mask's full menu in one sheet:
2 × (Rename, Enabled, Duplicate, Invert, Duplicate & Invert, Copy, Paste,
Delete) is 16 rows of 48 pt plus 6 dividers and two small grey labels. The
sheet reaches its 90 % height cap (`SHEET_MAX_HEIGHT_FRACTION`) and scrolls,
and identical rows under two small labels are easy to confuse. Material's
guidance is that a sheet with few items opens fully visible and that tall
sheets should not open at full screen. The 48 pt rows are the standard
target size (Android: 48 dp). The problem is the number of rows, not their
size.

Other problems in both menus (`menus.rs`):

- **Enabled** repeats the eye on the row and in the sheet header.
- Component **Invert** repeats the panel's Invert switch.
- **Duplicate** and **Copy …** share `Icon::Copy`.
- Names: "Copy Mask Group", "Paste Mask Group", "Delete mask group",
  "Copy Component" mix title and sentence case and use "mask group", which
  section 8 of the rework plan does not list. The approved names are Masks
  and Component.

### F5. Settings are spread out

| Setting | Mask | Component |
|---|---|---|
| Enabled | row eye, sheet-header eye, menu | row eye, menu |
| Invert | **menu only** | panel switch, menu |
| Combine mode | n/a | hidden "Added" dropdown, chosen once by which Add button |
| Opacity | "Mask opacity" slider | "Component opacity" slider |
| Name | menu → Rename | menu → Rename, panel header shows it |

Decision 6 of the rework plan (2026-11-30) merged the Component and Mask
headers into one flat block. The panel now shows "Component opacity",
"Feather" and "Mask opacity" in a single column separated only by a divider
(phone screenshot), and nothing names which object each group belongs to.
Mask invert has no switch, but component invert does.

### F6. Vertical photos are cropped out of every preview

`paint_mask_cover_thumbnail` fills its rect by cropping the photo
("cover"). The rects are fixed landscape shapes:

| Where | Shape | Part of a 2:3 photo's height shown |
|---|---|---|
| Desktop open-mask preview (`PREVIEW_ASPECT`) | 1.75 : 1, 80–140 pt tall | 38 % |
| Desktop rows, strip cards, collapsed list | 3 : 2 | 44 % |
| Strip component cards | 44×30 | 44 % |

In `masks-vertical` (desktop) the selected mask's radial sits in the lower
third of the photo and does not appear in its own preview. The phone
captures show the same: grey middle bands. The coverage textures already
contain the whole photo (`thumbnail_fit_size` letterboxes it into a square),
so only the painting crops.

Note: "portrait" can also mean CalibRaw's phone layout. Section 4
covers both readings. F3 and F4 are the Portrait-layout problems.

## 3. What others do

- Lightroom (mobile and Classic) creates components with **labelled Add and
  Subtract** actions on the mask. Intersect is not a third button: Classic
  offers it by holding Alt/Option on Add or Subtract, or in the context menu,
  and a long-open feature request asks for a dedicated button. Lightroom
  mobile manages masks and components from a ⋯ on each item and a long-press
  menu.
- Android: 48 dp targets 8 dp apart. The visible icon can be smaller than
  the target.
- WCAG non-text contrast, already cited in the rework plan: state must not
  depend on colour alone. Here, mode is shown by colour on the buttons and
  badges.

## 4. Principles for the changes

1. **One visual language for combine mode.** The unite/subtract/intersect
   squares in the mode's colour, everywhere a mode shows.
2. **One place per setting, grouped by owner.** The panel has a Component
   section and a Mask section, each with its own heading, eye and menu.
3. **Rows show identity, not tools.** A row shows mode, kind, name and its
   eye. Its other actions are in its menu and the panel.
4. **Previews show the whole photo.** Fit it, do not crop it.
5. **Name the three operations.** A new user must see that a mask can add,
   subtract and intersect without hovering anything.

## 5. Changes, as built

None changes edit data. All keep undo, clipboards, limits (32 masks, 64
components), drag reordering, accessibility labels and dismissal.

### C1. Vertical photos fit in previews and thumbnails (F6)

`paint_mask_cover_thumbnail` fits the whole photo in its slot and never
crops it. The open mask's preview takes the photo's exact ratio
(`preview_size`): as wide as the list, up to 200 pt tall, and narrower and
centred beyond that, so a vertical photo shows no bars. Only ratios beyond
2:5 and 5:2 are fitted with bars. No dark fill sits under a photo, where it
showed as a rim along its edge. Every smaller thumbnail
takes the photo's exact ratio (only shapes beyond 2:5 and 5:2 get bars).
Desktop rows hold a fixed area (`thumbnail_size`: 60×40 for 3:2, 40×60 for
2:3). The Portrait strip holds a fixed height, a vertical photo's, for
every photo (`strip_thumbnail_size`): mask cards 60 pt tall and component
cards 44 pt, so a 3:2 photo's are 90×60 and 66×44. A strip card is as wide
as its thumbnail, and the strip is 84 pt tall
(`PORTRAIT_MASK_STRIP_HEIGHT`). The side strip (C7) turns that by 90
degrees around larger thumbnails, as it has the canvas's height to fill:
they are 84 pt and 64 pt wide (84×56 and 64×43 for 3:2), and the strip is
108 pt wide (`SIDE_MASK_STRIP_WIDTH`).

### C2. One combine-mode language (F2)

Component rows, strip cards and the Add/Subtract/Intersect buttons draw the
mode with `paint_combine_glyph`: the Phosphor square glyph in
`mask_combine_color`. The first component shows no mode. The mode colours
stay (decision 4). The component colours on the photo are unchanged.

### C3. Desktop component row and the combine buttons (F1)

- A closed mask's row is as tall as its thumbnail
  (`closed_thumbnail_area`: 60×40 in Modern, 54×36 in Compact, 72×48 on
  touch, for a 3:2 photo; up from 30×20). The list's last row and the
  preview's name bar keep their height. Names in the 176 pt floating list
  truncate sooner.
- Component row: a coverage thumbnail of the component in the photo's
  ratio (`component_thumbnail_area`: 54×36 in Modern, 48×32 in Compact,
  66×44 on touch, for 3:2), its mode glyph on the thumbnail's corner as on
  the Portrait strip's cards, then the name and the eye. The kind icon
  gave way to the thumbnail. The AI badge and the row's ⋯ are
  gone. The menu opens with a secondary click and from the panel's
  component heading. Eyes in desktop rows take the full row height and
  28 pt of width; the glyph keeps its size. Names now fit the docked
  column ("Radial gradient", "Linear gradient").
- Add, Subtract and Intersect stay three buttons (decision 1), and each
  always shows its name (`AddComponentStyle`). The name sits beside the
  glyph where all three fit, under it where that fits (the floating list in
  English), and otherwise each mode gets its own row (the floating list in
  German). In the Portrait strip (`StripTiles`), New mask is a 60 pt
  square, and the three combine buttons stack in a 44 pt wide column as
  tall as the cards; the side strip (C7) stacks them in 30 pt rows as wide
  as the cards, under a New mask tile as wide as them and 44 pt tall. A
  name shows beside its glyph only where all three
  fit and vanishes otherwise, staying the tooltip and accessible label.

### C4. Strip: mode between cards (F3)

The large badge in the thumbnail's lower right is gone. A later
component's mode glyph sits on its thumbnail's top-left corner, centred on
the corner on an opaque disc of the panel colour and drawn over the
selection ring, so it reads over any photo and covers only a corner of it. The panel's component heading names the
selected component on touch.

### C5. Panel: Component and Mask sections (F5)

- **Component** heading: name (the Fullscreen hint as its tooltip), ⋯
  component menu, eye. Then Add | Subtract | Intersect as a segmented
  control for every component but the first (replacing the hidden "Added"
  dropdown), Invert, Opacity, then the kind's controls.
- **Mask** heading: name, ⋯ mask menu, eye. Then Invert (new
  `MaskPropertyAction::ToggleMaskInvert`, the same edit the menu made) and
  Opacity.
- In the Portrait sheet the component heading is the pinned header row. The
  Mask tab's single ⋯ that combined both menus is gone.
- The desktop panel title is the tool name, Masks, as in the rail. The
  mask's name heads its section.
- Slider ids (`"Sub-mask opacity"`, `"Mask opacity"`) are unchanged.

### C6. Shorter, per-target menus (F4)

Each menu titles itself with its target's name (the sheet's header on
touch) and holds Rename…, Duplicate (`STACK_PLUS`), Duplicate inverted,
Copy and Paste for its target, and Delete. Enabled and Invert are gone
(decision 3); the eyes and the panel's switches remain. `MaskStripEdit`
lost its two invert edits. Renamed strings, in all 16 locales: "Copy mask",
"Paste mask", "Copy a mask first", "Delete mask", "Delete mask?",
"Delete the mask “{name}”?", "Rename mask", "Copy component",
"Paste component", "Duplicate inverted". Removed as unused: "Delete
Group", "Added", "Subtracted", "Intersected", "Component opacity", "Mask
opacity", "Enabled".

### C7. The collapsed desktop list is a side strip

Collapse, in the desktop list's last row, turns the docked column or the
floating list into the Portrait strip turned upright (`MaskListOnPhoto::SideStrip`):
Expand, New mask, then the mask cards top to bottom, the open mask's card,
component cards and combine buttons on one tinted surface. It floats over
the canvas's right edge, as tall as its cards up to the canvas. Expand
returns the list to where it was placed. The list also shows as the side
strip while its placement has no room. The kind pickers open left of it.
It replaces the 64 pt column of small thumbnails.

Placement and the collapsed state are saved in the settings
(`mask_list_placement`, `mask_list_collapsed`). Android starts collapsed,
so a tablet shows the side strip until the list is expanded; phones never
show the desktop list.

## 6. Decisions (2026-12-02)

1. Keep three Add / Subtract / Intersect buttons rather than one "Add
   component": a new user has to see all three. They are labelled instead.
2. Separate Component and Mask sections: done, as recommended.
3. Enabled and Invert leave the menus.
4. The overlay colour controls stay where they are. The combine-mode
   colours stay, too. Whether the photo's component colours (blue, coral,
   green…) should stop clashing with them is still open.
5. "Portrait" meant the phone layout (C3–C6). C1 (vertical photos) was done
   too, as it was part of the plan.

## 7. Verification

- Per change: `cargo xtask baseline-run` before and after,
  `baseline-compare` at tolerance 0, and a review of `masks`,
  `masks-populated`, `masks-docked`, `masks-vertical`, `mask-picker`,
  `mask-brush`, `mask-curve` in Modern, Compact, Portrait phone (360, 412,
  360-largest), German and a light theme. List the expected changes.
- The usual checks from AGENTS.md, including `ui-lint`.
- On an Android phone with a vertical photo: create Subject, subtract a
  brush, intersect a radial, reorder components, open each menu, use Back
  to dismiss, undo through all of it. Do the same on a tablet (touch desktop
  list).
- Accessibility: the eyes keep "Disable {name}", the mode control reports
  its value, and cards keep their names.
- No render-parity or format fixtures are affected (no rendering or file
  changes).

## 8. Not in this plan

- Overlay colour per mask (Part 11).
- How a width-fitted vertical photo sits under the Portrait sheet and strip.
  It is the same in every tool, not mask-specific.
- Changing component colours from index-based to stored per component, or
  showing them in the list (decision 4).
- The older "mask group" wording in tips and the People messages
  (`tips.rs`, `ai/people.rs`, `properties.rs`), which this change did not
  touch.
- iOS.

## Sources

- Adobe, [Manage masks in Lightroom (mobile)](https://helpx.adobe.com/lt/lightroom/mobile/masks-and-selective-adjustments/manage-masks-in-lightroom.html), [Masking in Lightroom for Android](https://helpx.adobe.com/lu_en/lightroom-cc/using/masking-mobile-android.html), [Masking in Lightroom for iOS](https://helpx.adobe.com/in/lightroom-cc/using/masking-mobile-ios.html), [Lightroom Classic masking](https://helpx.adobe.com/lightroom-classic/desktop/process-and-develop-photos/masking.html)
- Fstoppers, [Everything you need to know about Lightroom masking, part 2](https://fstoppers.com/lightroom/everything-need-know-about-lightroom-masking-part-2-590123) (Alt for Intersect); Adobe community, [Add an Intersect button next to Add and Subtract](https://community.adobe.com/feature-requests-676/p-masking-add-an-intersect-button-next-to-add-and-subtract-665853)
- Material Design, [Bottom sheets](https://material.io/components/sheets-bottom) and [Material 1 bottom sheets](https://m1.material.io/components/bottom-sheets.html)
- Google, [Touch target size](https://support.google.com/accessibility/android/answer/7101858)
- W3C, [Non-text contrast](https://www.w3.org/WAI/WCAG22/Understanding/non-text-contrast.html)
