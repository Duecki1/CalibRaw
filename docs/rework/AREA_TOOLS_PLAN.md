# Area tools: Remove and Refine beyond the brush

Status: implemented for Remove and Refine. The People tool, history names
for selection strokes, and areas for Clone, Heal and skin retouch are later
changes (see [Later](#later)).

Remove and the Subject/Background **Refine** brush used to be paint-only.
Both now pick their area with Brush, Object and Radial. Remove adds
**Freeform**, a lasso drawn in one stroke. Refine adds the mask tool's
**Path**, placed point by point with handles, and Linear. One reusable **area** engine
builds them, so later tools (skin retouch, Heal or Clone with shapes) use the
same code instead of adding their own brush.

## Decisions

1. Remove does not get Linear: a linear gradient selects half the photo.
2. Remove picks a **draft** and fills it on **Remove**. The brush goes
   through the draft too, so every tool works the same way.
3. Clone and Heal stay brush-only.
4. Old files load in the new version. Nothing is written for older app
   versions: they ignore Refine areas and selection strokes.

## Core idea: an area is a list of mask components

```
Area = ordered [MaskComponent]   (combine Add / Subtract / Intersect, invert, opacity)
```

An area is a mask without adjustments: the same components, `MaskGeometry`,
rasterizer, combine fold and handles. The first part always adds.

**Area parts use native normalized coordinates**, radial and linear parts
included. They follow the photo's content the way the subject mask and
Remove patches do, and are never placed in the lens-corrected image. The
preview draws them, and reads the pointer for them, through the lens
projection, so what the overlay shows is what gets filled or refined (Remove
also fills a thin fringe around an object).

| Consumer | Kinds | Reads the area as | Evaluated |
| --- | --- | --- | --- |
| Remove | `REMOVE_AREA_KINDS`: Brush, Object, Path (drawn with Freeform), Radial | A binary native-pixel `RemoveMask`: coverage ≥ 0.5, objects with their fringe | Once, when the fill job starts |
| Refine | Brush (its own dabs), `RefineArea::KINDS`: Object, Path (drawn with Path), Radial, Linear | Combined into the subject probability, in stroke order | Live, every rasterization |

## Core (calibraw-core)

- `pipeline/masks/area.rs` owns the combination of components.
  `combine_components` moved there from `rasterize_layer_coverage_with_sampling`
  with the same float order. It removes duplication: masks, `Area` and Refine
  all use it. `Area { parts }` keeps the first part additive and rasterizes a
  native region (`Area::coverage`). `RegionCrop`/`MaskGeometry::crop` was
  extracted from `cropped_for_region` for the same reason.
- **Refine:** `SubjectRefinement.areas: Vec<RefineArea { after_stroke, part }>`
  is left out of files while empty. `refine_subject_probability` applies the
  brush strokes as signed deltas and each area at its place among them. With
  no areas, the old single-delta path runs, so existing edits are unchanged
  (render parity confirms it). Object areas are content dependencies
  (`ObjectSource::Refinement`) and are segmented again when the image
  changes. Their masks are saved as mask assets through `refine_asset_refs`.
- **Remove:** `RemoveStroke.area` is `RemoveArea::Brush(RemoveBrushStroke)`
  or `RemoveArea::Selection { kind }`. A selection stores only its kind,
  which names it. What was filled is recorded in its patches' alpha, and
  nothing ever re-runs Remove from a stored selection. A brush stroke saves
  exactly as before; a selection adds `area` beside an empty `brush`.
  `RemoveSelection::into_target` turns a brush or an area into a
  `RemoveTarget`, the stroke to store and the mask to fill:
  - A draft made only of added, full-strength brush parts fills and saves as
    a brush stroke (`rasterize_remove_brush`).
  - Any other area: a 1024 px whole-image pass finds the bounds. The bounds
    are rasterized at native resolution, in chunks, and thresholded.
  - The fill covers exactly what was drawn, and beside an added object also
    its fringe, 0.25% of the photo's shorter edge
    ([measurements](DENOISE_REMOVE_MODELS.md#object-fringes-and-specks)).
    Subtractions cut exactly, and leave no fringe around what they cut.
  - The model sees a mask 1–12 px wider than the fill
    (`RemoveMask::inference_context`).
  - `plan_remove_passes` fills each separate spot in passes of its own. A
    selection's speck of at most 16 px within 64 px of a larger spot joins
    that spot's pass; a painted stroke's spots never do.
- Validation checks Refine areas (count, kind, combine, ordered
  `after_stroke`, opacity) and selection strokes (kind, no retouch). The
  people analysis fingerprint hashes a selection by its kind and its patches'
  alpha.

## App (calibraw-ui)

- `app/area_tool.rs`: `AreaTool`, `AreaOwner { Remove, Refine }`,
  `AreaPointer` and `AreaToolAction`, applied by
  `apply_area_tool_actions`. `AreaOwner::tools` lists each owner's tools.
  Their kinds differ, so `AreaOwner::tool_of` names the tool a part was made
  with. Freeform and Path both make Path parts, and an owner offers one of
  them. A new consumer gets the lasso by listing Freeform in its tools; the
  lasso, its closing (`lasso_path`) and its drawing do not depend on the
  owner. Masks keep their own Path tool. The geometry editors it shares with the mask
  tool moved to `app/geometry_edit.rs` (removes duplication).
- Object selections address `ObjectTarget::Edit(ObjectSource)` or
  `ObjectTarget::RemoveDraft { part }`. If a running job's part changes, the
  part is segmented again. If the part was taken back, the job's result is
  dropped.
- Remove: `inpaint.draft: Area`. `commit_remove_draft` fills it and clears it
  only once the fill succeeds; a cancelled or failed fill keeps it. Also
  `undo_remove_draft_part` and `cancel_remove_draft`. A second finger
  restores the draft as it was before the gesture.
- Refine: `masks.refine_tool`, `refine_pointer` and `selected_refine_area`.
  Refine reaches the area tool through `MaskToolAction::Refine`.
- An Object part adds nothing to its area until its selection arrives, so
  the preview tints the prompt painted for it meanwhile
  (`object_prompt_coverage`), in the mode's colour, for both owners. The
  Remove draft tint and the prompt tint share one overlay painter.
- `ui/preview/tools/area.rs` reads the pointer and draws the draft tint, the
  held part's handles (shared with masks through `shape_guides.rs`), the
  lasso and the brush ring. A Freeform part shows its outline only: a lasso
  has up to `MAX_PATH_POINTS` points, too many to edit one by one. A Path
  part shows its points and handles. A press adds a point to the selected
  path (Alt/Option-drag a point for handles), or starts a new path when none
  is selected or the selected one is of the other mode.

## UI

The tool picker, `ui/components/area_tool_picker.rs`, shows labelled Phosphor
icons across the row (`PAINT_BRUSH`, `CURSOR_CLICK`, `LASSO` for Freeform,
`PEN_NIB` for Path, `CIRCLE_DASHED`, `LINE_SEGMENT`). Remove and Refine both use it.

- **Remove panel** (every layout): the picker, Add/Subtract, then a section
  named after the tool with Size (Brush and Object only) and Opacity, then
  the stroke history. On Portrait it sits at the top of the sheet, inside the
  part the sheet reveals; the context bar keeps its one row.
- **On the photo while a draft exists:** a pill at the bottom centre with
  Undo, Cancel and **Remove**, the screen's one primary button. It moves
  above Compare and fades during canvas gestures. Enter fills the draft and
  Escape drops it. How to start with a tool shows in the status chip.
- **Refine card:** the picker, Add/Subtract subject, Size (Brush, Object),
  Feather and Flow (Brush), and the list from `SubjectRefinement::items`,
  newest first. An area row shows its handles when selected. Brush strokes
  are listed as runs: a run ends where the mode changes or an area was made.
  Selecting a run picks the Brush, and every row can be deleted. The quick
  controls rail follows the tool: mode always, size for Brush and Object,
  feather for Brush.

## Checks

- `data/formats/sidecar/area-tools.json`: a brush stroke saved as before, a
  selection stroke, and Refine areas including an Object area with its mask
  asset.
- `data/render-parity/scene/subject-refine-areas.json`: a Radial, a Linear
  subtraction and a Path area among refinement strokes. Every existing
  case is unchanged.

## Later

- **People** in Remove: the people analysis fingerprint hashes the Remove
  strokes, so a People part needs that dependency broken first.
- History rows name selection strokes by their kind.
- Clone and Heal on areas, then skin retouch, an area consumer that defaults
  to People → Face & neck and Body skin.
- Refine areas use the Draft render tier while a handle is dragged; measure
  the extra full-raster pass per area against Android's mask atlas budget.
