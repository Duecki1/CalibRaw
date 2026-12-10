# Brush rail rework plan

Status: steps 1 and 2 implemented with the proposed answers (no labels,
left side, drag on the button); step 3 deferred until it has been tried on a
phone. Captures: `~/calibraw-baselines/2026-12-10-cb3ca477a-brush-rail-before`
and `-after`. Covers the Portrait quick controls rail
(`ui/sidebar/masks/quick_controls.rs`): Brush, refinement brush, Object brush
and Color range tolerance. Retouch keeps its sliders in the sheet; see
"Later, if wanted".

## What is wrong today

Measured from the constants in `quick_controls.rs` and a capture of a Brush
component on a 1440 px wide phone (about 390 pt of photo width).

| Problem | Today | Effect |
| --- | --- | --- |
| Size | 64 × 246 pt for Brush (four 54 pt slots: a 40 pt disc and a 14 pt label, 56 pt wide) | Covers about 16 % of the photo's width, the right edge where a right-handed user paints |
| Open slider | 48 × 232 pt more, to the rail's left | With the margin, 132 pt (about 34 %) of the width is covered |
| Brush and Eraser | Two slots, the selected one a faint white disc | Half the rail shows one on/off choice, and the two states look much alike |
| Size and Feather | Icons alone, no value | A tap is needed to see the value, and a second panel opens to change it |
| Placement | Centred vertically on the right edge | Sits on the subject in the middle of the photo |
| Docs | DEVELOPMENT.md says nothing but Compare floats over the photo in Masks | The rule and the code disagree |

## How other apps do it

| App | Where the brush settings are | What they look like |
| --- | --- | --- |
| Lightroom mobile (Android, iPad) | Lower left of the image | Size, Feather and Flow as three unlabelled icons; a tap opens a vertical slider. Adobe's Android help puts the Eraser on the left side too |
| Procreate Pocket (iPhone) | Left edge by default; a preference moves it to the right | Two slim vertical sliders (size, opacity), always visible, no labels. Paint, Smudge and Erase collapse into one toolbar icon that shows the current tool |
| Infinite Painter | Main toolbar | Size and Opacity are virtual sliders: drag up or down on the button to change the value, tap it for a precise slider. On-screen readout while adjusting |
| Snapseed | No size control | Brush size follows the zoom; effects and Eraser in the bottom bar |
| Pixelmator Pro (iPad), Photoshop (iPhone) | Bottom tool options | Size behind the tool's options; Photoshop needs a second tap on the tool |
| Material 3 Expressive | Floating toolbars | Horizontal on phones, vertical "on larger screens"; must not go past the window's edge; contextual actions only |

What the phone apps share: the settings sit at the left edge, are unlabelled,
take one slim column or none, and show one mode control, not one per mode.
None puts labelled buttons in a panel over the photo.

Sources: [Lightroom for Android masking help](https://helpx.adobe.com/lightroom-cc/using/masking-mobile-android.html),
[Lightroom Queen forum, mobile brush icons](https://www.lightroomqueen.com/community/threads/i-cant-make-a-brush-mask.46844/),
[Procreate Pocket interface](https://help.procreate.com/pocket/handbook/interface-gestures/interface),
[Infinite Painter interface](https://docs.infinitestudio.art/painter/technical/interface/),
[Snapseed Brush help](https://support.google.com/snapseed/answer/6157715),
[Pixelmator Pro for iPad, repair](https://support.apple.com/guide/pixelmator-pro-ipad/pixc5f9d789e/ipados),
[PHLEARN, Photoshop on iPhone](https://phlearn.com/tutorial/photoshop-on-iphone/),
[9to5Google, Material 3 Expressive toolbars](https://9to5google.com/2025/05/18/material-3-expressive-toolbars/).
Adobe's help pages refuse automated fetches; the Lightroom row comes from the
pages' search excerpts and the forum answer, which describes Lightroom 8.1.

## The rework

```
 ┌───────────────────────────────┐
 │                     [Compare] │
 │                               │
 │                               │
 │ ┌──┐                          │
 │ │🖌│  ← tap: Brush ⇄ Eraser    │
 │ │──│                          │
 │ │◯ │  ← drag ↕: Size, tap: slider
 │ │◌ │  ← drag ↕: Feather       │
 │ └──┘                          │
 ├────────────── ▬ ──────────────┤  sheet
```

1. **One slim, unlabelled column at the lower left** of
   `photo_overlay_region`, like Lightroom and Procreate. 48 pt wide: 40 pt
   discs in 48 pt slots (Android's minimum touch target), 4 pt padding, a
   1 pt divider between groups. Brush: about 48 × 152 pt instead of
   64 × 246, roughly half the area. Anchored to the region's bottom, so it
   stays clear of Compare and of the subject in the middle.
2. **One mode button.** Brush and Eraser (and the refinement brush's Add and
   Subtract) become one toggle that shows the current mode's icon, as
   Procreate's tool button does; a tap switches. Erase is marked by the
   light disc behind it, so the state does not depend on telling two icons
   apart. Accessibility: a toggle named "Eraser" (or "Subtract subject"),
   selected while erasing.
3. **Drag a value button to change it**, as Infinite Painter does. A
   vertical drag on Size or Feather moves the value by the distance dragged,
   with the drag rules of today's `vertical_slider` (relative, snapped,
   unsnapped carry). The brush ring already shows at the photo's centre with
   the value while it changes (`claim_brush_ring`). A tap still opens the
   vertical slider, now to the column's right, for precise values; a double
   tap resets.
4. **Value on the button.** Size's circle grows with the value within its
   disc, Feather's dashed circle softens, so the setting reads without a
   tap. Only when (1)–(3) land and captures show the icons alone are
   unclear.

The Object brush (Size) and Color range (Tolerance) columns get the same
treatment; Tolerance has no ring, so its drag shows the slider's readout.

Unchanged: what the sheet leaves out while the column shows, the canvas
gesture fade, `RailPlacement`'s hysteresis, the keyboard and right-drag brush
adjustments, every stored value and its range, step and reset.

## Decisions needed

- **Labels.** AGENTS.md gives Portrait icon tools one- or two-word labels;
  they are what makes the rail 56 pt wide. Every phone app above leaves them
  out. Proposal: no labels on this column only; the name stays in the
  tooltip, the accessibility label and the slider's readout. This needs an
  exception in AGENTS.md and DEVELOPMENT.md.
- **Side.** Left, as both Lightroom and Procreate default to. Procreate has
  a preference for the right; adding one is a separate feature.
- **Drag on the button** (3) is a new interaction. It can ship later than
  (1)–(2) or not at all.

## Order of work

Each step is one change that passes the checks on its own.

1. Slim column at the lower left with the one mode button (1, 2). Drop
   `RailLayout`, `LABEL_*`, `paint_rail_label` and `short_label`; remove
   strings no other code uses from every locale.
2. Drag on value buttons (3).
3. Value on the buttons (4), if still wanted.

## Risks to check first

- Under a 48 pt slot pitch the old 360 × 800 case may now fit; check that
  `RailPlacement` neither flickers nor hides the column at that size.
- The column covers the photo's left edge instead of its right. A stroke
  that starts on the photo keeps painting under it while it fades; check
  that a stroke cannot start under it.
- A vertical drag on a button must not start a canvas gesture or move the
  sheet.
- The tone curve overlay takes the same place (`curve_on_photo`); it keeps
  priority.

## Verification

- The checks in AGENTS.md.
- `cargo xtask baseline-run` before and after, in Modern, Compact and
  Portrait, with Brush, refinement brush, Object and Color range selected,
  and once with a slider open.
- On a phone: paint, erase, switch mode, drag Size and Feather on their
  buttons, open and close the slider, fold the sheet, turn the phone
  sideways.
- Update the Portrait rules in `docs/DEVELOPMENT.md` (the column, and the
  sentence that only Compare floats in Masks) and the module comment in
  `quick_controls.rs`.

## Later, if wanted

- Give Retouch the same column instead of its Size and Feather sliders in
  the sheet, so both brushes work alike.
- A left/right preference, as in Procreate.
