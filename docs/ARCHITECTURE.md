# Architecture

This document records what each part of CalibRaw owns, which dependencies are
allowed, how the allowed graph is enforced, and the threading contracts that
background work follows. Update it in the change that alters a boundary.

## Crates and ownership

| Crate | Owns | May depend on | Must not depend on |
|---|---|---|---|
| `calibraw-core` | Image and edit models, colour mathematics, geometry, parameter validation, RAW/rendered loading, sidecars, edit packages (`sidecar::package`, a sidecar with the LUT and imported fonts it uses), mask coverage at export size (`MaskOutput`), presets, the LUT library, the linked LUT folder and `.cube` parsing (`luts`), thumbnail cache | std, decoding and serde crates | any other CalibRaw crate, egui/eframe |
| `calibraw-gpu` | Headless devices (`device`), adapter memory queries (`memory/`), GPU resource planning, WGSL composition, processing passes, readback, tiled export and file encoding | `calibraw-core`, wgpu, naga_oil; in `memory/`, the platform APIs under wgpu (`windows` DXGI, `ash`, `objc2-metal`) | UI crates, egui/eframe |
| `calibraw-ai` | AI configuration and device capabilities (`config`), ONNX Runtime loading, its WebGPU plugin, the automatic packages and a runtime bundled by a packager (`runtime/`), where sessions run (GPU if they fit in free memory, else CPU), CPU memory admission, CPU fallback, GPU failure handling and platform and provider quirks (`placement/`), the model table, downloads and installation (`registry/`), the session slot (`slot`), the job worker (`jobs`), each model's measured run times (`run_times`), how well each AI quality suits the device (`suitability`), model-specific pre/postprocessing (`models/`) | `calibraw-core`, `calibraw-gpu` (denoise/remove render paths) | UI crates, egui/eframe |
| `calibraw-ffi` | C ABI and the Android JNI bridge: storage, pickers, export publishing, notifications, replay encoder | `calibraw-core` (sidecar types), jni, android-activity | processing crates, UI crates, egui/eframe |
| `calibraw-ui` (lib `calibraw`) | Application coordination (`app/`), views (`ui/`), presentation-independent services (`services/`), preview presentation, platform capabilities and OS services (`platform/`) | all crates above, eframe/egui, `moduwu-design`; in `platform/`, the OS crates (`calibraw-ffi`, `rfd`, `trash`, `zbus`, `wayland-client`, `x11rb`, `xkbcommon-dl`, `windows-sys`, `objc2` AppKit bindings, Discord IPC, loggers) | — |
| `calibraw-cli` | Headless develop export and merges, white-balance and Camera match diagnostics | `calibraw-core`, `calibraw-gpu` | UI crates, egui/eframe |
| `xtask` | Repository tooling: architecture checks, line counts, baselines, Android build helpers, icons | std and tooling crates | product crates |
| `moduwu-design` (separate repository) | Reusable egui tokens, themes, controls, frames and responsive helpers | egui | any CalibRaw crate |

Application services start as modules (`calibraw-ui/src/services/`) and become a
crate only when a second real caller or dependency ownership justifies it.

### Enforced boundaries

`cargo xtask arch-check` runs in CI. Each rule inspects the package's resolved
normal and build dependency graph for every target platform
(`cargo tree -e normal,build --target all`) and fails if `cargo tree` itself
fails, so a lockfile or network error is never read as "dependency absent".

| Package | Forbidden in its graph | Since |
|---|---|---|
| `calibraw-core` | `calibraw-gpu`, `calibraw-ai`, `calibraw-ui`, `calibraw-ffi`, egui family | baseline |
| `calibraw-gpu` | `calibraw-ai`, `calibraw-ui`, `calibraw-ffi`, egui family | rework step 4 |
| `calibraw-ai` | `calibraw-ui`, `calibraw-ffi`, egui family | rework step 4 |
| `calibraw-ffi` | `calibraw-gpu`, `calibraw-ai`, `calibraw-ui`, egui family | rework step 4 |
| `calibraw-cli` | `calibraw-ui`, `calibraw-ffi`, egui family | rework step 4 |
| `moduwu-design` | any `calibraw*` package | baseline |

Source rules (in code; comments and strings are ignored):

- `crates/calibraw-ui/src/services/` must not use `egui`, `eframe` or
  `egui_wgpu`, since a module cannot be held to a narrower dependency set than
  its crate by Cargo.
- `calibraw-ai`'s `models/`, `registry/`, `jobs.rs` and `slot.rs` must not use
  `target_os`: they read `config::AiCapabilities` (what the device can do) and
  `placement::quirks` (platform bugs) instead.
- `crates/calibraw-ui/src/` outside `platform/` must not use `target_os`,
  `calibraw_ffi`, `rfd`, `zbus`, `wayland_*`, `windows_sys`, `x11rb`,
  `xkbcommon_dl`, `objc2*`, `winit`, `env_logger` or `android_logger`: UI code reads
  `PlatformCaps` and calls `Platform`.
  `cargo xtask cfg-ratchet` does not count `platform/` either.

"egui family" is egui, egui-wgpu, eframe and egui-winit. Add a rule in the
change that establishes a boundary, not in advance.

### Decoupling decisions

- GPU processing is headless. `RawGpuPipeline::output_view` exposes the display
  output; `calibraw-ui` registers it with egui (`app::preview_texture`).
- The Android bridge wakes the UI through a plain callback (`attach_ui`), not
  an `egui::Context`.
- Export destinations are explicit: `ExportTarget::File` is written beside the
  path and renamed into place; `ExportTarget::NewFile` (desktop batch and
  carousel exports) is moved into place without replacing anything, taking the
  next free `{stem}-N` name; `ExportTarget::Descriptor` (Android MediaStore)
  carries an open `File`, shared with the publication state through `Arc`.
  Its path is only a publication token: the worker duplicates the file and
  is its sole writer/seeker, without reopening a proc path and rechecking
  storage permissions. Intermediates use a caller-chosen staging directory.
  An Android export to a Storage Access Framework folder (beside the photo, or
  a picked folder) is rendered as a `File` in the app's cache and copied in
  once finished, because a provider may hand out a pipe that cannot seek.
- An export keeps its intermediates (the linear raster a geometry export
  resamples, the raster a JPEG XL or carousel slide encoder compresses, a JPEG
  XL codestream awaiting its container) in memory while they fit an eighth of
  the device's RAM (`IntermediateMemory`), and stages larger ones beside the
  output. A single JPEG holds no raster: its rows are compressed as they
  arrive. Without geometry, the second band that lets rows be encoded while
  the next band renders is reserved from the same allowance.
- A carousel export (`ExportFiles::Carousel`) renders a window of the output
  raster once, with the photo's geometry unchanged, and cuts its encoded rows
  into one file per slide (`SlideWriter`). Sharpening runs on the whole window,
  so slides continue each other pixel for pixel; a watermark is placed on every
  slide, each as its own frame. Its switch and placement belong to the open
  photo and are not saved in the sidecar.
- A mask export (`export_mask_pngs`, `export/masks.rs`) writes each mask as a
  16-bit greyscale PNG of linear coverage that lies pixel for pixel over a
  full-size export without resize or frame. The coverage is computed on the
  CPU in strips (`MaskOutput`): the mask is rasterized in source space as the
  preview does, then sampled through the export's inverse geometry, so no GPU
  work and no rendered photo is needed. Files go through the export's staged
  targets, so a cancelled or failed export leaves none behind.
- An edit file (`.calibraw-edit`, `sidecar::package::EditPackage`) is a ZIP
  archive of a manifest, the photo's sidecar as saved, its LUT and its
  imported fonts; a resource the exporting device lacks is listed as missing.
  It is built and read in calibraw-core without UI types, so a transfer to
  another device can send the same file. A read treats it as untrusted: the
  file, every member and the manifest have size limits, member names must be
  relative without `..`, a LUT must hash to its id, and a newer format
  version is refused. A bare `.calibraw` sidecar is read as a package of the
  sidecar alone, a kept copy (below) as one for the photo it was kept for.
- An open photo's edits grow from those its sidecar held when it was opened
  (`sidecar::KnownEdits`, compared by the header's edit fingerprint). A save
  that finds other edits there, from another device through a synced folder or
  another window, first copies that sidecar to
  `<photo>.conflict-<16 hex digits>.calibraw` beside the photo and then
  replaces it; when the copy cannot be written, nothing is replaced. Sidecars
  from v1.4 and older have no fingerprint, so a change from one such sidecar
  to another goes unnoticed. The library's own writers (reset, paste, import)
  replace the edits on purpose and do not check.
- The library edits photos without decoding them. What a first open takes from
  the file, and a paste, preset or film did not set, stays open in the sidecar:
  the automatic lens correction (`LensSource::Automatic`) and the detail
  defaults of the photo's camera and ISO (`ExposureParams::detail_pending`).
  Whatever decodes the photo next settles them (`lens_to_open`,
  `LensEditState::requested_correction`, `LoadedRaw::settle_detail`), and
  opening it saves the result.
- A batch edit (`sidecar::BatchEdit`) names changes instead of a photo to take
  them from, and is applied like a paste or preset (`EditTransfer`). It changes
  what the photo opens with, so a photo without edits first gets the camera
  profile and preset for new photos. That profile may not fit the photo's
  camera, which its next open checks (`EditState::camera_profile_unchecked`).
  A closed photo it leaves as it was, such as
  a JPEG under AI denoise, is not saved.
- A photo can have several independent edits: its own in `<photo>.calibraw`, and
  those of its virtual copies in `<photo>.vc<number>.calibraw`, ordinary
  sidecars of the same layout, whose AI results are named the same way
  (`sidecar::virtual_copy`). A copy exists as long as its sidecar does, so
  resetting one never removes the file, and versions of CalibRaw without
  virtual copies still find the photo's own edits. XMP describes the photo
  file, so it belongs to the photo's own edits and a copy's review is in its
  sidecar only. Functions that read or write edits take a `PhotoFile` or a
  `LibraryPhoto`, which name the photo and the version; functions about the
  photo file take its path or URI. Renaming, moving or deleting a photo takes
  every version along; deleting a copy leaves the photo and its other edits.
  Which photo and version Develop has open is
  `PersistenceState::sidecar_target`; `DevelopState::current_path` is only
  the file it was read from.
- Develop saves the history of each version inside its sidecar
  (`sidecar::history`, schema 23 when present). Older versions reject that
  schema. The fork also wrote history in schema 19. Only a schema 19 file
  with a history payload needs this migration. Upstream schema 19 files
  without history keep the usual minimum version for their adjustments.
  `edits` remains the current state. Undo and redo both begin at the
  step next to it. Each step is a sidecar without history or snapshots and
  inherits unchanged masks and retouch data from the nearer state. Snapshots
  remain separate. A new virtual copy starts at the copied edit with a fresh
  history. Sharing an edit package excludes history. Sharing the sidecar
  itself includes earlier edits, even retouches later removed.
- The save worker records at most 256 steps. A new edit on a constrained
  device retains up to 128, but simply navigating a longer history keeps it.
  The nearer steps on each side take priority within 64 MiB of history,
  128 MiB for its decoded images and the remaining space up to 128 MiB for
  the file. Current edits and named snapshots take precedence. A missing or
  unusable step cuts off that side at the gap. Both truncation on save and
  incomplete recovery are reported. An incomplete load skips automatic
  rewriting and treats the original as a conflicting edit on the next save.
  A migration that would trim the old archive fails before replacing it.
  Clear history in a step's context menu
  removes both stacks after confirmation and keeps the active edit and all
  named snapshots. The history revision participates in
  conflict checks independently of the edit fingerprint.
- A document load waits off the UI thread for any previous save of that
  version. The load worker restores the steps and computes their labels.
  Installing the photo also installs its history before a migration can
  queue another save. Switching profiles still starts a new history. A
  desktop close with writes pending defers closing until those writes finish.
  A failed write retains its revision and pauses the queue until resolved.
  Reopening that version waits for a successful retry or explicit discard.
- Snapshots, states of an edit the user saved by name, are a section of the
  sidecar (`sidecar::snapshots`), so they go where the photo's edit goes. Each
  holds a complete sidecar document, which is validated and migrated like one
  when the snapshot is read; one that cannot be read fails alone, and an entry
  that is no snapshot stays in the file unlisted. Until then the document stays
  JSON text, so holding, saving and freeing snapshots costs little on any
  thread. Long strings, in practice the images of masks and Retouch, are stored
  once for all snapshots. Every writer of an existing sidecar keeps its
  snapshots: a save, a rating, a paste, an import and a reset, which leaves the
  file while it has any. Where the sidecar of the open photo is gone, its next
  save or rating writes the snapshots it knew again, and it is saved before a
  reset or an import lets go of it. An edit file carries none. A sidecar with
  snapshots has at least schema 17, which versions that would drop them refuse;
  without snapshots the schema stays what the edit needs. The open photo's changes
  (`SnapshotChange`) are numbered and go with its saves, which apply them to the
  snapshots found in the sidecar, so those another device added stay, and an
  update keeps the name another device gave. A snapshot that finds no room, or
  is one too many, is left out of the save and reported; the edit is saved. The
  limits are the same on every platform. Restoring one is a step of the edit
  history (`app/edit_history/snapshots.rs`), except that another camera profile
  opens the photo again, which clears the history. Without that profile on the
  device, the photo keeps its own and the restore stays a step.
- A sidecar that cannot be read, damaged or saved by a newer version, is never
  replaced on its own: a save of its photo fails, and the failure dialog offers
  to copy the sidecar to a backup beside the photo and save a new one
  (`SidecarSaveRequest::replace_unreadable`). A batch export asks before it
  exports such photos without their edits (`processing_export::batch_edits`).
- A framed export (`ExportSettings::frame`, `export/frame.rs`) renders the
  photo exactly as without a frame and adds flat borders around its encoded
  rows on their way to the encoder (`FrameWriter`), so tiles, resize and
  sharpening are unchanged and sharpening never reaches across the photo's
  edge. The resize settings size the whole file. The border's picked sRGB
  colour is encoded exactly (`OutputTransform::transform_srgb_color`) rather
  than gamut-compressed as light is, so it matches the preview, which draws
  the frame while the Export panel is open. The watermark stays on the photo,
  placed as without the frame, and the border is the flat colour alone. A
  carousel's slides have no frame. The frame is an app
  setting, not part of any sidecar.
- Text and Image (`effects/text.rs`, `effects/image.rs`) are mask effects drawn
  last in the Display finish (`graphics.wgsl`), over the photo after the view
  transform. `calibraw-core` owns what they draw (`pipeline/graphics/`): the
  bundled Noto fonts and the imported ones, text wrapped and laid out with
  harfrust and skrifa into a coverage raster, and images (`GraphicImage`),
  which the export watermark draws too (`export/watermark.rs`: its text is
  rasterized at its size in the file, after the app fills in the photo's
  capture details in `spawn_export_item`). An edit keeps the whole image and
  its crop; renderers get the part that is drawn (`ImageView`). Each
  `RawGpuPipeline` rasterizes them at the output's scale into its graphics
  atlas (`gpu/graphics_atlas.rs`) as their slots are uploaded. They cover the
  photo or combine with it in a `BlendMode`. Final-size output sharpening
  leaves those that cover it unsharpened: export computes their coverage at
  the final size (`export/graphics_protection.rs`) and mixes sharpened pixels
  back by it, on the CPU and in `output_finish.wgsl`. The watermark and the
  graphics share one Lanczos-3 resampler (`pipeline/lanczos.rs`).
- An export's colour space changes only how its pixels are encoded, on the
  CPU, after the GPU's display-linear Rec.2020 readback (`OutputTransform` in
  `calibraw-core`): GPU passes and the preview are the same for every space,
  and sRGB is encoded exactly as the preview. The other spaces (Display P3,
  Adobe RGB, ProPhoto RGB, Rec. 2020) take their matrix from the same rounded
  colorants their embedded ICC profile records, so colour-managed readers
  decode what was encoded. JPEG XL is sRGB only, as its encoder cannot signal
  another colour encoding. Develop writes float TIFFs in display-linear Rec.2020.
  On reopening one, the TIFF reader recognizes its Software tag and ICC creator
  and preserves the developed tones. RAW merge masters carry scene-linear radiance
  and receive the scene view transform on open. They keep the EXIF of their
  reference photo, as an export does (`ExportMetadata`); `exif_metadata` reads it
  from RAWs, including CR3, RAF, RW2 and ORF, whose containers kamadak-exif does
  not recognize. The
  export writes its own EXIF ColorSpace and drops the source's
  InteroperabilityIndex, which describe the camera's JPEG setting.
- A batch export may apply a preset and a LUT to every photo
  (`ExportOverride`). They change only the edit snapshot each item is rendered
  from; sidecars are never written.
- An edit names its LUT by the hash of the file (`LutId`). LUTs come from the
  library, into which files are copied, and from one linked folder, whose files
  are read where they are and never changed (`calibraw_core::luts::LutFolder`).
  Choosing one from the folder keeps a copy in the LUT store without listing
  it in the library, so a photo and its exports never need the folder. An edit
  whose LUT the store lacks, as after editing on another device, finds it in
  the folder by hash or name. That reads the folder, so only background work
  does it; opening a photo never waits for it.
- A camera profile changes only how the samples' colour is read
  (`ProfileColor`), never the samples. A profile with a tone curve also
  renders the scene to the display in place of the sigmoid, unless the edit
  ignores it (`ProfileToneCurve`, `ViewTransformMode` in `calibraw-gpu`). A
  decode keeps what it read the colour from (`ProfileColorSource`), so
  another profile is applied to the decode in
  memory (`LoadedRaw::with_camera_profile_selection`), sharing its
  `SensorSamples`, exactly as decoding with that profile would apply it. One
  `DecodedRawCache` entry therefore serves every camera-profile request; only
  a decode with the embedded matrix alone, which did not read a DNG's own
  profile, cannot serve requests for that profile or a DCP. A DNG's own
  profile, when it holds more than matrices, is offered beside the matching
  DCPs (`CameraProfileChoice`) and is the fallback of DCP mode.
- An edit stores how scene radiance turns into bright and out-of-gamut colour
  (`SceneRendering`). New edits render as darktable's sigmoid does with its
  "smooth" preset: colours outside the working gamut move straight towards
  grey, and the curve is taken in primaries moved towards white, so bright
  pure light blends into white. The exposure a Fujifilm camera withheld for
  its DR200 and DR400 modes (`CaptureMetadata::withheld_exposure_ev`) is added
  to the profile's default exposure. Edits of v1.6.1 and earlier keep their
  rendering; a photo still at its start, a reset and a Camera match fitted by
  hand take the current one. The canonical render that masks and Camera match
  read has the edit's choice (`ExposureParams::source_reference`), so changing
  it makes that render, and a look fitted to it, out of date.
- Camera match (`pipeline/camera_look/` in `calibraw-core`) fits a RAW to its
  embedded JPEG, or to an image of the photo the user chose
  (`MatchReference`). A chosen image is one the camera or another editor made
  from the same frame, as both are compared pixel by pixel. The edit keeps a
  copy of it at the size a fit reads (`ReferenceImage`), so a fit that runs
  again, also in a batch export or on another device, does not need the file.
  The fit compares the as-shot fit with a fit using bounded red
  and blue gains relative to green. Both use the same held-out pixels.
  Before either, it finds how much the camera brightened the corners of its
  JPEG to undo the lens's vignetting, by how well the order of brightnesses
  agrees (`search_corners`). No map from colour to colour can follow that, and
  a matrix fitted without it breaks skin into red and orange patches. Where
  the order agrees only a little better, the photo is fitted with and without,
  and the corners are kept only for a clearly better look.
  Colours count by their area in the photo. A look that moves any hue
  clearly away from the preview (`colour_groups.rs`), or raises the contrast
  within one clearly above both the preview's and the canonical render's
  (`colour_contrast.rs`), is refused even when the average improves,
  and the photo is fitted again with common colours counting less, then with
  the tone curve alone (`FitApproach`). A photo for which every attempt is
  refused keeps its natural colour without a look. The matrix is
  held to keep greys neutral (`NEUTRAL_SHARE`), and maps them exactly to
  greys in a photo that holds too few to show what it does to them, such as
  one lit by coloured LEDs (`Neutrals`). A clipped channel of the preview
  counts as at least its value: it pulls the fit only while the look renders
  it darker (`completed_targets` in `fit.rs`), so bright coloured light takes
  part instead of being left out.
  Callers supply a render closure so the fit can measure the effect of the
  gains through the actual profile and tone mapping. A colour render is not
  fitted to an effectively greyscale preview (a camera's B/W creative
  style), which leaves the photo in its natural colour without a look;
  monochrome sensors keep the exposure and curve fit. `ResolvedLook` carries
  the gains, the scene exposure offset and the corner exposure at the chosen
  amount (`SceneOffsets`). The gains scale the camera-to-working matrix
  columns, and both exposures add to the profile's default exposure, the
  corners' by the squared distance from the photo's centre
  (`scene_source.wgsl`). A lens profile that corrects the vignetting
  (`LensVignetting::Profile`) owns the corners: renders leave the look's corner
  exposure out, and a fit accounts for the corners without storing them, so a
  photo matched with a profile keeps its dark corners when the profile is
  turned off, until it is matched again. Manual stops add to the look's. The
  curve, matrix and optional residual grid render
  through the look-LUT stage as a 33³ table, composed on the CPU with the
  edit's LUT when present (`CameraLook::resolved`). The look and a chosen
  image belong to the photo. Presets and pastes never carry them. A reset
  keeps the look of the embedded JPEG when Camera match is enabled, unless the
  reset changes the scene rendering, to which it is then fitted again, and
  drops a chosen image.
- A sidebar card's switch turns its edits off without clearing them
  (`pipeline/card_switches.rs` in `calibraw-core`). The states are part of
  the edit, so they are saved, undone and compared (edit fingerprints, the
  edited badge) like any value, but presets and pastes never carry them.
  Every renderer draws the edit through the same projection: preview, export,
  batch export, edited thumbnails, Edit Replay and render parity apply
  `ExposureParams::applied`, `MaskStack::apply_card_switches` and the LUT and
  Camera match switches (`EditState::into_applied` for a whole edit). Mask
  sources develop the stored edit, as they do in the editor. The Lens
  Corrections card's switch is `LensEditState::enabled`, which also gates its
  chromatic aberration removal; effects and masks keep their own `enabled`.
- A RAW is developed from its source: the decode with the edit's source
  corrections (`SourceCorrections` in `calibraw-core`), its hot pixels
  repaired and then its lens corrected, since the lens correction resamples
  the mosaic and would spread a hot pixel over its neighbours. Every renderer
  prepares it alike: the editor's open and its lens-correction task, batch
  export, edited thumbnails, the command-line export and render parity.
  `DecodedRaw` keeps the last corrected copy. Hot pixel removal is a Detail
  setting of the edit; photosites the RAW itself declares defective
  (LibRaw's zero samples, a DNG's OpcodeList1 bad pixels) are repaired as it
  decodes (`pipeline/sensor_defects.rs`).
- A sensor without colour filters (Leica Monochrom, Ricoh GR IV Monochrome,
  Pentax K-3 Mark III Monochrome, Phase One Achromatic: a DNG's LinearRaw of
  one sample, LibRaw's `filters == 0 && colors == 1`) decodes to a mosaic of
  `CfaKind::Monochrome`: one `u16` sample per photosite, period 1, every
  colour index green. It keeps the mosaic's source corrections, binned
  proxies, noise profile and capture radius, at a sixth of the memory an RGB
  raster would take. It has no colour: an identity camera matrix, no white
  balance model, no camera profile and no highlight reconstruction or
  lateral chromatic aberration, as darktable and RawTherapee develop these
  sensors. On the GPU its RAW stage copies each sample to red, green and blue
  instead of demosaicing. Toning (colour grading) still adds colour. AI
  denoise is not offered for it yet, and Camera match fits only the exposure
  and curve to a grey render. The edit does not record any of this: the
  photo's `LoadedRaw::is_monochrome_sensor` decides it.
- Calibration (the hue and saturation of the primaries) is folded into the
  camera transform whenever a stage's camera uniforms are packed
  (`pack_camera_params`), after white balance, so like a camera profile it
  changes how the samples' colour is read and nothing cached from the decode.
  Its changes rerun the pipeline from the Tone stage, the first that applies
  the camera transform.

## Inside `calibraw-ui`

- `app/` — `CalibRawApp` and its state structs, command handling (`AppAction`),
  document lifecycle, worker startup and polling, persistence scheduling.
- `ui/` — views. They read state, keep view-local drafts, selection, focus and
  drag state, and return actions; application handlers perform mutation,
  persistence and background work. `ui/keyboard_focus.rs` owns where the
  keyboard is: where Tab and the arrows move the focus, the screen regions
  Tab moves between, the key surfaces, and the `KeyFocus` the shortcuts read.
  `ui/soft_keyboard.rs` owns Android's on-screen keyboard: which layout shows
  for the focused field, and keeping that field in view above it.
- `services/` — presentation-independent workflows (no egui/eframe): edit
  replay, and the AI denoise of photos not open in Develop (exports,
  merges). Progress is reported through callbacks and failures through
  typed errors; the app turns them into repaints and displayed state.
- `platform/` — the only module that names an OS (see
  [Platform boundaries](#platform-boundaries)).

## State ownership

| Kind | Owner | Examples |
|---|---|---|
| Document state | `DevelopState`, `MaskState::stack`, `InpaintState::edits`, `PersistenceState::history`, `PersistenceState::snapshots` | exposure, geometry, masks, remove/retouch edits, undo history, snapshots |
| Interaction state | `DevelopUiState`, `MaskState` drag fields, view-local `egui` memory | crop/mask drags, pickers, open sections |
| Active work | `ForegroundOperation`, `ExportTask`, `PreviewState` receivers (including `full_resolution`), `AiState::update`, `InpaintState::receiver` | AI masks, export, preview rebuilds, the idle full-resolution render |
| Caches | `DevelopState::decoded_raws` (shared with workers), `PreviewState::program_template`, `MaskState` caches (one subject, sky and scene depth result per photo, shared by every mask and effect), `AiState::people` (kept beside the RAW as `.calibraw-people`), library thumbnail caches, `calibraw-ai` model runtime, `calibraw-gpu` shared relighting surface | decoded RAWs, compiled GPU programs, AI inference results, the people found in the photo and their body parts, the surface derived from the current scene depth while a pipeline shows it |

`PersistenceState::document_generation` identifies the open document: it
increases whenever a different document is installed, and every document-bound
job records the value it started with.

## Threads and concurrency contracts

### Thread affinity

| Resource | Allowed threads |
|---|---|
| `CalibRawApp` state, egui UI state | the eframe UI thread only; on Android also the `calibraw-background` thread while the window is away, one of the two at a time ([Running without a window](#running-without-a-window-android)) |
| `egui::Context` | any thread, for `request_repaint` only; frames run where the app state is used |
| `wgpu::Device` / `wgpu::Queue` | any thread; cloned into workers |
| egui-wgpu renderer (texture registration and release) | UI thread, through `frame.wgpu_render_state()`. `PreviewPipeline` owns a registration; dropping it queues the texture in `TextureRetirement`, which the UI thread releases at the start of the next frame, after the current frame can no longer paint it. "UI thread" here and below includes the `calibraw-background` thread |
| JNI environment | the calling thread; `with_activity` attaches it for the call's duration. Java→Rust callbacks run on Java threads and only enqueue results and request a repaint |
| gilrs (desktop game controllers) | the `calibraw-gamepads` thread that opened it; it only queues input and wakes the UI |
| ONNX Runtime sessions | one process-wide slot in `calibraw-ai::slot`, locked by the running job, holding the sessions of one load unit (a single model, or SAM's encoder and decoder); every AI job runs on its own `jobs::spawn_job` thread |

### The UI thread does not wait

The UI thread draws the frames and takes the input. While it waits, the app
is stuck, and Android ends an app whose input goes unanswered for five seconds
([ANR](https://developer.android.com/topic/performance/vitals/anr)). A wait
that is unnoticeable on a desktop takes seconds on a phone or tablet: a full
render of a heavy edit, or a folder that a storage provider reads. So:

- The UI thread starts work, polls for its result each frame (`try_recv`) and
  installs it. It does not wait for the GPU (`wait_for_queue`,
  `read_output_region_blocking`, a blocking `poll`), for storage, for a JNI
  call that reaches storage, for a thread, for a channel, or for a lock that
  another thread holds during any of these. It does not compute over a whole
  photo.
- A render goes to a worker where it can be slow (`delegate_preview_render`).
  The worker owns the graph meanwhile, and the canvas shows a copy of the last
  picture. This holds for every render of a graph, also for one that only
  reads something back, prepares a new source or renders the original.
- A worker's GPU work goes to the queue in short submissions with waits
  between them (`WorkEncoder`, `RawGpuPipeline::pace_submissions`). The
  queue is shared: behind one submission that takes seconds, presenting the
  next frame blocks the UI thread as a wait of its own would.
- A job that outlasts a moment shows its progress, and can be cancelled where
  its steps allow it.

`FrameWatch` (`app/frame_watch.rs`) times the parts of each frame and writes
`UI thread held for … by …` to the diagnostics when one takes longer than
250 ms. Such a line is a bug to fix.

The waits that remain are bounded: up to two seconds for queued rating saves
before a photo opens, before a library action that is no library job and before
the XMP settings change (`settle_library_review_saves`); up to two seconds for
unwritten edits on exit, on GPU recovery and before a desktop library action on
the open photo (`flush_sidecar_on_exit`); and up to half a second on Linux for
a file manager or application chooser to report that it cannot open. A new one
needs a reason and a limit, and belongs in this list.

Short work also remains on the UI thread, which can make it stutter: reading
the kept copy of the photo's LUT for an export that starts before the editor
has read it, writing the list of imported LUTs, reading the preset folder at
start-up and after a preset is saved, renamed or deleted, writing the
settings, building a fitted or reduced preview graph from compiled programs,
and drawing mask layers where the previews do not render on a worker. Do not
add to it.

### Background jobs

Photo workers load the persistent GPU pipeline cache and compile the programs
their edit uses on demand. Preview, saved edits and export share templates by
sensor layout and quality. Opening the library or going through onboarding
does not precompile photo programs. A pipeline's construction compiles the
programs its edit selects on its own thread and up to two
`calibraw-program-compile-N` threads (`gpu/program_compile.rs`); each helper
holds its own GPU error scopes, and the first error fails the construction.
No step compiles a program ahead that the open edit does not use.

A render of the sharp previews (fitted, zoomed crop, navigation proxy) goes to
a paced worker, and the canvas shows a copy of the last frame meanwhile
(`delegate_preview_render`): always on constrained devices, and elsewhere for
a tier-dependent edit on an integrated or software adapter, while an effect
program the edit renders is not ready (`effect_programs_ready`), or where the
last batches of that preview took the GPU so long that the UI's frames fell
behind (`PreviewDispatchGate::holds_up_frames`). The workers
are `calibraw-fitted`, `calibraw-crop-render` and `calibraw-navigation`; the
last one always builds the navigation proxy and its graph. The preview dispatch
waits for a worker that holds the fitted graph or the navigation proxy. The
reduced drag preview is rendered on the UI thread, so that it follows the
pointer closely, except for a tier-dependent edit on an integrated or software
adapter (`pace_heavy_edit`) and where its batches hold up the UI's frames too:
the fitted or the crop worker then renders it
(`preview/interactive_render.rs`). A preview's submissions on a worker run for
about 33 ms each (`PREVIEW_CHUNK_TARGET`), an export's for 100 ms.

| Job | Queue | Cancellation | Document change | Failure / disconnect |
|---|---|---|---|---|
| Document load | one worker at a time: it holds the load slot (`DevelopState::load_slot`) from before its first step until its result is sent, so a replacing worker waits for the replaced one to stop; a user's open replaces a user's load (`RunningLoad`); a load for a batch export or a library AI-mask refresh is not replaced, and a background open never replaces a user's, both refused with a notice; an Android tap made while the platform still opens the previous tap's file opens once it answers, in its place | dropping `RunningLoad` sets its `AtomicBool`, which the worker checks between steps and before and after waiting for the decode gate; a decode in flight finishes into `DecodedRawCache`, and the replaced receiver discards any result | the load installs the new document and bumps `document_generation` | notice or unsupported-file dialog; a disconnected worker is reported |
| Camera match fit | runs inside the document load for a photo without a sidecar while the setting is on, and inside a camera-profile reload of a photo with a look; by hand, from its tile or card, in the `ForegroundOperation` slot | the load's own; by hand, the slot's `AtomicBool`; both are checked before each render of the fit | a fit inside the load installs with it, before the new-photo preset and before the start settles; by hand, applied only if `document_id` equals the current `document_generation` | inside the load, no look and a diagnostics line; an image the user chose is reported and stays offered in the card, and stays pending when the fit could not run; by hand, error dialog |
| Neighbour prefetch (desktop) | one thread after each interactive load; prepares the library neighbours into `DecodedRawCache` | `AtomicBool` checked between steps and before and after waiting for the decode gate; a new load or a profile-settings change cancels it | results only fill caches; an open of a photo being prefetched waits for that decode | ignored; the open reports its own failure |
| Preview rebuild / detail | single receiver each; latest request wins. A rebuild waits while content jobs hold the previews' memory ([Memory for AI models](#memory-for-ai-models)) | replaced receiver discards the stale result; `PreviewState::revision` rejects outdated detail renders. The zoomed crop's worker (`DetailRebuild`) also holds an `AtomicBool`, set when the view moves (`note_preview_motion`): it checks it every few rows it resamples (`build_region_proxy_until`) and ends with `Cancelled`; the next crop starts once that is reported and the view has settled. A finished crop is not installed while a drag is followed by the reduced preview. An edit of the shown crop that renders on a worker (`DetailWork::RenderingEdit`) takes the crop's own graph and holds the slot until it is installed; edits made meanwhile wait in `detail_pending_stage` | receivers cleared with the preview (`drop_detail_rebuild` also sets the flag) | disconnect clears the pending state |
| First-use program compilation (`edit_programs_ready`) | One `calibraw-preview-compile` worker per preview dispatch gate, started when a preview the UI thread renders first needs a program no graph has compiled: Saturation, Texture, Dehaze, chromatic aberration, colour denoise, capture sharpening, the noise reduction of masks, or the demosaic variant Luminance denoise changes. The worker shares only the missing programs selected by `RawGpuProgramTemplate::pending_edit_programs` with the renderer. | The driver call runs to completion. The next frame rechecks the latest edit before submitting the pending stage. | No image or edit is returned. A replaced graph only reuses programs from its own template. | Dropping the job releases the slot and requests a frame, with a delay if the worker failed to start or unwound. |
| Reduced preview warm-up | one receiver in `InteractiveState`, started when the editor is quiet and the GPU is slow | none; short | the result is used only while its source is still the fitted proxy or the zoomed crop's raw (`Arc::ptr_eq`); the graph is dropped when that changes (the fitted proxy, or the zoomed crop's raw), when an export starts, or when the GPU is no longer slow | a dead worker is an error dialog; a graph the budget cannot hold is skipped with a diagnostics line; neither is retried for that proxy |
| Reduced preview render (`preview/interactive_render.rs`) | one worker at a time, which owns the reduced graph; edits made meanwhile merge into `InteractiveState::pending` and render next. The preview dispatch, and a new or finished sharp crop, wait for it | none; a graph no longer wanted is dropped once it is back (`maintain_interactive_graph`) | the receiver is dropped with the graph (`InteractiveState::reset`) | error dialog; the graph is dropped and not built again for that proxy |
| Full-resolution preview (desktop) | one `RunningRender` in `PreviewState::full_resolution`, started after the editor has been idle; no second one starts until its result arrives | `AtomicBool`, set by `FullResolutionState::observe` when the fitted preview shows another `FittedOutput` (texture and `output_revision`), and at once by an edit, a moved view or a pressed pointer. The worker renders one stage at a time and waits for the GPU between them (`wait_for_gpu`), so a cancel is noticed before the next stage | the result is installed only when `FittedOutput` and `document_generation` still match | a photo whose graph does not fit the adapter's free memory or texture limit is skipped with a diagnostics line; a failed render is an error dialog; neither is retried for the document |
| Open program compile (`compile_preview_programs_ahead`) | one `calibraw-open-program-compile` thread per open, started once the sidecar's edit is resolved after the decode; it compiles the edit's preview programs into the template the open reuses, from a 64 px tile of a proxy like the preview's | none; nothing waits for it, and a program both compile is compiled once (`OnceLock`) | the open builds its pipeline from the same template and waits only for programs still compiling | a diagnostics line; the pipeline compiles what is missing |
| Program warm-up (`app/processing_export/program_warmup.rs`) | one `calibraw-program-warmup` thread at a time, started once the photo and edit revision have been still for a second with no open, preview or export work and no pressed pointer; constrained devices start it only while the Export tab is open. It compiles the programs exporting the photo with the edit uses and no others | none | each photo and edit revision starts it once; the thread holds the photo until the programs are compiled | diagnostics lines |
| Mask source capture (`app/ai/source.rs`) | one `MaskSourceCapture` in `MaskState`; whoever needs the source while it runs joins its `waiting` list. Desktops render a graph of their own on a worker; constrained devices, and a desktop whose GPU budget cannot hold that graph, have the fitted worker render the source in the fitted graph and then the edit again (`Prelude::Reference`). Where models that wait for the source need the graph's memory, that worker drops the graph instead and reports the source once the memory is free ([Memory for AI models](#memory-for-ai-models)) | the dialog's Cancel ends the wait; the render runs to its end and its result is dropped | dropped with the document (`document_id`), and when the photo's content changes (`forget_source`) | the error reaches whoever waited: error dialog, or the status line for range masks |
| Compare's original (`preview/compare.rs`) | no worker of its own: `OriginalCapture` runs ahead of the edit in the render of the fitted graph or the crop, on the worker where that render goes to one | none | the pictures belong to a `PreviewState::revision`, fitted graph and crop | a picture that never arrives is rendered again |
| Highlight model fit (`app/highlight_model_fit.rs`) | one `calibraw-highlight-fit` thread at a time. An edit whose highlight model is not cached (a new white balance, black point, highlight clip or AI denoise setting) waits while the previews keep the exposure they render; once a fit ends they render the edit it was fitted for and the next fit starts for the newest edit, so a drag updates with every fit and skips the values it passed. Preview dispatch also waits for, and fits, the model of an exposure the previews took another way | none; one fit is short, and a fit the edit has moved on from only fills the cache | a document load drops the waiting edit; an exposure the previews take another way ends the wait; a previous photo's fit keeps that source alive until it ends and is not rendered | a fit that panics or cannot start leaves that photo's previews to fit on the UI thread, as before the worker; a diagnostics line records it |
| Foreground AI / lens correction / auto straighten and perspective | one `ForegroundOperation` slot; a second request is refused. A mask or depth model that finds memory short takes the previews' first ([Memory for AI models](#memory-for-ai-models)). Auto white balance / Neutralize (`app/auto_wb.rs`, `calibraw-auto-wb`) samples the open RAW into a `256 × 256` as-shot linear sRGB grid and runs a CPU-only ConvNeXt-Nano dual-stream network (`~52 ms` warm, `~216 ms` cold), leaving the photo untouched when already balanced or uncertain, moving global Temperature and Tint part of the way to neutral for one illuminant, or also installing a `32 × 32` spatial residual map (`LocalWhiteBalanceMap`) for mixed lighting. A result an edit newly needs, such as scene depth for its first depth effect, comes from the photo's cache or is requested at once, or when the running job ends (`AiState::wanted`); scene depth joins the history step that needed it (`EditHistory::resolve_scene_depth`). The lens-correction task prepares the source again: after a lens edit, or when the edit's hot pixel removal differs from the installed source's, which the app checks every frame, so an undo, paste or card switch prepares it too. A removal that failed is not retried until the edit asks for the other. The task also fits the highlight model of the prepared source. Installing it renders nothing on the UI thread: a constrained device uploads the pixels into the fitted graph and leaves the render to the dispatch, others hand the new graph's first render to the fitted worker where it can be slow (`replace_fitted_graph`) | shared `AtomicBool`; the worker stops at its next safe point. While ONNX Runtime loads or runs a model, or another job holds the model slot, a `calibraw-ai-stop` thread or a polling wait watches the flag (`calibraw_ai::job_stop`) and has the runtime end the run (`RunOptions::terminate`) | results are applied only if `document_id` equals the current `document_generation`; an automatic geometry estimate also needs the flips and skews it was made for (and, for straightening, the perspective correction) | error dialog or notice; slot cleared |
| People mask from the analysis | `AiState::people_composes`, one per people component; a newer change of the component replaces its entry. Runs no model, so it never takes the foreground slot | none; the replaced receiver is dropped and its result discarded | `forget_people` and history restores clear the entries; a result is applied only while its component still has the person and parts it had when it started | error dialog |
| Remove / retouch | one receiver in `InpaintState` | `AtomicBool` | `reset_for_document` sets the flag and drops the receiver, so late results are discarded | notice; the pending stroke is kept only when the user must re-consent to a download |
| Export / batch export | one `ExportTask`; batch items run sequentially, after a `calibraw-batch-edits-check` thread has read the saved edits of all its photos (`BatchEditsCheck`). Where some cannot be read, a dialog asks whether to export those without them or to cancel; a photo whose edits become unreadable later fails. The tiles' RAW-stage scene and creative input kept between passes (`export/raw_stage_store.rs`), where staged on storage, are each written one tile behind on a `calibraw-export-scene-write` thread and read one tile ahead on a `calibraw-export-scene-read` thread, which the export joins before it uploads that tile and before the staged file is removed. A `calibraw-export-mask-raster` thread (`export/mask_ahead.rs`) rasterizes the tiles' masks from before the pipeline is created, keeps them packed for the later passes within a share of the memory allowance, and is joined when the export returns. Output rows are resized, sharpened and colour-encoded on a `calibraw-export-encode` thread (an sRGB export with geometry is finished on the GPU and only repacked there) and a single JPEG is compressed on a `calibraw-export-jpeg` thread (`export/handoff.rs`): each takes its work in order through a bounded queue and is joined before the export returns; the first to fail stops the others | `AtomicBool`; partial files are removed and never reported as success | export works on an immutable snapshot of the edit | notice; temporary output removed |
| Edit replay (`services/replay/`) | shares the `ExportTask` slot. The worker thread composes and encodes the frames while a `calibraw-replay-stills` thread renders the stages' pictures ahead of it through a bounded queue, with one waiting. The pictures come from one GPU graph of the photo that runs only the stages each step reaches (`affected_stage`, `affected_look_stage`). The photo is reduced as far as the tightest crop allows, or kept whole where a reduced copy could not hold the detail (`proxy_detail_edge`), within `worker_graph_budget_bytes`; where that leaves less than a pixel per video pixel, or that render fails, from tiled exports into memory (`render_export_still`). A Showcase (`showcase.rs`) renders only the photo without its masks and the finished edit, then draws the masks and encodes on the worker alone | the export's `AtomicBool`, checked before every picture and run of frames, and by the tiled export between tiles. A failed encoder sets it too, which stops the picture being rendered. The worker joins the thread before it returns | works on an immutable snapshot of the edit | error dialog; temporary output removed |
| Merge (`ui/library/merge.rs`) | one `raw-merge` thread in `LibraryState::merge`, refused while a file action or batch export runs; starts from the merge dialog, after the AI consent dialog where AI denoise needs a download. It opens the photos one at a time, in file name order; only HDR merge and Panorama, which read each more than once, keep all open. A media-library photo is open as a copy in the app's cache, deleted when it closes | `AtomicBool`, checked with every progress message: between photos, steps and tiles, before each pair of photos whose seam a panorama searches, and before the result is saved | independent of the open document; saves a new file, and opens it in Develop when the user chose Merge and open | error dialog titled after the merge, also when the worker stops without a result; a photo that cannot be aligned to the reference (the first of a long exposure, the middle one of a burst) is left out of a long exposure or burst denoise, whose status says how many, and ends the other merges |
| Edit In (`app/edit_in.rs`) | the open photo's render is a single export, a library photo's a one-item batch, so it shares the `ExportTask` slot; the editor starts once the file is saved (`ExportState::edit_in`, `LibraryBatchExportState::edit_in`). A started editor is waited on by a `calibraw-edit-in-reaper` thread; the Flatpak chooser is asked on a `calibraw-edit-in-portal` thread. At start-up a `calibraw-edit-in-cleanup` thread deletes app-cache Edit In files unchanged for seven days | the export's; a cancelled or failed render opens nothing | as the export | error dialog; the rendered file stays in the Edit In folder |
| Compare reference photo (`app/compare.rs`) | one receiver in `CompareState`; choosing another photo replaces it. A `calibraw-reference-preview` thread renders the photo's saved edits at 2048 px (`load_reference_preview`), or reads its camera preview | none; the replaced receiver is dropped and its result discarded | none; the reference stays while other photos open | error dialog; the reference keeps its filmstrip thumbnail, or the canvas shows the error without one |
| Text font / Image picture / Camera match image (`app/effect_graphics.rs`) | one request in `EffectGraphicsState`: its picker, then one receiver reading the file (an image is decoded, and reduced for Camera match; a font is copied into `fonts/` beside the settings and registered) | another request is refused while one is open | the file goes to the instance that asked while the document and edit revision still match; a Camera match image starts a fit while the document still matches | error dialog |
| Reduced image (`ReducedImage`, `ui/components/graphic_thumbnail.rs`) | one receiver per picture: a card's thumbnail in egui's memory, and the crop dialog's in the open `ImageCropDialog` | none; the dropped receiver discards the result | a thumbnail is made again for another image or crop; the dialog closes when another photo opens or its instance no longer holds the image | a card shows no thumbnail; for the dialog an error dialog, and it closes |
| Preset import (`app/presets/import.rs`) | one receiver in `PresetState`: the picked files are read, saved in the preset folder and that folder read again. On Android `StagedFileImporter` first copies them into the app's cache, which the worker empties | none; "Import presets" is off while an import runs, and a pick that arrives meanwhile stays queued with the platform until it ends | none; presets belong to the app. Presets saved, renamed or deleted meanwhile (`PresetState::revision`) make the UI read the folder again instead of taking the worker's list | error dialog naming each file that failed; the others are imported |
| LUT import (`app/luts/import.rs`) | one receiver in `LutState`: the picked `.cube` files are read, checked and copied into the LUT store, or into the folder of the linked LUT folder the card shows; the UI thread then lists them. On Android `StagedFileImporter` first copies them into the app's cache, which the worker empties | none; Import… is off while an import runs, and a pick that arrives meanwhile stays queued with the platform until it ends | none for the import; the first LUT is applied only to a photo that is open when it ends | error dialog naming each file that failed and how many were left out; the others are imported |
| Linked LUT folder scan (`app/luts/folder.rs`) | one receiver in `LinkedLutFolder`, at start-up, on Refresh and after an import into it; lists names, sizes and dates and opens no file. The LUTs of the last scan show from its saved index meanwhile; a refresh during a scan scans again after it | the folder's `closed` flag, set when another folder is linked or none, checked between folders; bounded by the limits in `calibraw_core::luts` | the flag also keeps an abandoned scan from saving its index | shown under Settings › LUT folder; the LUTs found last stay listed |
| LUT of the linked folder: hover, choice, search (`app/luts/`) | one receiver each: hover reads one file at a time and the newest row wins; a choice reads the file and keeps a copy in the LUT store; Search LUT folder reads every file not read yet to find the photo's LUT under another name | a newer choice replaces the older one; the search has a Cancel button and a flag checked between files | a choice belongs to the open photo or to the export dialog, a search to the LUT id it looks for; both end when the photo closes or changes its LUT | error dialog for a choice or search; a hover shows no preview |
| Export watermark image | one receiver in `WatermarkState`: the saved image read at start-up, or a newly chosen one decoded and kept as `watermark.png` beside the settings | none; the card cannot choose another image while a load runs, and a picker result that arrives meanwhile replaces it | none; the watermark is an app setting, not part of a document, and each export takes the image it holds when it starts | error dialog; a saved image that cannot be read turns an image watermark off |
| Sidecar save | One write in flight. Pending requests carry the full history of their latest revision. | Writes run to completion. Reopening the same target waits on the load worker, which checks cancellation. | Generation and revision identify the document and save. A stale completion cannot mark a new document saved. | Failure shows a dialog. An unreadable sidecar can be backed up and replaced on request. Conflicting edits or histories are kept in a copy. Skipped snapshots and lost history steps are reported. |
| Snapshot read (`app/edit_history/snapshots.rs`) | one receiver in `SnapshotState`: the snapshot under the pointer, or the one being restored, is decoded and compared with the current state of the history, whose equal parts it shares. The one read last is kept | none; another one wanted meanwhile is read after it | dropped as the photo closes; a result counts only while its snapshot has not been updated or deleted | error dialog for a restore; a hover shows no preview |
| Mask export (`app/processing_export/mask_export.rs`) | one `ExportTask` of kind `Masks` on a `calibraw-mask-export` thread, from a snapshot of the open photo's source, geometry and applied masks; on Android the files are then published like carousel slides (`SlidePublish`) | the task's `AtomicBool`, checked between strips | none; the snapshot is exported whatever opens next | staged files are discarded; error notice |
| Photo import (`ui/library/folders/local.rs`; on Android `StorageManager.importDocuments`) | one `calibraw-library-drop-import` thread copies the chosen or dropped photos and folders. A photo brings the files beside it that belong to it (`raw_companion_paths`, and the XMP sidecar named after its stem), or chosen ones of that name kept elsewhere; all take one new name where the photo's is taken or edits of another photo of that name are there, so an import never replaces edits. Android and the Flatpak file chooser grant the chosen files only, so there a sidecar is chosen together with its photo and matched by name | `FileAction`: the toolbar indicator's Cancel, checked between photos and while one is copied; on Android the import dialog's (`cancel_photo_imports`), which several photos show. The photo being copied is taken back and those copied before stay; other library file actions are refused while one runs | the destination folder is checked again before the copy, and the library refreshes when it ends | a photo whose sidecar cannot be copied is not imported; the status line, on Android an error dialog, names it and any sidecar chosen without its photo |
| Library file actions: paste, duplicate, and creating, renaming, moving or deleting a folder (`ui/library/clipboard.rs`, `ui/library/folders/files.rs`) | one thread per action (`FileAction`); another one is refused while it runs. A folder dragged onto another one moves only once a dialog confirms it | the toolbar indicator's Cancel, on Android that of the dialog that holds the app meanwhile, both shown after 0.4 s; checked between files and, for folder photos, while one is copied: the photo or folder being copied is taken back, a deletion keeps what is left; creating and moving a folder is one step | independent of the open document; pinned folders follow a folder that moved, also when the library shows another folder by then (`PinnedFolders::follow`) | status line |
| Edit file export and import (`app/edit_package.rs`) | export: the open photo's edit is captured on the UI thread, a library photo's read by the media-library job; the package is built and written atomically on a worker, on Android to the cache and then copied to the picked document by `DocumentSaver`. Import: the file is read and its fonts installed on a worker, its LUT added to the library, then the edit is restored as a reset is (same photo) or pasted with every group (another photo) | none; one export, one import at a time | the target photo is checked again before the edit is applied | error dialog; missing resources are named in a notice |
| Library jobs (`LibraryJob`, `app/library_adjustments.rs`) | one job waits for earlier sidecar and rating saves, then works on a worker: reads or updates the selected photos' edits (for a single folder photo at once, on the UI thread), creates virtual copies, renames several photos after a template (`ui/library/batch_rename.rs`) or one media-library photo, deletes photos, creates a folder, unlinks a folder, or clears the thumbnail cache. The UI captures the open edit and applies a transfer to the open photo last; the open photo's unsaved edits are saved before a virtual copy is made of it; an open photo that is renamed, deleted or unlinked closes first, and one to rename or delete that is still opening stops opening | a modal holds conflicting input while the job runs; with several photos its Cancel stops the job before the next one (`JobSteps`), and a batch edit that renames first then leaves the edits as they are | the open photo is checked again on completion | each failed photo is reported alongside the successful count |
| Histogram and clipping display | first use starts a worker to build each tool's compute pipeline. The UI polls for it and the clipping composites share one program across sizes | none | the device resources belong to the editor, independent of the selected photo | a disconnected compiler is logged |
| Developed-thumbnail refresh (`app/sidecar_persistence/developed_thumbnail.rs`) | after each save of the open photo, a `calibraw-developed-thumbnail-check` thread checks the cached developed thumbnail against the sidecar, which on Android reads it through the storage provider, so never on the UI thread; a stale or missing one queues a render from the preview once it is current, read back on a `calibraw-developed-thumbnail` thread | a newer save replaces the check slot, dropping the older result | a check is applied only while its document is open; the render starts only while the job's revision is the saved one | a failed check queues the render; a failed render is logged |
| Heap purge (Android, Linux glibc) | one `calibraw-heap-purge` thread in `calibraw_core::system_memory`; requests made while a purge is queued or running are served by one more | none; a purge takes up to a few hundred milliseconds | none; it only returns pages the allocator already freed | a thread that cannot start leaves memory with the allocator; an Android without `M_PURGE` changes nothing |
| Library ratings, flags and color labels | one `calibraw-review-writer` thread per library, started by the first change; saves run in the order they were made | none; a later change to a photo queues behind the earlier one, and the grid shows a saved review only once its photo has no save waiting | the open photo changes through its document: on Android its review is saved with the edits, on desktop with its editing time | each save reports the review its sidecar then holds; failures show the error dialog; opening a photo, exporting or merging library photos, changing the XMP settings and exit wait up to two seconds for queued saves, and library jobs wait for them without holding the UI, as a media-library save rewrites the whole sidecar. With XMP set to read and write, a save writes the photo's XMP sidecar before its CalibRaw sidecar: on desktop under `SIDECAR_SAVE_LOCK`; on Android in the same job, the open photo's in the edit save that carries its changed review (`SidecarSaveRequest::review_changed`, carried again by its next saves after one fails: `PersistenceState::review_xmp_unsaved`), under `XMP_SAVES`, as photos that differ only in extension share a basename XMP sidecar |
| Linked folder tree | one `calibraw-library-folders` thread at a time, beside the photo scan; started by a refresh, not by selecting a folder within the tree; a refresh during a walk walks again after it | none; bounded by the folder limits | its folders carry the linked folder walked and are shown only while it is; switching linked folders abandons the walk | logged; the photo scan reaches the same folder and shows the error dialog |
| Frames while paused (Android, `platform/android/background.rs`) | one `calibraw-background` thread per activity; it runs the app's frames while a long task runs and the activity is paused, and waits otherwise | joined and stopped in `WindowApp::on_exit` | single activity lifetime | a panic ends the process, as on the thread that draws |
| Linked folder AI results | one thread per finished AI job, polled through `AndroidState::companion_publishes` | none | copies to the photo the job finished for | error dialog; the result stays usable until the photo closes |
| Library thumbnails | shared work queue for a worker pool | `AtomicU64` generation; workers exit when it changes | generation bump on folder change | each item's result, success or error, is sent with its generation; older generations are ignored |
| Edited thumbnails (`ui/library/thumbnails/developed.rs`) | `calibraw-edited-thumbnail` threads, started once every thumbnail of the folder has loaded: one where memory is constrained, elsewhere up to `MAX_RENDERED_THUMBNAIL_WORKERS` within the worker setting. Each renders the saved edits of one photo whose thumbnail does not show them (`ThumbnailEdits::Rendering`) at the thumbnail's size, without lens correction, on the editor's device with the shared preview programs (`app/saved_edits.rs`), and keeps the result as its developed thumbnail. The progress bar under the library's title in its header counts them once the previews are done | `AtomicBool`, checked before decoding and before rendering; set by a rescan and when the library gives way to another tab | the result is shown only while its generation is current and the tile still waits for it; a sidecar that changed while it rendered sends the photo back to the queue | the tile shows the error on hover; failures are collected and shown in one error dialog once no photo is waiting |
| Focus crops (`ui/library/focus/`) | up to `MAX_FOCUS_WORKERS` `calibraw-focus-crop` threads within the thumbnail worker setting, one where memory is constrained, started when Focus crops, Quick preview or the Possibly soft filter is first used. The library says each frame which photos it wants (`WantedWorkers::want`): the tiles in view, those around them, then, once the previews have loaded and Quick preview reads nothing, the rest of the folder. Each reads a photo's camera picture and focus point, measures its sharpness and stores the crop and scores in the thumbnail cache (`calibraw_core::focus_cache`) | none; a photo no longer wanted is not started, and opening Develop wants none | a result is used while the photo still has the size and date it was asked for with; another folder's photos are ignored | the tile shows the error on hover and a rescan tries again; a panic of a decoder is that photo's error |
| Quick preview photos (`ui/library/focus/view.rs`) | `calibraw-quick-preview` threads, `PICTURE_WORKERS` or one where memory is constrained, from when the view is drawn until it closes or Develop opens. They read the photo shown and those before and after it, within a share of the memory, with the EXIF that its details show, and trace their sharp edges. One `calibraw-quick-preview-stand-in` thread reads the small preview of a RAW that holds one, which stands in for the photo shown and the next until they are read; otherwise their thumbnails do, which the view asks for as the grid does. The photo at 100% is uploaded in squares, `TILES_PER_FRAME` a frame | as Focus crops; opening Develop ends the threads and frees the pictures, one still being read as soon as it is | pictures of photos no longer near the one shown are dropped | the view shows the error in the photo's place |
| Focus overlay (`app/focus_overlay.rs`) | one receiver in `FocusOverlayState`: `source_focus` measures the open photo's samples and traces its sharp edges once the overlay is first shown for it | none; under a second on a desktop | a result of another `document_generation` is not shown, and the open photo is measured after it | logged; the overlay shows nothing |

Job channels are unbounded `std::sync::mpsc` channels: each job sends a
bounded number of progress events and one result, drained each frame by
`drain_worker_events`, which stops at a terminal event and reports a
disconnected worker so the app never waits on a dead job. The library
thumbnail pool is the exception: its request and result channels are bounded
(`MAX_PENDING_THUMBNAILS`, `MAX_PENDING_THUMBNAIL_RESULTS`), so a large folder
applies back-pressure to the scanner and workers instead of growing memory.
The focus workers' results are bounded too: each waits in its worker until the
ones before it were received.
GPU readbacks wait on one-slot channels.

### Memory for AI models

Where the GPU shares the system's memory, Android can neither swap nor reclaim
a graph. On a tablet with 4 GB the preview graphs of a heavy edit do not fit
beside a subject model, and Android ends the app
([measurements](M11_PERFORMANCE.md#memory-while-ai-results-update)). So on
constrained memory a mask or depth job that starts with less than 2 GiB
available takes the previews' memory (`app/ai/preview_memory.rs`):

- The fitted, zoomed, navigation and reduced graphs are dropped, and a running
  rebuild is discarded. The canvas keeps the copy of the last fitted picture
  (`FittedState::Released`). A graph a worker renders in is dropped once it is
  back.
- They stay away for a whole AI update, whose models load one after the other,
  and while a job waits for consent. Edits made meanwhile are not rendered.
- When the last job ends, however it ends, one rebuild from the same proxy
  (`apply_pending_preview_quality`) renders the edit with every new result. Its
  worker also allocates the graph (`ReleasedGraphBuild`), which has no other to
  coexist with.

Another stroke on an object whose image features are cached runs only the small
decoder and leaves the previews alone. AI denoise drops the previews for itself
(`start_ai_denoise`).

Two settings lower what the rest of the process holds meanwhile. Android's heap
keeps freed pages for up to a second, which nearly doubles the peak of a model
that frees its tensors between nodes, so every AI job returns them at once
while it runs (`PromptHeapRelease` in `spawn_job`). And the GPU device
allocates small blocks on constrained memory (`memory_hints`), since a block
stays allocated while anything in it does.

### Synchronization

| Lock | Owner | Holders | Purpose |
|---|---|---|---|
| decode gate (`RwLock<()>`) | `LibraryState`, shared by `decode_gate()` | write: document load and batch-export decodes, and the library job that clears the thumbnail cache; read: library thumbnail, edited-thumbnail, reference-preview and neighbour-prefetch decodes | an interactive decode runs alone; background decodes share the gate and yield; the cache is never cleared under a reader |
| `REFERENCE_PREVIEW_SERIAL` | `app::compare` | the reference-preview worker | one reference decode and render at a time; a worker for a replaced reference finishes before the next starts |
| thumbnail work queue and request receiver | `ThumbnailWorkerContext` | thumbnail workers | short critical sections; never held while decoding |
| rendered-thumbnail permits (counting semaphore) | `calibraw_core::thumbnail_cache` | thumbnail workers rendering a full RAW for a photo without an embedded preview | at most four such renders, fewer with fewer workers, bounding indexing memory |
| `ExtractionPermits` (counting semaphore) | one per media-library scan | its thumbnail workers while reading a photo (preview, display metadata, or XMP, which may read its embedded packet) | at most the thumbnail-worker setting of photo reads at once; the scan has more workers, which serve cached previews without a permit |
| model runtime slot | `calibraw_ai::slot` | the running AI job | one load unit's ONNX sessions at a time, loaded and unloaded together; one session runs at a time; evicted units unload once released |
| `RUNTIME_INIT_LOCK`, runtime probe cache, runtime install lock | `calibraw_ai::runtime` | AI jobs, the Settings runtime picker | serialize ONNX Runtime initialization, probes and automatic runtime installs |
| provider statuses | `calibraw_ai::placement` | AI jobs, Settings | the provider each model's latest session uses |
| out-of-memory records | `calibraw_ai::placement::out_of_memory` | AI jobs, also under the model runtime slot; Settings when GPU AI is switched | which models ran out of GPU memory and when they may retry; a leaf lock, never held while a session is created or run |
| heap release count (`PROMPT_RELEASES`, Android) | `calibraw_core::system_memory` | AI jobs when they start and end | how many jobs want freed memory returned at once, and the process-wide allocator setting that follows from it; a leaf lock, held while the allocator returns its free pages |
| AI run times (`STORE`) | `calibraw_ai::run_times` | AI jobs when one ends; the quality ratings | each quality's model times on this device and their file, written while held; a leaf lock |
| quality-rating snapshot | `calibraw_ai::suitability` | the UI thread rating qualities | the forecast placement and RAM the ratings read, kept two seconds; reads the acceleration settings and the loaded runtime's providers while held, never loads a runtime or a session |
| AI settings (`RwLock`) | `calibraw_ai::config` | the UI thread writes at startup and on Settings changes; AI jobs read | runtime source and model root; never held across a load or download |
| effect inputs (`EffectInputs`) | each `RawGpuPipeline` | threads encoding that pipeline | allocates the image-light map, haze map, broad light map, contour grid or scene emission textures, and the scene bake and its light bake (`calibraw_gpu::pipeline::gpu::scene`, shared by `Arc` with views of part of the image), the first time an effect reads them, the LUT texture when a LUT is uploaded, and the graphics atlas when Text or Image slots are uploaded, and rebinds the passes that read them; encoding holds it only to clone a bind group, never while waiting on the GPU |
| camera look bakes | each fitted `CameraLook`, shared by its clones | the UI thread, document loads, exports and thumbnail workers | the baked table (`OnceLock`) and the last composition with a creative LUT; a leaf lock, never held while a table is computed |
| highlight model cache (`RwLock`) | each full source's `LoadedRaw::highlight_model_cache`, shared by `Arc` with its crops, proxies and tiles | the highlight-fit worker, preview dispatch, preview and detail rebuilds, exports and edited-thumbnail renders | the last sensor statistics and fitted models by black point, clip, AI input and white balance; a leaf lock, never held while measuring or fitting |
| LUT cache | `calibraw_core::luts::LutStore`, shared by its clones | the UI thread, document loads, batch export and thumbnail workers | the recently parsed LUTs; a leaf lock, never held while a file is read or parsed |
| linked LUT folder contents | `calibraw_core::luts::LutFolder`, shared by its clones | the UI thread, the LUT folder jobs, batch export and thumbnail workers | the listed files and the ids of those read; a leaf lock, never held while the folder is listed or a file is read |
| font registry (`RwLock`) | `calibraw_core::pipeline::graphics::fonts` | the UI thread writes at startup and the import worker when a font is imported; previews, exports and thumbnails read while laying out text | the imported fonts by id; never held while a font file is read or parsed |
| text layout cache (`Mutex`) | `calibraw_core::pipeline::graphics::text_layout` | every thread that packs or draws Text | the last 16 laid-out blocks; held only to look one up or store it, never while shaping |
| `SIDECAR_SAVE_LOCK` | `calibraw_core::sidecar::files` | sidecar writers | one sidecar write at a time |
| `KnownEdits` (`Mutex`) | the open photo's `PersistenceState`, shared by its save requests | the save worker | which edits the photo's sidecar was last known to hold; a leaf lock, held only to read or replace the value |
| Lensfun lock (`DATABASE`) | `calibraw_core::pipeline::lensfun` | every lens correction and lens catalog | Lensfun keeps unsynchronized global state, so one thread at a time loads, looks up and configures; the database loads once and stays; a configured correction's pixel passes run without it. A leaf lock |
| decoded-RAW cache state and condvar | `DecodedRawCache` | document loads and the prefetch worker | short critical sections; decodes run unlocked, and a second request for a decoding entry waits on the condvar |
| per-entry lens-correction slot | `DecodedRaw` | document loads and the prefetch worker | held while correcting, so one correction per selection runs at a time |
| per-entry recoloured-copy slot | `DecodedRaw` | document loads and the prefetch worker | held while another camera profile is applied to the decode (reading its DCP); never held with the lens-correction slot |
| XMP review settings (`RwLock`) | `calibraw_core::sidecar::xmp_review` | the UI thread writes at startup and on Settings changes, after waiting for queued rating saves; every sidecar read and save of a desktop or Android library photo reads it | how a photo combines the review in its CalibRaw sidecar with its XMP (`XmpFiles`: by path on desktop, through `StorageManager` on Android), so the library, Develop, pasting, resetting and the rating saver agree; a plain value, never held across a file read |
| serialized-read gate (HDD mode) | `calibraw_core::serialized_reads` | thumbnail, display-metadata and RAW loads, only while HDD mode is on: chosen in Settings, or by default while the library folder is on a hard drive, which its scan asks (`platform::is_on_hard_drive`) | one photo file read at a time; decoding stays outside; a leaf lock, re-entered inline on the holding thread |
| `TextureRetirement` | `PreviewState` | any thread dropping a `PreviewPipeline`; drained by the UI thread | short pushes and one drain per frame |
| `XMP_SAVES` | `calibraw_ffi::android::xmp` | the rating saver and the edit save of library photos | one XMP sidecar read, changed and written back at a time, as a basename sidecar is shared by photos that differ only in extension; a leaf lock held across the storage calls, which do not call back into native code |
| `SESSION` (Android) | `platform/android/background.rs` | the thread opening a window; the one on which the app exits | the running app, which outlives its activity while a task runs; held until an exiting app has saved, so that a window opened meanwhile starts a new app after it |
| session state (Android) | each `Session` | the thread running a frame, for the whole frame | the app, its GPU device and egui renderer; taken after `SESSION`, never before it |
| session wake-up count (Android) | each `Session` | the Java UI thread through `in_front`'s listener, a closing window, the `calibraw-background` thread | a leaf lock, held to count or wait |
| FFI result queues, `REPAINT_NOTIFIER` | `calibraw_ffi::android` | Java callback threads push; the UI thread pops | short critical sections; no JNI call while held |

Apart from the serialized-read gate and the session state, which a frame holds
while it takes any other lock, only these nestings exist, each in a fixed
order: `SESSION` is taken before the session state; the reference-preview serial lock is taken before the decode gate; a
thumbnail worker takes an `ExtractionPermits` permit while holding the decode
gate for reading; a lens correction takes the Lensfun lock while holding its
entry's lens-correction slot; and a decode that owns a decoded-RAW cache entry takes the decode
gate without holding the cache lock, so waiting for an entry never holds the
gate. No code takes the decode gate while holding any other lock in this
table. The serialized-read gate may be taken while holding any of them, but none
of them is taken while holding it. Poisoned locks are recovered
(`PoisonError::into_inner`) where the protected data stays valid, and reported
as errors where it may not.

### Running without a window (Android)

A long task goes on while CalibRaw stays open in the background (Home,
app-switching, screen off), and stops cleanly if the activity is destroyed
(for example, swiped out of Recents). Two parts make that work:

- `TaskService.java`, a foreground service, keeps the process alive while the
  app is in the background. It starts as the activity stops being visible
  (`onStop`), which Android allows for five seconds after that, and ends when
  the activity is visible again (`onStart`), so neither it nor a notification
  exists while the app is on screen. Android ranks its memory far above that of
  a cached app, does not freeze it, and keeps its partial wake lock working in
  Doze. On Android 15+, the service requests `mediaProcessing` for local work
  (exports, merges, AI inference) and `dataSync` only while downloading a model
  (and as the Android 10–14 fallback before `mediaProcessing` existed). Android
  stops it after six hours in the background per day (`onTimeout`).
- `platform/android/background.rs` wraps `CalibRawApp` in a `Session` owned by
  eframe's `WindowApp`. While the activity is paused (`onPause`..`onResume`)
  and a task runs, the `calibraw-background` thread runs `CalibRawApp::ui`
  without drawing so worker results are applied, saved and followed by the next
  job by the same code that does it in front. When the activity is destroyed,
  `WindowApp::on_exit` joins the background thread and runs
  `CalibRawApp::on_exit`.

`app/task_service.rs` is the task's side. The task is whatever blocking
`ProgressDialog` a frame shows (`ShownProgress`), so a new kind of long task
needs no code for the service, and Cancel in the notification is the dialog's
Cancel. Once the activity is no longer visible (`onStop`), the app gives up
what only a visible app needs: optional GPU textures, idle AI sessions, warm
models and, while an export or a merge runs, the open photo's previews, which
rebuild on return.

A finished task is announced once: in a notification while the app is not
visible, in a toast while it is. The notification names the result
(`ProgressDialog::done`), such as "Sky mask ready" above the photo's name, or
"Export finished" above where the files are. A task's own message is read as
its dialog closes, before the autosave reports itself in the same place. Only exports and merges have a toast
(`TaskOutcome::toast`), as the app shows every other result itself and an
error in its dialog. `TaskService` picks one of the two on Java's main thread,
where the activity's state cannot change meanwhile.

From Android 13 on, notifications need a permission. Setup's Notifications
page explains them, and only its Continue has Android ask
(`Platform::answer_notification_explanation`); no task asks by itself. The
service runs without the permission too.

A task that needs the person (the AI consent dialog) stops the service with a
notification that says so. If Android ends the process nevertheless, the
restarted service announces the interrupted task; it does not resume it.
Closing the app (`isFinishing`, or an exit Android records as
`REASON_USER_REQUESTED`) removes the notification and announces nothing.

### Shutdown

Android owns one winit loop per Activity, with eframe's TLS loop cache disabled.
The pinned `vendor/winit` patch exits on Destroy and releases the loop-creation
guard before `android_main` returns, so NativeActivity's synchronous destruction
handshake finishes and a replacement Activity can create its own loop.

A panic on the thread that draws or on `calibraw-background` flushes the
diagnostics and aborts the process (`AbortOnPanic`); android-activity alone would
close the activity and leave the process running. A panic in a frame of the app
aborts before the session state is unlocked, so the other thread never goes on
with an app that stopped halfway. The next start reports the panic.

A lost render device ends the old process after the application runs its exit
persistence work and flushes diagnostics, without painting or tearing down the
lost swapchain. On Android the independent `GpuLossRestartActivity` owns the
notice and its optional restart; the native event thread never waits for a
dialog, because Java lifecycle callbacks wait for that thread to poll. While the
activity is paused and a task runs, the next frame of `calibraw-background` runs
this recovery; without a task, the first frame after the activity resumes does.
wgpu's `Device::poll` panics on a lost device, which would abort the process
before that frame, so the app polls through `calibraw_gpu::poll_device`, which
returns the loss as an error.

`eframe::App::on_exit` empties the warm AI feature set (models unload once
their job releases them), stops Discord presence, persists performance settings
and flushes the pending sidecar synchronously, and at last ends the Android task
service, as the process may end with it. Worker threads are detached. Once the window has closed, the
desktop program ends without running exit handlers
(`platform/desktop/entry.rs`): they would tear down the GPU driver and
Lensfun under threads still inside them.

## GPU resources

`RawGpuPipeline` owns all textures and buffers of one processing graph and a
`GpuBudgetReservation` (RAII) against the process-wide admission limit. On a
computer there is none (the driver reports real OOM), except that on Linux an
integrated or software adapter, whose driver takes GPU memory from system RAM
and may swap rather than report OOM, admits a reservation only up to half of
the memory the system reports free when it is made (`admit_system_memory`).
On Android, whose GPUs share system memory and whose drivers may let the low-memory killer end the app
instead of reporting OOM, two shares of device RAM apply: previews, export tiles
and quality tiers are sized against the working-set budget (RAM / 8, 384 MiB to
1.5 GiB), and allocations are admitted up to the larger admission limit (RAM / 4,
at most 3 GiB), so effects that allocate beside open previews still fit.
An effect whose resources do not fit is left out of the render, never drawn
black (`unrendered.rs`): previews show an error dialog once per failure, while
exports and the full-resolution preview fail rather than lack it.
The LUT texture is sized by its LUT, so it is not part of that plan: it takes
a reservation of its own when a LUT is first uploaded, and pipelines without a
LUT reserve nothing for it.
A graph is built for one `PixelLayout` of its source. A mosaic is
reconstructed and demosaiced from the CFA textures. A preview proxy that
reduces a mosaic is binned to co-sited RGB instead (`BinnedSensor`, built by
`build_region_proxy`), so detail near the reduced resolution cannot demosaic
into false colour: its graph keeps the pixels in the RGB source texture and
replaces highlight reconstruction and demosaicing with
`binned_highlight_reconstruct` and the raster finish program. A monochrome
mosaic (`CfaKind::Monochrome`) replaces them with `monochrome_passthrough`,
which writes each normalized, vignetting-corrected photosite to red, green and
blue of highlight work A, and the same raster finish; its graph plans no dual
demosaic passes and skips chromatic aberration and colour denoise. A rendered
raster takes the raster finish alone. A camera-linear raster (a LinearRaw DNG,
demosaiced by its converter) still holds clipped sensor channels
(`RasterClipping`, detected as the file decodes), so like a binned view it
takes `raster_highlight_reconstruct`, then the raster finish: clipped channels
are rebuilt in white-balanced camera RGB and its vignetting applies after them
as a `LensShadingMap`. Its reduced proxies record where the pixels they
average clipped, as binned views record their photosites. Graphs reused for
new pixels (`upload_raw_tile`) take only sources of their own layout.
The graphs that show a photo with camera profiles to choose from (fitted,
navigation and zoomed crop) size their profile buffer for
`PREVIEWED_PROFILE_BYTES`, so a hovered profile renders on them
(`GpuParams::new_with_profile_color`) without a rebuild; the preview budget
already counts that room.
Compare's Split view and Side by side paint the original beside the edit from
copies the preview graphs render once (`OriginalPictures`,
`app/processing_export/preview/compare.rs`): the fitted graph and the zoomed
crop render the original, copy their output and render the edit again, in the
same frame outside the dispatch gate, or in one job of their worker. The
copies depend on the source and the part of it a graph covers, so they are
rendered again for another `PreviewState::revision`, fitted graph or crop,
never for an edit, and released while Compare does not paint the original;
the full-resolution preview is not shown meanwhile.
Presenting its output is a UI concern: `PreviewPipeline` pairs a pipeline with
its egui registration, so a displayed pipeline cannot outlive or leak its
texture. On Android a replaced detail preview frees its texture immediately
(`free_now`) to return memory before the replacement is allocated.
The editor's previews (fitted, zoomed crop, navigation proxy) render in
batches: each frame submits every pending stage of each preview, at most one
batch is in flight (`PreviewDispatchGate`, opened by `on_submitted_work_done`),
and edits made meanwhile only update the target parameters, so the next batch
renders the newest ones. While a control is dragged zoomed in, the crop alone
follows it and the fitted preview waits until the pointer lifts
(`defer_background_preview_processing`). The navigation proxy follows an edit
that moves the tone statistics the crop takes from it, and waits otherwise
(`defer_navigation_preview`): for the Output stage, and for noise reduction,
chromatic aberration and capture sharpening (`keeps_tone_statistics`), unless
an effect is active. The crop then keeps the statistics and the haze map of the
fitted preview, and renders again with the new ones once that has caught up.
Where the edit moves the statistics and reads maps of the whole image (Dehaze or
an effect, `reads_full_image_maps`), every preview follows the drag, as maps made
from a smaller frame differ. A preview graph
renders its RAW stage from the first of five parts that the change since its
last render reaches (`pipeline/gpu/raw_parts.rs`): Reconstruction (highlights,
demosaicing and luminance noise reduction), Chromatic Aberration, Color
Denoise, Capture Sharpening or Remove. A part that a drag resumes at starts
from a copy of the scene texture made before it, in a texture the graph
allocates on the first such drag and leaves out when the GPU budget cannot
hold it. Uploading another source, or a render of the whole stage, forgets the
last render (`forget_raw`). A preview graph
renders its Output stage from the first of three parts that the change since
its last render reaches (`pipeline/gpu/output_parts.rs`): Scene (scene
adjustments, scene effects and the blurs, Lens Blur among them), Creative
(scene emission, Glow, the creative pass) or View (the view node).
It compares the uniforms as uploaded and the mask slots with the last render's,
each value counted by the shaders that read it, and keeps the work texture
holding each part's input; so a drag of a creative or view control does not
run Lens Blur again, and the output is that of a whole render. Anything else
that writes the work textures or changes what the stage reads without being a
parameter (the RAW and tone stages, exports, a crop's newly inherited tone
statistics) forgets the last render, and uploaded mask layers count for the
first part whose active slots read them. Exports render every part. Where the dispatch
gate's timings show the GPU takes more than about 45 ms for a batch of the
preview that is shown (a device with little memory is assumed slow until it
has timings) and the setting `interactive_preview_fallback` is on (on by
default where memory is constrained, off on desktop), the drag is followed by a second, smaller graph at half the edge
instead (`interactive_preview.rs`): the whole photo at half the fitted edge,
or, zoomed in, the sharp crop's part of the photo at half the crop's edge
(`interactive_crop.rs`), drawn with the crop's coordinates. The sharp preview
keeps merging the stage it owes and renders it when the drag ends or pauses;
the reduced picture stays until that is done. The sharp preview does not start
at the release or pause itself: the reduced preview keeps the edits for another
`CATCH_UP_DELAY`, because the GPU cannot take back a batch it was given and a
control grabbed again within that finds the GPU free. The navigation proxy
follows a zoomed drag here too where it moves the tone statistics, as the
reduced crop takes them from it. There is one reduced graph at a time,
built from the sharp preview's source (the fitted proxy, or the crop's raw);
it counts against the same GPU budget and is dropped when that source changes,
when an export starts, or when the GPU is no longer slow.
Where renders go to a worker (`delegate_preview_render`), a render job owns its graph until its GPU work completes. The UI displays a copy of the last result, accepts further edits and polls the result channel. Replacing the document drops the receiver, so a late job cannot publish into another photo. A crop takes maps and the scene bake from the full frame: when the fitted graph still has to build them (`RawGpuPipeline::holds_shared_inputs`), the crop's edit waits for the fitted render, which builds them on its worker. On the UI thread it waits as well, unless the fitted preview waits for the end of a drag. The fitted render also builds the Glow and Lens Blur maps anew, so a crop with a Glow, or with a Lens Blur wide enough to read its map, waits for it too. A crop with Lens Blur alone does not wait while an edit moves the tone statistics, which it follows with the navigation proxy's map, nor while it has yet to show the fitted preview's last render, so that under a stream of edits the two take turns. A new crop whose RAW stage finishes while a worker has the fitted graph takes the proxy's statistics, and renders from its Tone stage again once the graph is back (`continue_detail_render`). A crop that rendered before the fitted preview, during a drag or with the proxy's maps, renders its Output stage again once the fitted preview has rendered every edit, and only if that built something the crop shares (`RawGpuPipeline::shows_outdated_inputs_of`, `refresh_outdated_crop`).

The fitted preview graph is built with mask layers for its masks plus spare layers in steps of four (`fitted_pipeline_options`, `preview_mask_layer_capacity`), not every layer the editor allows; one with fewer layers than masks is rebuilt (`fitted_mask_capacity_stale`) and keeps showing its last frame until then. On Android the fitted and zoomed graphs are sized against shares of the RAM-scaled working-set limit that remain after an export tile and the navigation graph (`MobilePreviewRole`, `bounded_mobile_preview_edge`); a Preview graph accounts only for its RGBA8 readback, since RGBA32F readbacks need `ProcessingQuality::High`. Where the platform allows (`PlatformCaps::full_resolution_preview`), an idle editor renders the whole photo from the native RAW on a worker thread with its own graph and shows the scaled result (`app/full_resolution.rs`) in place of the fitted texture while the fitted output is unchanged.
Each mask effect is described once, in the effect registry of `calibraw-core`
(`pipeline/masks/effects/`): its shader ID, the lanes its settings pack, the passes it
runs in, how far it reads and which scene inputs it needs. Validation, export-tile
halos and scene depth generation read it there; `calibraw-gpu` writes the IDs, lanes
and the creative pass's per-slot dispatch into the creative module (`effect_wgsl.rs`)
and decides from it which passes and maps to prepare. Fog, Smoke, Grain and Vignette
read the photo and the scene through `mask_effects/effect_api.wgsl` and `medium.wgsl`;
Relight shades the scene's surfaces through the scene bake
(`shaders/scene/geometry.wgsl`).

Every mask effect and the scene it reads compile into one module
(`creative_effects.wgsl` with `mask_effects/`), and every effect pass binds the same
scene, so an effect may read any of it whichever pass it runs in. An effect names what
it reads in its registry row (`scene: [Geometry, LightBake, AirLight]`), and
`GpuParams::needs_*` build only that:

- **The scene bake** (`calibraw-gpu/src/pipeline/gpu/scene/`, `shaders/scene/bake_*.wgsl`)
  holds, once per depth result and unedited scene, up to two surfaces per pixel (depth,
  normal, colour and how much the near one covers; the photo says which surface a pixel
  shows, and only depth that agrees with a surface is spread over it) and the working image,
  in the full-image frame at the working size, so every crop and export tile reads
  the same values. The preview or export pipeline that renders the whole image owns it,
  filling its working image itself; views of part of it share it. A pipeline whose
  parameters hold no depth result keeps its bake but binds effects to an empty one, so
  they see no geometry. `geometry.wgsl` is how effects read it: `scene_pixel` gives the
  two surfaces, `scene_split` and `scene_blend` shade each on its own. The camera
  (`camera.wgsl`) maps the depth model's disparity to distance and defines the control
  depth sliders use. Depth Range masks select on the same scale,
  derived on the CPU (`SceneDepth::selection_map`), except those saved before schema
  16, which keep selecting in disparity (`DepthRangeScale`).
- **The light bake** (`scene/lights.rs`, `lights_common.wgsl`) holds a shadow cube per
  light, each surface's visibility of it and, for the air, the share of each light that
  reaches a view ray, past what blocks it by the light's Penetration.
  `scene_lights.wgsl` turns Relight's lights and Light Rays' sources into lights in
  that frame (a flat plane without depth) and receivers read them: `medium.wgsl` is
  what Fog and Smoke share to scatter them, and Light Rays draws the
  light the air scatters along each view ray from that share (`light_shafts.wgsl`);
  its 2D style draws without depth (`light_shafts_flat.wgsl`).
- `scene_environment.wgsl` is the scene's light as effects receive it: its ambient
  level, the photo's coarse colour and the light sources in the photo.
- `scene_emission.wgsl` makes effects that emit over an area (a self-illuminating
  Glow, Neon's lines) lights too. Each emitter gives its radiance at a full-image
  point from full-image inputs only (its parameters, its mask in the full-image mask
  atlas, the contour grid of the tone stage), so every export tile and zoomed view
  builds the same coarse emitter grid at the start of its output stage. Two passes
  then spread that grid with inverse-square falloff over the scene's surfaces and
  along view rays through the media's depth cells, and receivers read only those
  maps, whatever the number of emitters. A new emitter is one case in
  `scene_emission_slot_at` and `scene_emission_present`, and one in
  `MaskEffect::reads_full_image_mask`. Emitters cast no shadows.

The bake depends on the scene and the depth result, the light bake on the lights'
placement and the bake, not on the rest of the edit, and each is rebuilt when any of
them changes.

Costly work has two tiers (`RenderTier`): previews render Draft while a control, a
handle or the view is dragged, and render the Output stage again in Final once it is
released (`refine_draft_render`); exports always render Final. Draft builds the light
bake and the air light more coarsely, and gathers the effects whose registry row says
`draft: true` (Lens Blur, and the Glow, whose slot narrows it to the Shape style,
`MaskData::has_draft_tier`) more coarsely; it coarsens detail, never the look, and Final
does not depend on it. A partial Output render counts the tier as read by the parts
with an effect that has a Draft tier or reads the scene bake: such a part keeps a
Final result through a Draft render it does not otherwise need, and renders again
when a Final render finds a Draft result in it. Lens Blur's resources and the scene
lights are prepared in the tier only by renders that run a part reading them
(`prepare_tiered_effects`), so a part kept keeps what it was rendered from.

The Glow (`styled_glow.wgsl`, `pipeline/gpu/styled_glow.rs`) spreads light up to a
quarter of the image, past any export halo. Its near octaves come from a pyramid each
pipeline builds from its own creative input, within the halo; its wide ones from a
full-image map of what each Glow slot emits, averaged over a grid of the whole image
that never has more cells than the render has pixels, so every cell holds light even in
the small previews that follow a drag. A pass of its own adds up every level but the
finest at a quarter of the resolution (`build_styled_glow_wide`), and the creative pass
reads that sum and the finest level instead of each level per pixel. A pipeline that
renders the whole image rebuilds the map in its output stage whenever a Glow is active,
averaging each cell in one pass, and zoomed views share it (`share_styled_glow_map`);
the fitted preview then renders before the crop. An export builds it in a prepass over
every tile after the tone prepass (`begin_export_styled_glow`), running each tile up to
the creative input. The map adds up only each tile's core, so that prepass gathers and
composites Lens Blur only over the core and the reach of the Blur stages after it
(`DefocusRead::for_styled_glow_map`). The effect uniforms tell the shader whether each
part is ready. Motion, Streak and Star build their streaks from the map's first level
alone, in as many passes as the longest streak needs, and keep them in the map
texture's second set of layers, so they are shared and exported with it. A level or
pyramid that no slot reads is not built.

Surface (`mask_effects/surface.wgsl`) measures detail on the input of the scene effects
pass, as Texture and Clarity do, and changes that pass's output before the blurs run. Its
cascade keeps edges, so it is not the detail pyramid of those two, but it uses the
pyramid's textures once they are done with them, and its levels carry the sums of the
detail split so far, so the pass that applies it reads one level. Its Glow is wider than
an export halo, so it reads a small map of the whole photo that is built with the tone
stage like the haze map (`FullImageMap::BroadLight`): a histogram of the light in each
cell, from which the mean in and around the cell is taken for each brightness.

Export geometry (`geometry_resample.rs`, `geometry_resample.wgsl`) resamples the
rendered photo through crop, turns, flips, rotation, perspective and the lens map
on the GPU, from a source held in CPU memory. A first pass finds the source
rectangle each 64-pixel square of the output reads (`GeometryFootprint`) before the
photo is developed: only the final tiles that meet their union render, and only it
is kept as the source. The prepasses still cover the whole photo. Bands of output
then upload only those rectangles, at most 32 MiB at a time, reserved against the
working-set limit. The shader mirrors `GeometryInverseMap::source_position` and
`LensGeometryMap`, which map the same positions on the CPU for thumbnails and the
editor. Each band stays in a GPU buffer for its reader (`ResampledBands`): rows read
back as linear RGB for the CPU to finish, or, for 8- and 16-bit sRGB, finished first by
`output_finish.wgsl` (final-size sharpening one row behind the band, the watermark,
`apply_output_encoding`) and read back packed. Every dispatch is bounded by the
driver's workgroup limit (`work::separate_dispatch_workgroups`) and awaited before the
next, except the band's last finishing dispatch, which its readback awaits.

Compiled programs are shared through `RawGpuProgramTemplate` and the persistent
pipeline cache. Rust/WGSL layout contracts are tested in
`calibraw-gpu/src/pipeline/gpu/layout_contract_tests.rs` against the modules the
production `ShaderManager` composes.

## Platform boundaries

- Android: `calibraw-ffi` exposes content-URI storage, document pickers,
  MediaStore publishing, the service long tasks run in and the MediaCodec replay
  encoder. Java classes live in `android/app/src/main/java/de/duecki/calibraw`.
- `calibraw-ui/src/platform/` decides platform differences once. Everything
  else compiles on every target and branches at run time:
  - `PlatformCaps` (`form_factor`, `storage`, `memory`,
    `tasks_run_in_service`, `configurable_ai_runtime`, `video_encoder`,
    `can_restart`, `linked_folders`, `virtual_copies`,
    `edited_thumbnails`) is what views and handlers read. Views take it, or
    `app.caps()`, and return actions; leaf widgets without the app use
    `PlatformCaps::CURRENT`. Data that already names its kind is matched
    instead: `SidecarTarget` and `ExportDestination`.
  - `Platform` (`Arc<dyn Platform>`, in `CalibRawApp::platform` and
    `LibraryState`) is the service behind actions: the Android bridge's
    pickers, media library, sidecars, thumbnails, publishing, clipboard,
    task service, system bars and replay encoder, and the desktop's settings
    and cache folders and GPU-loss restart. Its default methods answer
    "unavailable" or do nothing, so a backend implements only what it has;
    `release_free_memory` defaults to the heap purge every backend shares,
    which tests replace to observe it.
    `platform/android.rs` wraps `calibraw-ffi`, including the hardware
    keyboard Java's `HardwareKeyboard` reports (whether one is attached, which
    shows the Keyboard settings, and its layout for shortcut labels) and the
    system clipboard that text fields copy and paste through, as egui-winit
    keeps egui's clipboard inside the app there (`app/text_clipboard.rs`),
    the game controller input the `vendor/winit` patch hands over, and the
    on-screen keyboard (`set_soft_keyboard`), which Java's `SoftKeyboard`
    shows for an input view of its own; `vendor/winit` leaves it alone;
    `platform/desktop/` holds the
    window entry point, the Flatpak portal, Discord IPC, on macOS the menu
    bar (`macos_menu`, whose Settings… reaches the app through
    `take_settings_request`), on Linux the Wayland touchpad pinch winit does
    not forward (`wayland_pinch`, handed to egui through
    `take_input_events`), the keyboard layout in use
    (`keyboard_layout/`: the compositor's or X server's keymap through
    libxkbcommon, `MapVirtualKeyExW` on Windows, `UCKeyTranslate` on macOS),
    which `keyboard_layout` hands to the shortcut labels once a frame, the
    game controllers gilrs reads on a thread (`gamepad`, handed over through
    `take_gamepad_input` as `GamepadInput`, which `app/gamepad.rs` turns into
    keys on every platform), on
    Windows the NVIDIA driver profile that keeps G-SYNC off for the window,
    and "Open with": `open_requests` holds the newest request (command-line
    paths, the files a later launch handed over, the files macOS sends to
    the app delegate through the `vendor/winit` patch), classified as
    `OpenRequest`, which the app takes through `take_open_request` once it
    may open a photo; `single_instance` lets a launch with files hand them
    to the running window (`org.freedesktop.Application` on the D-Bus session
    bus on Linux, a per-session named pipe on Windows) before it starts a
    diagnostics session or a window; on Linux `wayland_activation` raises the
    window with the launcher's `xdg_activation_v1` token. `ui_wake` wakes the
    UI for the menu bar and the open requests.
  - Stateless desktop services are free functions: `FileDialog` (`rfd`),
    `trash`, `show_fatal_message`, camera-profile search folders.
  - `platform::fake::FakePlatform` (tests) takes any `PlatformCaps` and
    scripted media-library contents and records the services called.
- The focus point of a photo is the one its camera recorded: in the maker note,
  where most makes state it, each in its own layout, or in the standard EXIF
  subject position (`exif_metadata/focus_point.rs` in `calibraw-core`). It is
  never estimated; a photo that records none shows its middle at 100% and no
  box. What is sharp is measured from the pixels, alike for every camera:
  `SharpnessMap` (`pipeline/focus/`) scores small cells, and `SharpEdges` traces
  the edges that stand out of the noise in the sharp ones. The library measures the
  camera's picture, before edits (`FocusPicture`), Develop the photo's samples
  (`source_focus`). Frames of a burst with the same exposure are compared at
  their focus points (`ui/library/focus/bursts.rs`). The result marks and
  filters photos; it changes no rating or flag and is saved in no sidecar.
  `ui/focus_marks.rs` draws the outlines and box in both places; the Focus overlay
  is painted over the preview and reaches no render or export.
- Library storage lives in `ui/library/folders/` (folders on disk) and
  `ui/library/media_library/` (the Android library); `ui/library/sources.rs`
  dispatches on `PlatformCaps::storage`.
- The Android library has one `LibraryStore` per place photos live:
  `FileLibraryStore` (`.library`, by path) and one `TreeLibraryStore` per linked
  folder (the Storage Access Framework, no manifest permission).
  `StorageManager` picks the store from the photo's URI, so Rust keeps treating
  URIs as opaque. Linked photos are `calibraw-tree://{key}/{path}/{name}`, as a
  document URI gives no parent and can change on rename. Android's persisted
  read-write grants are the list of linked folders; the LUT folder
  (`LutFolderStore`, read through `platform/android/lut_folder.rs`) keeps a
  read-only one, and unlinking either folder leaves the other its access when
  both are the same. `TreeLibraryStore` replaces a file by
  writing beside it and renaming, as SAF has no atomic replace, and the next read
  restores a sidecar a crash left moved aside. Native code reads and writes AI
  companions by path, so a linked photo's live in the cache and are copied with
  `fetch_photo_companion` (document load) and `publish_photo_companion` (after the
  job).
  XMP sidecars (`IMG_0001.CR3.xmp` or `IMG_0001.xmp`) are copied to the cache to
  be read and published from it like `.calibraw` sidecars
  (`calibraw_ffi::android::xmp`); `<photo>.xmp` and the files of every virtual
  copy are renamed and deleted with their photo, as `raw_companion_paths` does
  on desktop. Native code names a version's files by their suffix
  (`version_suffix`), and `CompanionName` takes such names apart in Java. The
  library listing has one record per version.
- Android exports go where Settings › Export folder says
  (`PublishedExportLocation`): MediaStore's `Pictures/CalibRaw`, beside the
  photo through its `TreeLibraryStore` (`storeExport`), or a folder picked
  for each export task. A task takes its `TaskLocation` when it starts; with
  Ask it waits in `ExportState::folder_request` for the picker. The picked
  folder's grant is never persisted, so it stays out of `LinkedFolders`, and
  it is written through a throwaway `TreeLibraryStore`. A copy into a folder
  that fails falls back to MediaStore, and the person is told.
- Media-library previews: Java owns the cache directory (`ThumbnailCache`:
  trimming, size, clearing); `calibraw-ffi` names, reads and writes the files in
  it, so a cached preview needs no JNI call. The listing reports the size and
  time of each photo's sidecar and XMP sidecars. The folder cache
  (`calibraw_core::display_metadata_cache`, one file per folder in the same
  directory) keeps each photo's dimensions, a summary of its sidecar and the
  review its XMP records, the last checked against its `XmpSources` (both XMP
  sidecars, the name looked for first, and the photo for its embedded packet).
  So a scan shows final tile shapes and ratings at once and reads a sidecar or
  an XMP once per change (`ui/library/media_library/catalog.rs`,
  `ui/library/deferred_metadata.rs`). The cache keeps a color label by the name
  the XMP gives it, so changed label names need no new read. A tile's rating
  combines the two as
  `xmp_review::resolve_review_from` does, the sidecar's standing in until the
  XMP is read; reading XMP takes an
  `ExtractionPermits` permit, as it may read the photo; only the XMP sidecars the listing
  shows are read, unless the app wrote the photo's since, as a name a linked folder
  lacks would list the folder again. A scan runs `MEDIA_LIBRARY_PREVIEW_WORKERS`
  workers; `ExtractionPermits` keeps photo reads within the worker setting.
- Edit replay picks FFmpeg or the platform encoder from
  `PlatformCaps::video_encoder` (`services/replay/video.rs`).
