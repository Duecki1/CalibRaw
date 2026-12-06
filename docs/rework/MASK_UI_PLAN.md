# Mask UI rework plan

Status: implemented, not yet tried on a phone. Changed after use: the desktop
list keeps its thumbnail sizes from before, and so does the phone selector for
vertical photos, with lower thumbnails for wider ones; the selector's Add,
Subtract and Intersect are not pinned but follow the open mask's components: a
full-height Add, with Subtract over Intersect at its right, all one width.
Captures of the state before
(revision `0846da203`):
`~/calibraw-baselines/2026-12-06-0846da203-mask-rework-plan`.

"Overlay" here means the mask list and mask strip that float over the photo,
not the coverage tint.

## What is wrong today

| Surface | Size | Effect |
| --- | --- | --- |
| Phone strip | 84 pt tall, 92 pt reserved | At 360×800 it covers about a third of a landscape photo, and none of the selected mask's components are in view |
| Sideways phone strip | the same 84 pt of 412 pt height | Covers the photo's lower fifth |
| Desktop floating list | 176 pt wide, about 445 pt with 3 masks and 3 components | Covers the radial shape being edited; its 170×108 preview repeats what the photo shows |
| Side strip (tablet, collapsed desktop) | 108 pt wide, about 575 pt tall | 84 pt thumbnails |
| Mask tab | Two headed sections, an Invert row in each | One or two sliders per screen on small phones |
| While drawing on touch | Everything stays | Strip, Compare, tool rail and sheet sit on or around the finger |

At 360×800 the brush rail also finds no room and falls back to the sheet.

## 1. Slimmer overlays

### Phone (Portrait, sideways, tablet portrait)

The strip stops floating on the photo and becomes the Masks tab's selector at
the top of the sheet, where Retouch already keeps its tools (`ContextBar`).

```
            photo, with only Compare on it
  ─────────────────── ▬ ───────────────────
  [＋][▢][▣ ▪ ▪ ▪][▢] ...      | [＋][－][∩]     about 52 pt
  Radial gradient                ◑  ⋯  👁
  Opacity  ━━━━━━━━━━━━●  100 %
```

- Same cards and order as today (New, masks, the selected mask opened in
  place), so tap, long-press reorder, moving a component onto another mask
  and "tap the selected component for its settings" all stay.
- Mask thumbnails 60 → 40 pt, component thumbnails 44 → 32 pt.
- Add, Subtract and Intersect stay three buttons, laid side by side and
  pinned at the row's end instead of stacked in the scrolling part.
- The row scrolls to the selected component when the selection changes.
- It stays visible when the sheet is folded.
- Sideways phones put it at the top of the side sheet. A closed side sheet
  then has no mask switching, unlike today.

This removes `MaskListOnPhoto::BottomStrip`, `portrait_mask_strip_rect`, the
strip reservation in `photo_area` and `placed_photo`, and the fallback rows in
`show_sheet_mask_components`.

### Desktop floating or docked list

```
┌ 176 pt ──────────────┐
│ ▢ Distant hills    👁 │
│ ▣ Foreground       👁 │  an ordinary row, no large preview
│   ▢ Radial         👁 │
│   ▢ Brush          👁 │
│  [Add][Sub][Intersect]│
│ ▢ Sky              👁 │
│ ＋ New    ◑ ● ⧉ »     │  overlay switch and colour move here
└──────────────────────┘  about 290 pt instead of 445
```

- Remove the open mask's preview (`mask_preview`, `preview_size`).
- Rows: mask 32 → 30 pt with a 40×27 thumbnail; component 44 → 28 pt.
- Touch tablets keep finger-sized targets.

### Side strip

Thumbnails 84 → 48 pt and 64 → 36 pt: width 108 → about 72 pt. Combine
buttons show glyphs alone.

## 2. Clear the screen while drawing

One state, "a canvas gesture is running", drives every surface.

**Starts** once a finger that is using a tool on the photo has moved a few
points, so taps and the hold that shows the original do not flash the UI.
**Ends** on release, or when a second finger cancels the gesture.

Gestures: brush, refinement and object strokes; creating and dragging radial,
linear and path shapes; colour range sampling; Retouch strokes; effect
handles (lights, Tilt-Shift band). Crop is left out: its photo is already
fitted clear of the sheet.

| Hidden | Stays |
| --- | --- |
| Top bar, sheet and bottom bars | Photo, at the same place and size |
| Mask selector, Compare, brush rail | Shape handles and guides, brush ring |
| Histogram, AI update card, status chip | Coverage tint, as today |
| Desktop and tablet floating list or side strip | Docked panels |

On desktop only the floating list and side strip fade.

Rules:

- Only opacity changes (about 100 ms out, 150 ms in). Layout rects, the
  viewport and the detail render region stay, so the photo cannot move under
  the finger.
- A stroke that began on the photo keeps painting where a hidden surface was.
  Today `pointer_bounds` and `photo_control_contains` stop it there
  (`tools/masks.rs`, `tools/inpaint.rs`).
- The state is derived from the pointer and tool state every frame, so it
  cannot stick.
- It lives in a new `app/canvas_gesture.rs`, which owns the one answer every
  surface asks for.

Two related changes:

- While a mask adjustment slider is dragged, hide shape outlines and handles
  so the effect is visible. Feather and Grow keep them.
- While brush Size or Feather is dragged, show the brush ring at the photo's
  centre.

## 3. Denser Mask tab

- Invert becomes an icon toggle in the component's and the mask's heading,
  saving two rows.
- Brush: today a slider "Opacity" is followed by a switch also named
  "Opacity" that enables "Stroke opacity". Name the switch "Stroke opacity"
  and show its slider only while it is on. Saved values do not change.

## Order of work

Each step is one change that passes the checks on its own.

1. Phone selector in the sheet.
2. Desktop list and side strip.
3. Clear the screen while drawing.
4. Hide guides on slider drags, centre brush ring.
5. Denser Mask tab.

## Unchanged

Rendering and coverage, sidecars and presets, the saved preferences (list
placement, collapsed, overlay colour, sheet size), menus and mask kinds.

## Risks to check first

- An egui `Area` at zero opacity still takes presses. The gesture in progress
  is unaffected, but the fade back in must not leave invisible buttons.
- The sheet is drawn before the preview, so it reacts one frame late.
- Zoomed in, the newly uncovered part shows the fitted proxy until release.
- A vertical photo may reach under the taller sheet; judge from captures.

## Verification

- The checks in AGENTS.md, and the Android library check if `cfg` code changes.
- `cargo xtask baseline-run` before and after, in Modern, Compact and
  Portrait. Add one mid-stroke capture to the existing review states.
- On a phone: paint across the old strip area, create and rotate a radial,
  cancel with a second finger, hold for the original, fold the sheet.
- Update the Portrait mask strip rules in `docs/DEVELOPMENT.md`, and every
  locale for new strings.

## Later, if wanted

A magnifier in a top corner while a finger covers a handle or the brush.
