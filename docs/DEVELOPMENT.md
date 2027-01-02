# Development

Use Rust 1.95 with LibRaw, Lensfun, libclang, and the platform graphics
dependencies. Crate ownership, dependency rules and threading contracts are in
[ARCHITECTURE.md](ARCHITECTURE.md).

```sh
cargo run -p calibraw-ui --bin calibraw --release
```

A launch with files hands them to the CalibRaw window already running on
Linux and Windows (the installed one too) and ends. Pass `--new-window` to run
a development build with files in a window of its own:
`cargo run -p calibraw-ui --bin calibraw --release -- --new-window PHOTO`.

Release builds on every platform use the LibRaw master commit pinned as
`libraw_revision` in `Cargo.toml`, because LibRaw releases up to 0.22.2 lack
cameras such as the Sony A7 V. A distribution LibRaw still builds and runs,
but cannot open those cameras. To develop against the pinned commit on Linux
(macOS needs the extra flags in `build-macos.yml`):

```sh
scripts/build_libraw.sh "$HOME/.local/calibraw-libraw"
export PKG_CONFIG_PATH="$HOME/.local/calibraw-libraw/lib/pkgconfig"
export LD_LIBRARY_PATH="$HOME/.local/calibraw-libraw/lib"
```

LibRaw's Nikon HE/HE* decoder (intoPIX TicoRAW, a patent-licensed codec) is
never built: `scripts/build_libraw.sh`, the Android build and the Flatpak
manifest compile `packaging/libraw/nikonhe-disabled.cpp` in its place, so those
files fail to open with `RefusedFormat::NikonHighEfficiency`. HEIC/HEIF (HEVC)
has no decoder and is not a recognised extension
([README](../README.md#not-supported)). Keep the stub's functions in step with
LibRaw's `nikonhe.cpp` when moving the pin; the Android build stops if
`nikonhe.cpp` disappears.

To move the pin, update `Cargo.toml`, `scripts/build_libraw.sh`,
`android/app/src/main/cpp/CMakeLists.txt`, the Flatpak manifest and the
`libraw-<commit>` cache key in `build-linux-appimage.yml` together.

Lensfun works the same way: every platform builds the master commit pinned as
`lensfun_revision` and bundles its profile database, because the last release,
0.3.4 from 2023, lacks newer lenses. Master's API differs from 0.3.x, so a
distribution Lensfun is not used; without the pinned build, lens correction is
disabled. To build it on Linux or macOS:

```sh
scripts/build_lensfun.sh "$HOME/.local/calibraw-lensfun"
export PKG_CONFIG_PATH="$HOME/.local/calibraw-lensfun/lib/pkgconfig"
export LD_LIBRARY_PATH="$HOME/.local/calibraw-lensfun/lib"
```

Combine these with the LibRaw paths above when using both. To move the pin,
update `Cargo.toml`, `scripts/build_lensfun.sh`,
`android/app/src/main/cpp/CMakeLists.txt`, the Flatpak manifest and the
`lensfun-<commit>` cache key in `build-linux-appimage.yml` together.

## Checks

The local `vendor/winit` dependency contains the Android Destroy/recreation
backport and the macOS `application:openURLs:` forwarding; see its
`CALIBRAW_PATCHES.md` before updating winit. Keep the upstream license and
remove each patch when a compatible release includes it.

`vendor/wgpu`, `vendor/wgpu-hal`, `vendor/wgpu-core` and `vendor/naga` patch
wgpu 30.0.2; read each `CALIBRAW_PATCHES.md` when updating wgpu. Delete
`vendor/wgpu-core` when moving to wgpu 31 or later, which includes its fix.

Ordinary CI runs these on every push and pull request; run them before
finishing a change:

```sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets --all-features -- \
  -D warnings -W clippy::perf -W clippy::large_stack_arrays \
  -W clippy::redundant_clone -W unreachable-pub
cargo test --locked --workspace --all-targets
cargo xtask arch-check
cargo xtask cfg-ratchet
cargo xtask jni-contract
cargo xtask ui-lint
cargo xtask migrations
cargo xtask file-types
cargo xtask translations
cargo deny check
```

- `cargo xtask arch-check` enforces the crate dependency rules listed in
  ARCHITECTURE.md against `cargo tree -e normal,build --target all`.
- `cargo xtask cfg-ratchet` counts the `cfg`, `cfg!` and `cfg_attr`
  conditions that mention `target_os` in every Rust file under `crates/` and
  `xtask/`, tests included, and compares them with `xtask/cfg-baseline.txt`.
  It fails when a file's count rises or a file gains its first one; a drop
  passes, and `--update` lowers the baseline (it refuses while any count
  rose). Directories that own platform differences are exempt and listed in
  `ALLOWED_DIRECTORIES` in `xtask/src/cfg_ratchet.rs`. Raising an entry is a
  reviewed edit of the baseline file.
- `cargo xtask jni-contract` checks every Rust JNI export and Java `native`
  declaration, and every Rust-to-Java call, against each other.
- `cargo xtask ui-lint` reports UI code that bypasses an established shared
  control (`DragValue` instead of `NumberField`, raw `ComboBox`, `egui::Slider`,
  singleline `TextEdit`, `Window`, egui menus, egui buttons or
  `CollapsingHeader` instead of `moduwu_design::disclosure`) or re-exports
  Moduwu items.
  Findings are keyed by rule, enclosing function and source line, so moving
  code keeps its approval but replacing one bypass with another does not.
  Approved findings live in `xtask/ui-lint-baseline.json`, each with a reason;
  stale approvals fail too. `--suggest` prints entries for new findings, whose
  reasons must be written before they pass. Review baseline changes like code.
- `cargo xtask migrations` lists every `migration: remove in vX.Y.Z` marker
  under `crates/` and fails once the workspace version reaches one, or when a
  file in `crates/calibraw-core/src/migrations/` has no marker. Bumping the
  version for a release therefore requires deleting the migrations it retires.
- `cargo xtask file-types` checks the file types the packages register for
  "Open with" against the extensions CalibRaw opens
  (`SUPPORTED_RAW_EXTENSIONS` and `SUPPORTED_RENDERED_EXTENSIONS`): the
  `MimeType=` and `Exec=` lines of `packaging/linux/*.desktop` and the
  generated `packaging/windows/file-associations.iss`. An extension added to
  either list fails until its entry in `xtask/src/file_types.rs` says which
  type it registers as; `--update` then rewrites the packaging files.
- `cargo xtask translations` finds interface text that some language would show
  in English. It fails when
  - the catalogs in `crates/calibraw-ui/locales/` do not all translate the same
    texts with the same placeholders, or a sentence is copied into one instead
    of translated;
  - a literal passed to `tr` or `tr_fmt` is in no catalog, or a label, title or
    description that `tr` reads from a field, function or constant (of
    `calibraw-core` and `calibraw-ai` too);
  - `calibraw-ui` gives a literal without `tr` to a `moduwu_design` control or
    an egui call that draws it;
  - a sentence of `calibraw-ui` (three words or more, starting with a capital)
    is in no catalog, outside logs and error details.

  It reads names, not types. It does not see a short label that reaches the
  screen through a variable, array or own function, a translated text passed on
  without `tr`, a sentence that starts with a placeholder or in lower case,
  errors of other crates, or the Android app's Java code. A new constructor
  that takes text by position goes in `TEXT_ARGUMENTS` in
  `xtask/src/translations.rs`. Text that stays English on purpose is listed in
  `xtask/untranslated.json` with its reason; entries that no longer match
  anything fail too.
- `layout_contract_tests` in `calibraw-gpu` compare Rust uniform/storage
  structs, buffer bindings and shared constants with the WGSL modules the
  production `ShaderManager` composes. They need no GPU.
- `cargo xtask loc [--json PATH] [REPO...]` reports production, test and build
  line counts. It walks each crate's module tree from `cargo metadata` targets;
  `#[test]`, `#[cfg(test)]` items and test modules count as tests, and blank or
  comment-only lines are excluded from code totals. Pass `../moduwu-design` to
  count the design library with the same method.

Code compiled only for Android is not checked by host builds. After changing
`cfg(target_os = "android")` code, check the Android library with the
environment `cargo xtask build-android` uses:

```sh
export ANDROID_NDK_HOME="$ANDROID_SDK_ROOT/ndk/28.2.13676358"
host="$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64"
CALIBRAW_LIBRAW_ROOT="$PWD/android/native/libraw/arm64-v8a" \
CALIBRAW_LENSFUN_ROOT="$PWD/android/native/lensfun/arm64-v8a" \
ORT_LIB_LOCATION="$PWD/android/native/onnxruntime/arm64-v8a/lib" ORT_PREFER_DYNAMIC_LINK=1 \
BINDGEN_EXTRA_CLANG_ARGS="--target=aarch64-linux-android26 --sysroot=$host/sysroot" \
LIBCLANG_PATH="$host/lib" CARGO_TARGET_DIR=target/android-check \
  cargo ndk -t arm64-v8a check --locked -p calibraw-ui --lib
```

The staged LibRaw, Lensfun and ONNX Runtime come from the Gradle native build
(`cargo xtask build-android-libraw` and `build-android-lensfun` run it). Test
targets are host-only and do not build for Android.

### Screenshot and numerical baselines

`CALIBRAW_BASELINE_DIR` names one persistent folder outside every checkout
(for example `~/calibraw-baselines`); never `/tmp`, `target/` or a path inside
a worktree. `cargo xtask baseline-run LABEL [--filter FILTER]` creates a new
`<UTC date>-<revision>-LABEL` folder (it refuses to reuse one), records the
CalibRaw and Moduwu revisions, the `Cargo.lock` hash, command and environment in
`run-manifest.json`, and captures the GPU UI review into it. The default theme
is captured in every state at three desktop window sizes, two phone sizes and
two tablet sizes; phones and tablets run with Android's capabilities. The other
themes are captured only where they differ from it: the designs, which change
colours and no layout, in a few states that show every colour; compact density
in the smallest docked window; German at the largest interface sizes; Japanese
in the Library and Settings. States include a vertical photo, a monochrome
sensor's photo, populated masks and a populated library and filmstrip
(`app/ui_review_tests.rs` lists them). `--filter` takes comma-separated
substrings of `theme/size/state.png`. The review builds with debug
assertions, so egui's checks fail it, such as one id used by two widgets in
different layers; CI has no GPU and does not run it. A state that drives
controls asserts that its input reached them (`mask-brush-rail` taps the
Portrait brush rail's mode, drags Size on its button and opens its slider),
so a moved control cannot leave it passing without running them.

`cargo xtask baseline-compare BEFORE AFTER [--tolerance N] [--diff-dir DIR]`
compares two runs pixel by pixel, reports missing, resized and changed
captures, and optionally writes diff images (changed pixels in red). The
review harness is deterministic, so structural changes are accepted at
tolerance 0. Each run directory contains its capture list in `run-manifest.json`.

GPU-backed tests that need extra tools are ignored by default and run
explicitly, for example the end-to-end edit replay (needs a wgpu adapter and
FFmpeg with libx264):

```sh
cargo test --locked -p calibraw-ui --lib services::replay -- --ignored --test-threads=1
```

### AI parity

`crates/calibraw-ai/tests/parity.rs` runs every published AI model through
its public job API on one fixed input from the Demo photos and compares the
result with a golden in `data/ai-parity/`: IoU for masks, mean and maximum
difference for depth and denoise, PSNR for Remove. Run it for every change
that touches `calibraw-ai`; a CPU run of unchanged code reports
`bit-identical`.

```sh
CALIBRAW_PARITY_PHOTOS=/path/to/Demo \
  cargo test --locked -p calibraw-ai --test parity -- --ignored --nocapture
```

The inputs are pinned by SHA-256. Models come from the desktop model folder,
or `CALIBRAW_PARITY_MODELS`; `CALIBRAW_PARITY_DOWNLOAD=1` fetches missing
ones and a missing automatic ONNX Runtime. `CALIBRAW_PARITY_RUNTIME` loads a specific ONNX Runtime library, and
`CALIBRAW_PARITY_GPU=1` keeps GPU acceleration on to compare GPU sessions
with the CPU goldens. `CALIBRAW_PARITY_BLESS=1` rewrites the goldens and
their pins from CPU sessions; do it only for an intended output change, and
review the new goldens like code. Only the Remove case renders on the GPU
before inference, so its goldens hold only on the adapter that blessed
them. Both denoise cases run directly on sensor data. The file header documents the formats.

### AI quality ratings

A feature's quality setting decides its models wherever the feature is used;
no tool picks a quality of its own. An object selection runs the Object
quality's models in a mask, the subject refinement and Remove alike
(`CalibRawApp::object_models`). A quality applies to results made from then on.
Changing the Subject, Sky or Scene depth quality also stops the open photo's
older results from being reused (`MaskState::note_quality_changed`), while a
photo opened later shares the results its edit holds, whatever their quality.

Desktop Remove defaults to Big-LaMa. FLUX 512 and 1024 share the five files in
`flux-remove-1/` under the model root. Each pass generates at its crop's
size, up to 512px or 1024px. On CPU, the four transformer steps can take
several minutes per crop.

AI denoise offers Greycard Fast by default and Greycard Best. Its cost
depends on the number of RAW sensor tiles, so it has no fixed per-photo
time rating. Each download covers both Bayer and X-Trans.

Sky masks default to Low, SkySeg, on every device. High takes the sky that the
scene depth model predicts beside the depth, at the largest size the device
offers (1008 px, 756 px on phones and tablets) whatever the scene depth quality
is, because at 504 px that model loses thin wires that SkySeg keeps. A photo
whose scene depth was already made at that size gives its sky to the mask
(`SkyMaskQuality::sky_of`), and a High mask made first gives its depth to the
photo's depth effects (`AiMaskResult::Sky`), so an AI update makes the sky
before the depth and runs the model once.

The depth model also takes mirrored sky in still water for sky. High therefore
looks a second time, at 504 px, when an area lies below all other sky with a
clear gap between, and drops the area if the model hardly sees it there
(`models/false_sky.rs`). Low has no second look and keeps what SkySeg finds.
Water that touches the sky at the horizon has no gap and is not checked.

Settings and setup rate each Subject, People, Sky, Object and Scene depth quality
for the device (`calibraw_ai::suitability`): green Recommended or Runs well,
yellow Slow here, red Too heavy, with where it runs, about how long one use
takes, its download and, where RAM limits it, the RAM it needs. Red qualities
stay selectable. Setup preselects the recommended quality of every feature
whose quality the user has not chosen, except Sky, which starts at Low.

A use's time is the sum of its models' times, session loading included
(a job of several models loads them again each time, unless they share a
load unit such as SAM's encoder and decoder, see `slot`). Each model's
time is the median of its last five successful jobs for that quality on this
device (`run_times`, saved as `run-times.json` in the model folder and
ignored on other hardware), or before it has run, its reference time scaled by
the assumed speed of the device's GPU or CPU. The references in
`suitability.rs` are desktop times (RTX 4070 Ti, Ryzen 7 5700X3D) and Pixel 7
Pro times, both high-end devices. Every finished job logs one diagnostics line
per model, which is how to measure them again:

```text
AI run time: BiRefNet General-Lite 768 0.612 s on the GPU (subject-low)
```

Delete `run-times.json` first, or the ratings show the old times. On Android
read them with `adb logcat | grep 'AI run time'`. The limits (`Pace::limits`)
are 5 s Good and 12 s Slow for an Object selection, and 8 s and 25 s for a
Subject, People or Sky mask or a photo's scene depth.

### Shader stability

- Read textures, samplers and other resource handles directly from module bindings. Pass coordinates, indices or sampled values to helpers. Passing handles through functions has crashed the Mali native compiler during pipeline creation. The `no_handle_arguments` contract checks composed shaders.
- Bound work per invocation as well as work per dispatch. For a filter over active mask layers, traverse the slots once in mask order and stop at the bound output capacity. Repeated slot searches inside a tap loop multiply the work for every pixel. Preserve the order of taps and sums when splitting a pass.
- Route image-sized processing through `WorkEncoder`. Its banded entries use 8×8 workgroups, name the global invocation `dispatch_gid`, and obtain image coordinates through `Common::dispatch_id`. Use `Common::dispatch_group` for group coordinates. Check the rounded-up invocation against the destination extent before accessing it, keeping barriers uniform across a workgroup. A separate submission path such as export geometry must bound its own rectangles, honor the applicable driver limit, pace submissions and stop on failed waits or device loss. Scope driver workarounds to the adapter and driver for which there is evidence, and list each in [Device and driver workarounds](DEVICE_WORKAROUNDS.md).
- A pass that is cheap for some texels and costly for others, as one that returns early in the sky, also bounds its bands with `PassWork::uneven`. Bands are sized from measured time, and bands over cheap texels would otherwise size the costly ones.
- Size buffers, dispatch grids and layer strides from the same allocated extent, including rectangular maps and partial edge tiles. Use the logical full-image grid for sampling and the allocated width and height for storage indexing. Bound layers by the actual texture view or buffer capacity. For effect maps and pyramids use `allocate_effect_resources` to check texture and storage-binding limits, reserve the complete resident footprint (including mip levels and simultaneous scratch resources), and return allocation errors before publishing the resources.
- When a shader change makes a pass read further around a pixel, widen its reach in Rust in the same change. An export tile's passes write only what later passes read of them (`ExportOutputBounds`, `DefocusRead`, and the `raw_rect_before_*` rectangles of the RAW stage). Nothing clears the rest of the work textures: it holds what an earlier tile, or an earlier pass of the same tile, left there, and a pass that reads past the bounds uses it without any error.
  - An effect declares its reach in its registry row (`EffectReach`), which the tile halo and the bounds both use. Other passes use the `*_SUPPORT` and `*_REACH` constants, most of them in `processing/tiles.rs` and `gpu.rs`. A pass without bounds covers the whole padded tile but still needs the halo (`required_export_tile_halo`) to reach far enough.
  - Final tiles that start from the kept creative input load only what `RawGpuPipeline::creative_input_reads` names of it and of the RAW-stage scene. A creative effect that starts reading the unedited scene around its pixel, not only at it, must widen `CreativeInputReads::scene`.
  - `LightRead` bounds the air light's grid, not a work texture. A read past it is clamped to the grid's edge, so it gives wrong light rather than old pixels.
  - Previews run the output passes over their whole image and do not show such a mistake. Render parity can miss it, because its photos fit in one tile. Check an export that spans several tiles for seams and misplaced patches.
- Keep optional effect pipelines lazy: no startup, idle or after-update step compiles a program the open edit does not use, as one effect's compile that crashes a driver would then crash it without the effect ([#192](https://github.com/Duecki1/CalibRaw/issues/192)). Identify the entry and specialization in compile diagnostics. When upgrading Naga or wgpu, recheck the HLSL array layer queries and validate emitted Vulkan binaries with `spirv-val` for the layouts and image queries in [the Naga patch notes](../vendor/naga/CALIBRAW_PATCHES.md). For a native compiler crash, exercise pipeline creation on the affected backend with a cold cache.
- CI runs `spirv-val` on the emitted SPIR-V for Vulkan 1.0 through 1.3, including the standalone preview histogram and clipping shaders. To run this check locally without a GPU, build the pinned validator with `bash scripts/build_spirv_val.sh /tmp/calibraw-spirv-tools`, then run `CALIBRAW_SPIRV_VAL=/tmp/calibraw-spirv-tools/spirv-val cargo test --locked -p calibraw-gpu --lib shaders_validate`.
- Run `cargo test --locked -p calibraw-gpu` for shader and layout contracts plus render parity. For a dispatch change, also run `CALIBRAW_GPU_CHUNK_MS=0.01 cargo test --locked -p calibraw-gpu --test render_parity` against the existing goldens. Verify a device crash fix with the triggering RAW, sidecar and backend through preview and full export as applicable. Record the adapter, driver, build, and whether the exported image was published and opens at the expected dimensions. Keep hardware verification pending when the affected device is unavailable.

### Adding an effect

An effect is one row in the `mask_effects!` table
(`calibraw-core/src/pipeline/masks/effects/mod.rs`), its place in `MaskEffect::ALL`,
and a settings module beside it that implements `EffectSettings`: its starting point,
when it is active, its controls (specs in `effects/params.rs`), its lanes
(`effect_lanes!`) and how it packs them. The row says where it runs (`EffectPass`), how
far around a pixel it reads (`EffectReach`, the export-tile halo), what it reads of
the scene bake (`scene: [...]`, `SceneNeed`) and its `family` (`EffectFamily`): effects
of one kind share a picker tile and switch between each other with their card's Style
control, which keeps the values whose fields they share. An effect without kin names a
family of its own; a new one is added to `EffectFamily`. Sidecar validation, scene depth generation,
the GPU's passes and maps, the shader constants and the card follow from the row and the
settings.

Its shader is one WGSL file in `shaders/mask_effects/`, added to `CREATIVE_EFFECTS`. A
per-pixel effect runs in `EffectPass::Creative` and defines `apply_<name>(pos, rgb,
params)`, which the creative pass calls; `<name>` is its settings field, and it reads
its controls as `<NAME>_<LANE>_LANE`, generated from its lanes (`effect_wgsl.rs`). It
reads the photo and the scene through `effect_api.wgsl` and `medium.wgsl`. What an
effect needs already exists in the scene (`scene_*.wgsl`), so do not sample or upsample
it again: when the API lacks it, add a function to `effect_api.wgsl` that reads it. An
effect that shades the scene's surfaces or needs its camera, as Relight does, reads the scene bake through `scene/geometry.wgsl` (`scene_pixel`,
`scene_split`, `scene_blend`) and `scene_lights.wgsl` directly. An effect that lights the
scene from an area of the image (particles, glowing props) writes into the scene
emission grid instead: it gives its radiance at a full-image point from full-image
inputs only, adds its case to `scene_emission_slot_at` and `scene_emission_present`
(`scene_emission.wgsl`) and to `GpuParams::needs_scene_emission`, and keeps its mask in
the full-image atlas (`MaskEffect::reads_full_image_mask`); Fog, Smoke and the
surfaces then receive its light. Effects with passes of their
own (the blurs, Surface, Glow, the legacy Light Rays, the light bake) also need
those passes and their `GpuParams::needs_*` checks, and read their slots by lane name
too (`mask_effect_params`).

An effect that places several of the same thing in one card (Relight's lights, Light
Rays' sources) keeps them in an `EffectInstances` list beside the values they share and
reports its length as `EffectSettings::instance_count`; `pack` fills the slot of
`PackContext::instance` (`effects/instances.rs`). The GPU packs one slot per instance, so
loops over slots, scene lights and shadow-map channels see each one; a shader that must
combine them works in the slot of the first (`mask_effect_instance` in
`effect_api.wgsl`). Each instance after the first takes one of the list's
`MAX_EFFECT_COMPONENTS` places. The card shows them with the shared instance row
(`sidebar/mask_effects/instances.rs`) and the canvas draws a handle for each.

Its card is drawn from its controls. A place in the photo (a light, source or center) is
set only with its handle on the canvas, never with a control in the card. An effect with
instances, a range track or a control that shows only sometimes draws its own card in
`calibraw-ui/src/ui/sidebar/mask_effects/`, chosen in `show_effect_component_settings`;
in a family with several styles it passes on the card's `StyleChoice`. Its icon goes in
the picker's `effect_icon` (a family's tile shows its first effect's), and its label,
description, control labels and details title in the locale catalogs.

#### Legacy effects

An effect that a rebuilt effect replaces becomes legacy (`MaskEffect::is_legacy`): its
settings move to `effects/legacy/` in calibraw-core and its shader to
`shaders/mask_effects/legacy/` in calibraw-gpu, each file marked `legacy: remove in
vX.Y.Z` with the version the migration rule in AGENTS.md gives user files; `cargo xtask
migrations` requires the marker in those folders and reports it when due. Old edits
render exactly as before, so their parity cases pass without blessing. A legacy effect
is never offered (pickers and Style controls ask `MaskEffect::is_offered`, and
quick-add lists leave it out); a photo that holds one shows a card with its name, its
switch, Remove and Replace with new, which switches it to the style
`MaskEffect::replacement` names, keeping the values they share. When a legacy look was
one setting of an effect that stays (the highlight Glow was a Glow with
Self-illuminating off), a migration turns it into the legacy effect on decode, so the
current effect keeps no field for it (`migrations/highlight_glow.rs`).

### Render parity and format fixtures

Both run with the workspace tests, and `CALIBRAW_PARITY_BLESS=1` rewrites
their expected output. Bless only an intended change, and review the changed
images and JSON like code.

`crates/calibraw-gpu/tests/render_parity.rs` exports every case in
`data/render-parity/<input>/` and compares it with the PNG beside it. A case
is a sidecar that lists only the fields it changes (omitted fields of the
document, each mask in `edits.masks.masks`, and each component in
`components` take their defaults); `<input>` is one of the
synthetic photos `scene`, `linear` (the scene as a clipped LinearRaw DNG
holds it), `bayer`, `xtrans` and `mono` (the scene's luminance on a sensor
without colour filters); a mosaic with `-hot`
(`bayer-hot`, `xtrans-hot`, `mono-hot`), seeded with hot photosites; and a mosaic or
`linear` with `-binned` (`bayer-binned`, `xtrans-binned`, `mono-binned`, `bayer-hot-binned`,
`linear-binned`), reduced to half size as a preview proxy reduces it, after
the source corrections; a mosaic
with `-profile-tone` (`bayer-profile-tone`), whose camera profile has a tone
curve; and any of these with a colour space suffix (`scene-display-p3`, named by
`OutputColorSpace::id`), exported in that space instead of sRGB.
For cases that exercise decoding, `<format>-<stem>` loads
`data/formats/image/<stem>.<format>` through the editor's loader and
exports in sRGB. Supported formats are `png`, `jpg`, `tif` and `dng`. Append
`-binned` to the input name to exercise preview reduction to a 144-pixel
long edge. A `thumbnail-<format>-<stem>/default.json` case uses an empty
object and compares the library loader's 144-pixel sRGB thumbnail
directly, before JPEG caching. A `merge-<merge>` case develops the master the
Library's merge makes of a short photo sequence in `data/formats/merge/`
(`merged_input` describes each). A `masks-<input>` case exports the masks of
its edit as the mask export writes them, one 16-bit greyscale golden per mask
(`<name>-mask-<NN>.png`). Export cases render on the
machine's GPU, or wgpu's software adapter without one (lavapipe in CI). GPUs
round differently, so the mean colour of every 8×8 square must stay within
two 8-bit levels of the golden; single-pixel rounding averages out, a changed
tone or colour does not. A new effect or adjustment gets a case here: add the
JSON and bless.

`crates/calibraw-core/tests/formats.rs` reads every sidecar, preset,
Lightroom XMP preset, XMP rating, flag and color label (`data/formats/review/`:
sidecars of other apps and images with an embedded packet) and edit file (`data/formats/edit/`:
`.calibraw-edit` packages, a bare `.calibraw` sidecar and that of a virtual
copy) in `data/formats/` the way the app does, writes it again and compares the
result with `<name>.expected.json`. The photos in `data/formats/focus/`, one per
way a make records its focus point and one per reason to refuse it, are read only. Sidecar and preset JSON inputs may carry
`"$base": "<stem>"` to patch a permanent sibling fixture (`"$delete"` drops a
key from the base object); fixtures loaded directly by other tests (such as
`ui_review_tests.rs`) stay standalone. Canonical default layouts are pinned
verbatim in `data/formats/_defaults.expected.json`, and each sidecar, preset,
XMP and edit `.expected.json` stores the lossless diff against those defaults
(`"$absent"` marks an omitted default key), verified by round-tripping on every
run. A layout change or new import mapping gets a fixture here: an old-layout
or real-world file.

```sh
cargo test --locked -p calibraw-gpu --test render_parity
cargo test --locked -p calibraw-core --test formats
```

For Linux sandbox development and packaging, see the [Flatpak workflow](FLATPAK.md),
including local snapshots, debug builds, validation, and unpublished release staging.
`build-linux-appimage.yml` also packages its binary as a `.deb` with
`scripts/package_linux_deb.sh` and checks that it installs on Debian 13 and Ubuntu
24.04 and 26.04. The package depends only on what both distributions ship, so add
any library the binary opens at run time to `RUNTIME_LIBS` there.

The CPU brush-raster baseline is a harness-free benchmark (kept independent
of the test suite): `cargo bench -p calibraw-core --bench mask_rasterization`.
It reports throughput for positive and erase dabs on a fixed 512x512 raster;
the benchmark does not alter production rasterization or numerical behavior.

## Design library setup

[Moduwu Design](https://github.com/Duecki1/Moduwu) is an independent Rust
library. CalibRaw imports it from GitHub through the root `Cargo.toml`, pinned
to a full commit hash. Cargo fetches it automatically for local builds and CI;
no sibling folder or separate clone is required. `Cargo.lock` records the same
Git source. `deny.toml` permits this repository while rejecting unknown Git
sources.

To update the library, set `rev` to a published commit in `Cargo.toml`, run
`cargo check -p calibraw-ui`, and commit both `Cargo.toml` and `Cargo.lock`.

For library development and its independent checks, optionally clone it:

```sh
git clone https://github.com/Duecki1/Moduwu.git ../moduwu-design
cd ../moduwu-design
cargo fmt --all -- --check
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
```

This optional checkout is not used by CalibRaw's normal builds. Test changes
in the library, publish the commit, and update CalibRaw's pinned dependency.

To develop both together, add a temporary override at the end of the root
`Cargo.toml`:

```toml
[patch."https://github.com/Duecki1/Moduwu"]
moduwu-design = { path = "../moduwu-design" }
```

and run `cargo update -p moduwu-design`. CI has no sibling checkout, so before
merging publish the Moduwu commit, set `rev` (and `version` if it changed),
remove the override, and run `cargo update -p moduwu-design` again so
`Cargo.lock` records the Git source.

`cargo run --example gallery` in the Moduwu checkout shows every shared control
in each theme, with desktop or Android metrics selectable at runtime, plus
disabled and keyboard-focus states; its test renders every combination.

## UI conventions

`moduwu-design` owns reusable UI styling: the six built-in presets,
palette-driven egui themes, control/layout metrics, cards, toolbar rows, form
controls, `NumberField`, `Slider`, buttons, menus, dialogs and responsive
helpers. Import them from `moduwu_design` directly; CalibRaw does not re-export
them (`ui-lint` enforces this). `crates/calibraw-ui/src/ui/theme.rs` holds theme
installation and photo/editor-specific colours, and `appearance.rs` the
persisted `UiDesign`, `UiScale` (Interface size) and `PreviewBackdrop`
settings. Interface size is egui's zoom factor: layout code that picks a
device class (phone or tablet) reads the unscaled size
(`DevelopArrangement::of`, `Shell::of`), and code that sizes renders or
decodes reads physical pixels, never points. Keep specialized image
canvases, mask cards, and colour controls in their existing components.

- Tablets get the desktop shell (`ui::layout::Shell`): the same top bar,
  Folders column, Settings categories, Presets list and inset surfaces as a
  desktop, with touch metrics (`Metrics::tablet`). Branch on
  `CalibRawApp::shell()` for what is laid out differently on a phone, on
  `Metrics::touch_layout` only for finger sizes (hit targets and control
  heights), long presses, menus as sheets and the missing hover, on
  `Metrics::phone_layout` for a phone's text sizes, spacing and one-line
  sliders, which a tablet takes from its density like a desktop, and on
  `PlatformCaps` for what the platform offers.

- Use secondary/primary action buttons for forms, settings and dialog footers.
  A row of buttons has one height: icon buttons beside labelled ones take
  `labelled_icon_button_height`. A primary button fills with the palette's
  `primary` role, which the neutral themes keep apart from their grey accent.
- A group that folds inside a section, dialog or settings page is a
  `moduwu_design::disclosure`; a section folds with `section_header_row` and
  the section chevron. A header ends with its switch, so reset (shown only
  with edits) and the menu sit left of it; a folded section without edits
  shows no switch.
- A reset beside what it resets (section header or control row) is
  `moduwu_design::reset_button` (`section_reset_button` in headers), never a
  labelled button or an icon of another size, and its icon means nothing else.
  A whole-panel reset is a ⋯ menu item; a reset of a settings page or dialog
  is a secondary text button.
- Show every 0–1 amount (opacity, feather, flow) in whole percent with
  `fraction_percent_slider`, and put units after values (`suffix`: " %",
  "°", " K"), never in the label.
- Every instruction over the photo is the preview's status chip
  (`PreviewLayout::paint_status_chip`; a panel control asks for one with
  `preview::request_status_chip`), centred at the top of the visible photo.
- A drag that starts on the photo (a mask shape, a crop or effect handle, a
  guide, the area picker, the carousel stencil) follows the pointer until
  release, over the panels, the sheet and the controls on the photo too.
  egui keeps a drag with the widget that took the press, so a preview tool
  tests bounds and photo controls only where the press lands, never while it
  drags. Brush strokes pause off the visible photo and resume on return.
- Crop turns the photo as Lightroom does: a drag outside the crop turns it with
  the pointer around its centre, under a turn cursor, and the angle wheel at the
  canvas's lower edge (`ui/preview/tools/crop_wheel.rs`), beside Compare in the
  overlay layouts, turns it like the rim of a wheel. Both set the Angle slider's
  value in its steps (`turn_photo_to`), go finer with Shift, and show the square
  grid in place of the chosen overlay while they turn. A double tap on the wheel
  resets the angle.
- A canvas gesture clears the screen (`app/canvas_gesture.rs`): once a press
  that a tool paints or drags with has moved 12 pt (brush, refinement, object
  and Retouch strokes, mask shapes, colour sampling, effect handles; not
  Crop), whatever floats over the photo fades until it ends: in the overlay
  layout the top bar, sheet, bottom bars, Compare, brush rail, histogram, AI
  update button and status chip, and in every layout the mask list or side
  strip. Docked panels stay. Only opacity changes, so the photo cannot move
  under the finger, and a stroke goes on where a surface was. A new surface
  over the photo calls `canvas_gesture::fade_surface`, and a new tool claims
  its press with `claim_photo`. While a mask adjustment is dragged, other
  than Feather and Grow, the shape guides hide; while a brush's Size,
  Feather, Opacity or Flow is dragged, the brush ring shows at the photo's
  centre.
- The floating mask list and side strip of the docked arrangement sit in the
  canvas corner the user moves them to (drag the handle at their top and
  release towards a quadrant, or pick a corner from the handle's menu),
  below the histogram overlay and above the filmstrip toggle. Kind pickers
  open left of a right-hand list or strip and below or above a left-hand
  one. A new control that owns a corner of the docked canvas joins the
  list's reserved rects in `Sidebar::mask_list_on_canvas`.
- Brush settings change from the keyboard and pointer too
  (`app/brush_adjust.rs`). While a brush is in use, `[` `]` step its size and
  Shift+`[` `]` its feather; they match by key position, so they work on
  layouts without bracket keys, where the settings name them by the layout's
  keys (Ü and + on a German one). The digits set opacity or flow (1 is 10 %,
  two quick digits an exact value). These keys replace the rating keys
  while the brush is in use. Holding the right button and dragging, or
  Ctrl+Alt+drag, sets the size sideways and the feather up or down; a
  right-click still opens the photo menu or sets the retouch source. A run of
  keys or one drag is a single
  undo step. Every brush ring is painted by `paint_brush_ring`
  (`ui/preview/tools/brush.rs`). While a setting changes, the ring is filled
  as strongly as the brush applies and labelled with the value. A new brush
  tool adds a case to `ActiveBrush` and paints its ring with that function.
- Open menus with `moduwu_design::context_menu` or `dropdown_menu`:
  popups on desktop, bottom sheets on touch layouts, where a
  context menu opens on a long press. Pickers (`moduwu_design::Picker::show_menu`)
  and the `combo_box` dropdowns open the same way, so nothing opens as a popup
  on Android. Add actions as `MenuItem`s with the icon the
  sheet shows, `MenuItem::destructive` for actions such as Delete,
  `menu_checkbox_item` for on/off options and `submenu` for nested menus,
  which become pages in the sheet. Name a sheet with `menu_title` (or
  `menu_title_with_close` where no option closes the menu): it shows in a fixed
  header with a close button while the rows scroll, and a popup leaves it out.
  A menu opened on something the finger covers, such as a photo, needs one. A
  setting with several values is a `submenu` row showing its
  `MenuItem::value`, listing the values as `MenuItem::selected` rows. A row
  that acts calls `ui.close()`, which closes a sheet as it does a popup. The
  grid, the filmstrip and the selection bar share one photo menu,
  `photo_actions_menu`.
- Use Phosphor icons. Moduwu's `Icon` maps common roles to Phosphor Bold.
  Icon controls, `MenuItem::icon`, rail items, tiles and dashed add rows
  accept those roles and Phosphor glyphs through `moduwu_design::Glyph`.
  Labelled buttons with an icon, such as Crop's Auto and Draw line, use
  `labelled_icon_button` (`ButtonKind::Selected` while a toggle is on); never
  put the glyph into the label's text.
- A bar of actions at the bottom of a screen or panel (the Library's bottom
  and selection bars, the phone Export footer) uses the field-high buttons:
  `large_labelled_icon_button`, and `large_icon_button` where there is only
  room for icons. So do the actions of an empty state.
- Icon actions in toolbars, panel and card headers and tool rows use
  `ghost_icon_button` and `ghost_icon_toggle_button`, which show a fill only on
  hover, focus or selection; wrap them in `add_enabled_ui` to disable them.
  `icons` holds the folder tree row (`moduwu_design::TreeRow` with folder
  glyphs) and the panel and filmstrip toggles' icons.
- The Develop panel, sheet and mask list lay out with no vertical item
  spacing, like the mock: headings (`section_heading`), slider rows and
  section headers have their mock heights, and each group leaves its own
  space (half the panel padding after sliders, the full padding after a row
  of buttons) before its divider.
- A list whose items can be selected together keeps them in
  `app::ListSelection` and reads clicks with `SelectGesture`: a click selects
  one item, Ctrl (Command) adds or removes one, Shift selects a run and the
  Select all shortcut every item; on touch layouts a tap adds or removes. A
  click on the photo uses `SelectGesture::of_canvas_click`, where Shift adds
  as Ctrl does. The Retouch stroke history is the reference.
- Use the shared form rows, text edits, `NumberField` and combo builders.
  `moduwu_design::Slider` owns value editing, reset, focus, keyboard and
  accessibility actions, and pointer/scroll handling on desktop and touch
  layouts; `AdjustmentSlider` adapts it to `FloatParamSpec` and adds the
  photographic track gradients. Scroll areas that contain sliders consult
  `moduwu_design::slider_scroll_locked`.
- Pick the control from what the value means: `moduwu_design::toggle` or
  `toggle_with_help` (a switch) for on/off options, `segmented_control` for one
  choice among a few, `chip` rows for filters and quick choices (one or
  several), `toggle_button` only for tool modes that stay active while used,
  a slider in degrees (`float_param_angle`) for directions, the shared
  feathered range (`components::feathered_range`) for ranges with soft edges
  such as depth, luminance and Point Color, and `pattern_seed` (Shuffle) for
  random pattern seeds.
- The Reduce animation setting sets the style's `animation_time` to 0
  (`ui::theme::apply_motion`), as the UI review does. An animation with a length
  of its own passes it through `ui::guide::motion::seconds`, and one that
  repaints by itself asks `motion::enabled`. Spinners and progress stay.
  Beside running work use `components::spinner`, not egui's `ui.spinner()`,
  which repaints the window at the display's full rate.
- Between the Library, Develop and Settings, what the last tab showed fades out
  over the new one (`ui::tab_transition`), which draws at rest and takes input
  from the first frame. It compares the tab each frame is laid out for, so a
  new way to change tabs needs nothing of its own. The fading picture is the
  shapes of the last frame: paint callbacks do not fade, so a view that adds one
  has to be left out of it.
- A photo opened from the Library flies from its tile to its place in Develop
  (`ui::photo_flight`), and its thumbnail stays there until the render has faded
  in. The Library launches the flight with the tile; the canvas passes the
  photo's place every frame, so the photo lands where it stays. Develop's
  surfaces come in with `photo_flight::entrance`: Portrait's sheet and bars
  slide, the others take `photo_flight::fade_in`. The load starts with the tap
  and never waits for the flight. On Android Develop shows from the tap on,
  while the platform still hands the file over
  (`CalibRawApp::photo_is_opening`). A photo Develop switches to (filmstrip,
  previous and next photo keys, a swipe) fades in at its place from
  the backdrop instead (`photo_flight::switch`), and its render fades in under
  its thumbnail the same way.
- While a photo opens, also in place of another, Develop's panels and
  Portrait's sheet have nothing of it, or defaults in place of its edit
  (`ui::photo_contents`). What only an open photo has takes
  `photo_contents::fade_in`, controls that show its edit `dim_controls`, and
  rows whose height depends on the photo go through `sidebar::photo_rows`, which
  keeps their place. Reduce animation shows contents at once.
- Every dialog is a modal `moduwu_design::Dialog`: actions go in the footer of
  `show_with_footer` (primary action first), and it becomes a bottom sheet on
  narrow and touch portrait screens. Use `dialog_confirmation_actions` for
  confirm/cancel footers and `dialog_keyboard_action` for Escape and Enter.
  Keep initial focus requests one-time, and run keyboard fallback after
  controls process input. Backdrop clicks dismiss nothing unless a dialog opts
  in.
- Every control works from the keyboard (`ui::keyboard_focus`), which moves
  the focus as Android does: a focused control takes a key first, and a Tab
  or arrow it leaves unconsumed moves the focus. The arrows go to the nearest
  control that way anywhere on the screen. Tab and Shift+Tab (or F6) go to
  the next group in reading order: a view that fills a part of the screen
  registers it as a `FocusRegion`, whose controls are one group. In a dialog
  or menu Tab walks each control. Content that takes keys as a whole (the
  library grid, the filmstrip, the photo) is one `keyboard_focus::surface`,
  standing in for the focus while nothing has it; it consumes only the
  arrows it uses, so one past its edge moves the focus out. While another
  control has the focus, the shortcuts on keys it uses (arrows, Enter, Space,
  Delete) wait (`KeyFocus::Control`) and the others still work. A focused
  slider takes ← and →, Page Up and Down, Home, End and Delete, and ↑ and ↓
  move on, unless the pointer set it: then they step it too until it loses
  the focus. Enter types its value. Moduwu's menus focus their first item when
  the keyboard opens them, Shift+F10 opens a focused control's context menu,
  and a row's Delete matches its menu's. A custom-painted control takes the
  focus once, consumes the arrows it uses and paints a ring while focused; a
  faded scroll area brings the control the keyboard moves to into view. A
  list that previews what the pointer rests on previews the focused row too.
  Game controllers press these keys (`app::gamepad`), following the
  fallbacks Android gives controller buttons: A is Enter, B Escape, X
  Backspace, Y Space, and Start and Select open the focused control's menu.
- Android's on-screen keyboard follows the focus (`ui::soft_keyboard`) and
  opens for any editable egui text field. Add a `NumberField` with
  `add_number_field`, which opens the number layout. A view with a text field
  ends above the keyboard (`above_keyboard`; docked panels and dialogs already
  do) and keeps its widget ids when that changes its height: a field whose id
  changes loses the focus, which closes the keyboard. Leave no widget or panel
  out for want of room before a field that egui numbers; give it no height.
- Work that may run while the app stays usable (exports, Edit Replays and the
  Library's merges) reports through the toolbar task indicator
  (`ui/background_tasks.rs`), not a dialog. Work that edits the open document,
  such as AI masks and denoise, keeps its blocking progress dialog.
  Where long tasks run in a service (Android), exports and merges show that
  dialog too, and the notification mirrors it: title, share, Cancel and the
  time left, or the phase until that is known, so word them to be read outside
  the app. `ProgressDialog::done` says what it announces at the end: name the
  result, not that something finished. Every blocking progress dialog is a
  `ui::progress_dialog::ProgressDialog`, and progress in panels and
  dropdowns uses its `progress_rows` (phase, percent and
  `moduwu_design::progress_bar`). An export of tiles also shows the photo
  filling in above them (`ui/tile_map.rs`): the Library's thumbnail, lit from
  the layout the export sends once (`ExportEvent::TileLayout`) and the tile
  counts it reports anyway. It must stay free for the export: no readback, no
  message per tile and no repaints of its own. The dialogs and the task
  indicator's dropdown end with a tip (`ui/progress_tips.rs`, taking turns
  every few seconds, `app/progress_tips.rs`); panels show none. A
  tip states something
  true on every device it shows on, giving a wording per device where taps,
  clicks or the place of a control differ. It names a feature by its label
  in the app and adds its translations in the same change.
- A merge is a `MergeKind` (`ui/library/merge.rs`): its name, icon, help, file
  suffix, error title and which options its dialog offers. The dialog keeps the
  choices of each kind apart, so an option one kind does not offer cannot be left
  on by another.
- Every local-AI model run passes the one AI consent dialog
  (`app/ai/consent.rs`), which asks before a model or the ONNX Runtime is
  downloaded. Work outside the editor, such as a Library merge's AI denoise,
  adds an `AiConsentRequester`, calls `CalibRawApp::request_ai_consent` when
  it is confirmed and `take_ai_consent_answer` until answered, and downloads
  only when the answer allows it; it adds no consent dialog of its own.
  Nothing downloads without that dialog: every AI job takes an
  `AiDownloads` (its models, the automatic ONNX Runtime), which only an
  accepted dialog fills with what it showed. Work that runs without asking,
  such as an export's AI denoise, passes `AiDownloads::NONE`, and whatever is
  missing fails the job. Where a model was updated and its previous file is
  still on disk, the dialog also offers "Use old model for now"; that
  feature's jobs then use the previous file (`ModelFiles::Previous`) without
  asking until the app closes.
- Report every failure the user should know about with
  `CalibRawApp::report_error(ErrorKind, message)` (`app/error_dialogs.rs`). It
  queues the shared error dialog, keeps the message in the status line and logs
  it, so no failure is visible only in the logs. Add an `ErrorKind` when no
  existing title fits. Only errors that offer recovery actions, such as the
  sidecar save failure, keep their own dialog.
- Tell what an action did where nothing else shows it, such as an export, and
  why it did nothing, such as "Open a photo first", with
  `CalibRawApp::announce`, or `LibraryState::report` in the Library. Both show
  the message over every tab for a few seconds (`ui/announcements.rs`).
  `ui.notice` and `library.status` alone reach only an Android task's
  notification: they are for progress, cancellations and results in plain
  view.
- Route user tab navigation through `activate_tab`, and sidebar/tool changes
  through `AppAction`. Background document loading and batch operations contain
  documented exceptions: interactive tab activation can cancel their AI work.
- In Portrait Develop, keep Edit and Masks context tabs directly above the tool
  navigation as sideways chips (`moduwu_design::rail_chip`), with Add pinned
  beside the scrolling tabs. Each tab, an added effect's included, keeps its
  own scroll position, as each tool does in every layout
  (`Sidebar::content_scroll_id`, `sidebar/tab_scroll.rs`). Only Compare,
  the AI update button and the drawing-tool rail float over the photo in Masks. The rail
  (`sidebar/masks/quick_controls.rs`) is one
  unlabelled 48 pt column at the photo's lower left, as in Lightroom and
  Procreate Pocket: one toggle for Brush/Eraser (or the refinement brush's
  Add/Subtract) that shows the current mode, and value buttons that change
  Size, Feather or Tolerance when dragged up or down and open a vertical
  slider to the right when tapped; a double tap resets. While it shows, the
  sheet leaves its controls out. The mask selector (New, the masks, the open
  mask's components) is the
  sheet's context bar (`ContextBar::MaskSelector`), which stays when the sheet
  folds. It adds its height, lower for wide photos than for vertical ones, to
  Edit's automatic height. A full-height Add button,
  with Subtract over Intersect at its right, follows the open mask's components and
  scrolls with them; nothing is pinned. The sheet has
  no fixed stops: a drag
  leaves it at any height, kept for every tool (`SheetSize::Custom`; phones
  and tablets forget it when the app ends), and a
  release near the tab's automatic height, where the handle brightens, or a
  long press on the handle returns it to sizing itself (`SheetSize::Auto`,
  the default). Each tab and
  section has its own automatic height: at least Edit's (the section header
  and three slider rows, which every tool reaches, adding the height of the
  context tabs it lacks), and higher
  where more should show, which the section marks with
  `sheet_reveal::reveal_to` (Color's white balance, the mixer, the Retouch
  brush). An added effect's or a mask component's card shows its first three
  sliders and the other controls above them (`sheet_reveal::count_sliders`;
  the slider widgets report themselves). Both stop at 38 % of the screen
  (`REVEAL_MAX_SHARE`), which leaves a landscape photo clear, and the rest
  scrolls. Only what is no use in part rises further, marked with
  `sheet_reveal::reveal_whole`: Grading's wheel, a curve in the panel, Crop's
  Straighten and Export's file. The sheet springs between them,
  measured from the bottom of the screen, as the bars below it change height
  with the tool (`SheetMotion`). The photo never moves with the tool: it stays
  placed above the sheet Edit has at that size, and a taller sheet covers its
  lower edge. Only Crop and Export fit the whole photo, clear of the edges by
  half a crop handle, above their sheet and Compare
  (`SidebarTab::fits_whole_photo`), and the photo glides in and out of that
  view. Sideways phones fit it the same way beside their side sheet: between
  the top bar and Compare, and so clear of the angle wheel too, while their
  other tools fit the photo to the whole screen, under the sheet. Docked
  layouts keep the same clearance from the canvas's edges in both, and Crop
  keeps more above and below the photo, for the angle wheel. The top bar is a shade over the photo, which is placed under it too,
  and under the sheet's top half, which fades from 75 % to full opacity, and
  sooner where the photo under it ends. The sheet's controls are cut off at
  its top instead of fading there. A photo taller than its room keeps its top
  edge and reaches under that half. The photo goes under the bar and the sheet
  in every tool but Crop; a tool that works on the photo can pan its ends clear
  of them (`PhotoArea::reach`), and it stays there when the tool changes.
  Labels, the histogram and controls stay below the bar. The
  Transparency setting (phones and tablets) turns all of this off: solid bars,
  the photo clear of them, and the controls fading at both ends. A
  section's header (title, reset, switch) scrolls with its controls below the
  handle. Retouch keeps its tools at the top of
  the sheet. Sideways phones keep context choices, the mask selector included,
  at the top of the side sheet. Keep drawing controls inside `Sidebar::photo_overlay_region`,
  which leaves out the floating histogram and Compare. The top bar holds Back,
  Undo, Redo, the format of a JPEG or PNG, Export and ⋯; actions without a
  place of their own (Info, rating, zoom, the tool's resets, save status,
  Settings) go in the ⋯ menu, not in
  the sheet or a bar. A one-finger swipe across the photo at fit, also with the
  tools beside it on a touch screen, or across
  the tool bar, opens the previous or next photo in the library's order, as
  ← and → do (`ui/swipe.rs`, `SwipeRule::Pager`); also while a photo opens, so photos can
  be swiped through quickly. On the photo it counts only where the drag would
  pan it, so no tool's drag and no pinch becomes one; the context tabs scroll
  instead. As with the tutorial's pages, the photo turns as the finger lifts,
  and nothing follows the finger or bounces at either end (US 7,469,381).
- Keep serialized preference names stable when changing UI labels or helpers.
  Use the same tool name in the rail, panel title, menus, tips, tutorials and
  popups. Apply the names in section 8 of the UI rework plan as they are
  approved.
- Give Modern and Portrait icon tools one- or two-word labels. The drawing-tool
  rail on the photo is the exception: like the phone editors it follows, it
  stays one slim column and names its buttons in tooltips and accessibility
  labels. Portrait navigation honors `show_develop_navigation_labels`. Tooltips may add
  detail or shortcuts. Put help for dragged controls on a static label or
  heading so the tooltip cannot cover a slider, dial or handle during use.
  Keep explanatory paragraphs and hint lines out of panels and tool rows.
  Settings and first-run setup may keep descriptions. Keep progress, empty
  states and dialog text that explains a choice.
- First-run setup (`app/setup.rs`, `ui/onboarding.rs`) has four steps:
  Welcome, Preview & performance, Editing and Privacy. A new question
  becomes a `SetupSection` in one of them and adds neither a step nor a
  dialog at start-up. A step with nothing to ask on a platform is left out.
  Where Privacy asks about GitHub update checks, its footer answers that
  question instead of showing Next: Allow automatic checks, Not now or Back.
  Any other question on the page, such as Discord, keeps its own switch above.
  Android 13 and later has a fifth, Notifications: it names the tasks that
  notify, and Android's permission prompt follows it as setup closes. Someone
  who finished setup before sees it once by itself. Update its list when
  another kind of long task gets a progress dialog.
  On both pages the accepting button takes Next's place in the footer,
  rightmost in a centred dialog and right above Back on a bottom sheet, so that
  tapping on through setup never declines; "Not now" sits beside or above it.
- Reserve the accent for selection, the primary action and slider fill. Each
  screen has at most one primary button. Use flat sections in panels and
  reserve cards for selectable items and dialogs.
- Review each view in Modern, Compact and Portrait phone captures.
- Pass text the user reads through `i18n::tr("English text")`, or
  `i18n::tr_fmt("{count} photos", &[("count", &n)])` when it embeds values.
  The English text is the key: each other language maps it to a translation in
  `crates/calibraw-ui/locales/<code>.json`, and a missing entry shows in
  English. Keep a sentence in one key with named placeholders, and add its
  translations in the same change; `cargo xtask translations` fails without
  them. Ids, serialized names, log messages and
  text from Moduwu or other crates are not translated.
- Names saved with an edit are chosen once, when the thing is made: new masks,
  components and copies are named in the interface's language (`mask_names`)
  and keep that name when the language changes. Translate `MaskKind::label` as
  a name, not as a command, with the distinguishing word first or alone, since
  the mask list shortens it.

Run the independent library checks above for reusable design-system regressions
and the screenshot baselines (`cargo xtask baseline-run` and `baseline-compare`)
for rendered UI regressions. Review desktop and Android layouts in all six
themes when a change affects appearance.

### Tutorials and feature popups

A tutorial belongs to a screen (`ui/guide/tour.rs`): the first time the screen
opens, it dims the app and brightens the few things the screen is about, each
with a title and a sentence or two on a small card, a few to a page and one
to a page on phones and narrow windows. A feature popup
(`ui/guide/popup.rs`) explains one control in a card beside its panel while
the pointer rests on it; touch layouts and users who turned popups off get
its text as the control's tooltip. `app/guide.rs` decides when either shows
and keeps the user's answers. The tutorial overlay is the one exception to
"every dialog is a `moduwu_design::Dialog`": it is an egui `Modal` of its own
(`ui/guide/overlay.rs`, with its scrim, cards and bar in `ui/guide/overlay/`)
because it must leave holes in its scrim. A dialog that opens over it stacks
above it, and the tutorial waits underneath. Its buttons, the arrow keys and
a swipe across the screen turn the page (`ui/guide/paging.rs`), and on a
desktop a click anywhere goes to the next one, or closes the last; the
swipe (`ui/swipe.rs`, `SwipeRule::Distance`, which Develop's photo swipe
shares) turns it as the finger lifts, and for patent reasons given there its
cards neither follow the finger nor bounce at the ends. On narrow windows the
buttons sit in a card under the page dots, with a Swipe hint on touch. The bar
takes its place together with the text cards (`callout::Page`), so neither
covers the other at any window shape with room for both. Its springs
(`ui/guide/motion.rs`) and its bar are presentation that would belong in
Moduwu and move there once Moduwu takes them.

The effect picker has slides (`ui/guide/slides.rs`), one for each tile: a photo
with the effect, if it has one, over its name and description, with the
tutorials' dots, buttons and swipe. They open over the picker the first time
Add effect is pressed, and again from the info button at its top right. They fill a phone's screen, put the photo beside
the text on a sideways one and take a card on a tablet. Only platforms with
`PlatformCaps::picker_slides` have them, for now Android; on a desktop the
feature popups explain the same tiles. Both show the effect's photo from
`effect_image`, and an effect without one shows its text alone, never a
placeholder. A photo is a still WebP, 960x640, without metadata, in
`crates/calibraw-ui/assets/guide/<effect>.webp`.

Every gesture or behaviour the copy names must be the one the view it points
at handles, on every layout it shows on: give a wording per layout through
`Device` (touch, overlay, sheet, narrow) where taps, clicks or the place of a
control differ, and add the translations in the same change.

- Anchor: add an `Anchor` variant named for what it is, not where a layout
  puts it, and mark it where the view draws it with one line:
  `guide::anchors::mark(ui, Anchor::…, rect)` (clipped to `ui.clip_rect()`;
  it scrolls the panel when a page wants it), `mark_block` for a block whose
  top you know, or `mark_rect` for a rect the caller already clipped. Marking
  costs nothing while no tutorial runs.
- Page or tour: pages are lists of `Spot`s in `Tour::full_pages`, at most
  `MAX_SPOTS` each. A spot whose anchor a layout does not draw is left out,
  and a page with none is skipped. A new tour adds a `Tour` variant, a key
  (saved in settings; never change one), an arm in `screen_tour`, and, if
  it must not start before a part shows, an arm in `Tour::needs`.
- Popup: hand the control's response to `guide::explain(ui, response, ||
  Explainer::new(title, glyph).body(…))` after its own tooltip. `note` adds a
  weak word beside the title (Experimental), `detail` a second paragraph, and
  `clip` its clip, and `image` a still or, given none, the text alone. A popup
  with neither call shows a placeholder with the control's glyph; one with
  neither a body nor a clip is not shown, and the control gets the note, if
  any, as its tooltip.
- Clip: an animated WebP of the real app, at most 640 px wide, 1 MB and 12 s,
  in `crates/calibraw-ui/assets/guide/<name>.webp`, included with
  `include_bytes!` by the popup that shows it. Record it with `demorec`, the
  demo recorder (a separate repository; the maintainer's checkout is
  `/data/Documents/GitProjects/demo-recorder`), following the "CalibRaw tip
  clips" section of its `AGENTS.md`, on a staged copy of an approved Demo
  photo, cropped to where the control is used and trimmed to that use. A
  recording takes over the mouse and screen for about a minute: say so before
  each launch. A real clip replaces a placeholder the same way. Nothing checks
  the limits: check the encoded clip's size and length, and look at it frame by
  frame.

The `tour-`, `popup-` and `effect-` review cases capture a tutorial page, a
popup and the effect picker with its slides; run them (`cargo xtask
baseline-run <label> --filter tour-,popup-,effect-`) after changing a tutorial,
an anchor, a popup or the slides.

## Diagnostics and release helpers

`scripts/generate_licenses.sh` is the canonical reproducible wrapper around
cargo-about. It normalizes generated line endings and writes the ignored
`THIRD_PARTY_LICENSES.md` bundle used by release packaging. The script pins
cargo-about to 0.9.2; run `bash scripts/generate_licenses.sh` to generate the
bundle locally.

`cargo xtask colorchecker-wb-validate patches.csv` compares rendered and reference
D50 XYZ ColorChecker patches using CIEDE2000. The CSV requires `patch`,
`reference_x`, `reference_y`, `reference_z`, `rendered_x`, `rendered_y`, and
`rendered_z` columns; `illuminant`, `stage`, and `neutral` are optional.
Both sides must use the same D50 reference white and XYZ scale (Y=1 or Y=100).
Adapt values from other white points to D50 before comparing them.
`--json PATH` additionally writes machine-readable results, including per-patch
errors and summaries grouped by illuminant and stage.

Run `cargo test --locked -p xtask colorchecker` for the color-difference reference
check and CSV/report regression tests. These also run with the workspace test
suite in CI; Python is not required for this diagnostic.

`calibraw-wb-diagnostics` is an intentionally separate CLI binary for inspecting
camera white-balance coefficients and the camera-to-working matrix without
starting the UI. Build it with `cargo build -p calibraw-cli --bin calibraw-wb-diagnostics`,
then run `target/debug/calibraw-wb-diagnostics RAW [--dcp PROFILE]
[--temperature K] [--tint T]`.

`calibraw-camera-match` fits the Camera match look of every RAW in the given
folders against its embedded preview, as the editor does, and prints the
held-out CIEDE2000 (mean and 90th percentile) after each model stage, the
alignment, the exposure the look gives the photo and its `corners` in EV,
fitted red and blue gains in EV, the largest CIELAB chroma the
accepted look gives a grey (`greys`), folded cells of the baked tables and the
guard's verdict. The errors judge only the colours a photo holds, so `greys`
is what shows a look that tints neutrals the photo lacks. The `selected`
column scores the accepted look or the canonical render on rejection. `fit by`
names the approach that led to the verdict: `area` first, then `colour` and
`curve` when the guard refused a look for spoiling a group of colours.
`contrast` is the group whose colour contrast the look raises most, as a
multiple of the larger of the preview's and the canonical render's. `worst
colour` is the group served worst, with its share of the compared pixels and
the rise of its hue error in degrees and of its mean CIEDE2000 over the
canonical render. With
`RUST_LOG=calibraw_core=debug` every refused approach and every corner exposure
tried is logged. `--dump DIRECTORY` writes the camera
preview, the canonical render and that selected render. It neither reads
nor writes sidecars. Run it in release with
`cargo run --release -p calibraw-cli --bin calibraw-camera-match -- FOLDER`.
The guard's thresholds in `pipeline/camera_look/fit.rs`, `colour_groups.rs`
and `colour_contrast.rs` were set from its numbers; measure again before changing them.

`calibraw-merge` runs the Library's merges without the app and prints their
progress, time and diagnostics: `cargo run --release -p calibraw-cli --bin
calibraw-merge -- --kind hdr --output merged.tif PHOTO...`; `--help` lists the
kinds and options. Merges are deterministic on one GPU, so equal checksums
before and after a change show that it left a merge alone.

The workspace crates are application-internal and explicitly set
`publish = false`; their package manifests intentionally retain repository
assets and build-time native contracts rather than pretending to be isolated
crates.

### App icon

`packaging/icons/render_icon.py` draws the icon in Blender, in a light and a dark version, and its
header says how to run it and what it writes. Then `cargo xtask icons` makes the Windows and Linux
icons and the store icon, which iOS uses too, from the rendered tiles.

- macOS 26 and later choose the light, dark or tinted version by the system's icon style; the tinted
  one uses the dark artwork, whose ring is light. Older macOS shows the light version.
- Everything else uses the dark version. Do not make Android's icon follow the system theme with
  `-night` resources: the launcher caches the icon, and on a Pixel 7 Pro with Android 17 it kept the
  version that matched the theme when the app was installed or updated.
- Icons up to 32 px come from `CalibRawIconSmall.png`, which has heavier strokes.
- Drawn by hand, so update them when the mark changes: `packaging/icons/calibraw.svg` (Flatpak),
  `drawable/ic_launcher_monochrome.xml` (Android themed icons) and `drawable/ic_notification.xml`.
  The last has no ring, as in one colour ring and sword look like a "task done" tick.

## RAW open and export performance

Use release builds for timings. The headless exporter now accepts `RUST_LOG`,
including per-program GPU compilation timings at debug level:

```sh
RUST_LOG=calibraw_core=info,calibraw_gpu=debug cargo run --release \
  -p calibraw-cli --bin calibraw-develop-export -- \
  --input photo.ARW --output photo.png
```

The UI assigns tile rendering 90% of export progress. With lens correction,
rotation, or cropping, tile rendering develops only the part of the photo the
output reads, and the remaining phase also includes resampling it, final
sharpening, color encoding, and file compression. Its duration
must be measured separately from tile rendering. Diagnostics report geometry
finalization and JPEG compression separately.

Lens, perspective, rotation and crop resampling runs on the GPU
(`pipeline/gpu/geometry_resample.rs`), which uploads only the source rows each
band of output reads. An 8- or 16-bit sRGB export with geometry is also
sharpened, watermarked and encoded there (`pipeline/gpu/output_finish.rs`,
`output_finish.wgsl`), which mirrors `output_sharpen_linear_row` and reads back
packed RGBA. GPU `exp`, `log2` and `pow` differ from the CPU's by a few ULP, so a
sample can differ from the CPU path by one 8-bit level, or a few 16-bit levels.
A finishing pipeline that cannot be created falls back to the CPU and records
why, and one that finds a pixel that is NaN or infinite leaves the rows from its
band on to the CPU. The diagnostics then say how many values of the rows it read
were not finite: none in all rows means the pass is at fault, and later exports
skip it until the app restarts. Other output spaces, float masters and exports without
geometry finish on the CPU: ordered batches of 32 rows across CPU cores, each
pixel retaining the serial calculation order. Rows are finished on their own thread while the GPU
renders the next band of tiles, or resamples the next band of output; without
geometry this holds a second band of tiles when the memory allowance has room
for it. A single JPEG
is compressed on another thread as its rows arrive. The linear raster the
resampler reads and the raster a JPEG XL or carousel slide encoder compresses
stay in memory up to an eighth of the device's RAM and are staged beside the
output beyond that. An export whose edit has no tone consumer neither renders
the tone guide nor reserves its halo, and tiles of the default size are
shrunk to the smallest square core that covers the photo in as many tiles,
except for an edit with a Lens Blur or Glow map, whose cell sums depend on
where tiles meet. Where the export keeps the RAW-stage scene from
the tone prepass, later passes never run the RAW stage again. Phones and
tablets keep it for every edit with a tone prepass, other GPUs only for one
with a full-image map such as Glow's. It is held in memory up to an eighth of
the memory available and otherwise staged beside the output, except on a GPU
with its own memory: that one runs the RAW stage again rather than wait for a
disk. For an edit with a Glow
map it keeps the creative pass's input the same way: the Glow map prepass
renders it for every tile, so the final tiles start there and do not repeat the
tone passes and Lens Blur. PNG uses fast lossless compression; file size
can increase.
Where possible, a pass of an export tile covers only the pixels later passes
read; a shader that reads further out must widen those bounds
([Shader stability](#shader-stability)).
Masks are rasterized once per tile and kept packed for the later passes.

A RAW open decodes the tiles of a Sony lossless compressed ARW on every core
(`raw_loader/libraw_loader/sony_tiles.rs`) and leaves every other file to
LibRaw. Row batches that run on Rayon take their scratch buffers from a
`ScratchPool`: Rayon's `*_init` adapters build a new one at almost every split,
and on a phone the page faults of those buffers cost more than the work.
GPU templates share deferred programs and compile the selected Bayer mode and
active denoise/CA paths. A newly enabled effect or mode may compile on first use.
Startup compiles no programs. An open compiles those of the photo's edit, and
the idle warm-up those of its export; nothing compiles inactive effects or
alternate demosaic/denoise variants, also not after an update.
An effect's first use, including rendering saved edits or an edited thumbnail,
can still encounter a native driver compiler failure. Deferred compilation
keeps that optional program out of startup; it does not repair the driver or
change the effect's output.

Local measurements on a 7028x4688 Sony ARW, Ryzen 7 5700X3D and RTX 4070 Ti
(Linux/Vulkan, release build, separate processes without an application program
template; driver caches were not cleared):

| Operation | Before | After |
| --- | ---: | ---: |
| First 1920-pixel preview, including decode and proxy | 26.4 s | 5.2 s |
| Full-size 16-bit PNG, including GPU setup | 48.3 s | 7.1 s |
| Full-size JPEG with 2-degree rotation, after the last tile | 12.1 s | 2.3 s |

The rotated JPEG files were byte-identical. Decoded RGBA16 PNG samples were
identical; the fast-compressed PNG was about 5.4% larger. These are single-image
local measurements, not a cross-platform comparison.

Moving geometry resampling to the GPU and keeping intermediates in memory took
the same photo with Lensfun correction from 5.5 s to 3.9 s as a full-size JPEG
and from 5.9 s to 4.4 s as a 16-bit PNG (export worker time, programs compiled
by the export). Its samples moved by at most 59 of 65535; positions are
evaluated in f32 on the GPU, where the CPU used f64.

A heavily edited 7028x4688 Sony ARW (four adjustment masks, Glow, Fog, Lens Blur
by depth, Vignette and Relight, with denoise and Lensfun correction) as a
full-size JPEG, and the CPU steps of opening it (decode, source corrections and a
1920-pixel proxy). Old and new builds ran alternately on the same device,
exports with a warm program cache:

| Device | Export before | Export after | Open before | Open after |
| --- | ---: | ---: | ---: | ---: |
| Ryzen 7 5700X3D, RTX 4070 Ti | 19.5 s | 3.7 s | 0.81 s | 0.18 s |
| Pixel 7 Pro (warm from earlier runs) | 156.4 s | 59.3 s | 1.73 s | 0.63 s |
| Lenovo Tab M11 (one export per build) | 812.2 s | 372.2 s | 3.72 s | 1.40 s |

The opened pixels and the tablet's export were identical. NVIDIA exports of an
edit with Lens Blur or light shafts vary from run to run, before and after, by a
few hundred pixels and at most 4 levels. The Pixel's export
differed in one 8x8 JPEG block by one level: the air light grid of a tile starts
where its pixels need it, which moves the rounding of its interpolation on Mali.
In a 16-bit PNG of an edit built on light shafts that is at most 1 of 65535, in
0.09% of the pixels.

Regression coverage is in `calibraw-gpu`: serial versus parallel export rows,
batch boundaries, cancellation and writer errors,
deferred program reuse, and specialized versus dynamic Bayer shader output
for every mode with denoise and CA enabled and disabled. Export geometry is
covered by the render-parity cases `geometry`, `perspective` and
`lens-correction`.

## Dependency duplicates

`cargo deny check bans` is reviewed with all supported target triples. Some
duplicate versions are unavoidable: desktop and Android graphics stacks,
Wayland/winit platform adapters, bindgen's parser toolchain, and framework
transitive dependencies have incompatible version requirements. Workspace
direct dependencies are kept on the versions used by the application, and no
dependency is upgraded solely to silence a duplicate-version warning.

## Experimental iOS

An unsupported prototype: the Android mobile UI on Metal, with a sandboxed
platform layer in `crates/calibraw-ui/src/platform/ios*.{rs,m}`.

- **Library.** Files and Photos pickers copy photos into `Documents/CalibRaw`
  (exposed in the Files app and USB file sharing). Library IDs are paths
  relative to that folder, so they survive container moves. Imports never
  overwrite. Photos uses the out-of-process picker without read permission and
  prefers RAW representations where Photos offers them.
- **Exports** are saved to Photos with Add Photos Only permission
  (`NSPhotoLibraryAddUsageDescription`); a denied or failed save reports an
  error rather than falling back to Files.
- **AI** links the pinned ONNX Runtime XCFramework and runs on the constrained
  CPU configuration; CoreML is not enabled. Device builds request the Increased
  Memory Limit entitlement, and BiRefNet is refused before loading when its CPU
  peak does not fit `os_proc_available_memory()`.
- **Not implemented:** Lensfun, camera-profile folders, CoreML, replay
  encoding and background-task integration.

Requirements: macOS, full Xcode with an iOS simulator runtime, Python 3,
autoconf, automake, GNU libtool and pkg-config, and rustup's cargo/rustc on
PATH (Homebrew's keg-only rustup: prepend `$(brew --prefix rustup)/bin`).
`scripts/build_ios.py` builds the pinned LibRaw for the target, downloads and
verifies the pinned ONNX Runtime, then bundles and signs the app:

```sh
# Simulator (Intel Macs: x86_64-apple-ios). --device <UDID> picks a simulator,
# --no-run only builds, --release optimizes.
rustup target add aarch64-apple-ios-sim
python3 scripts/build_ios.py

# Physical device with Developer Mode, paired in Xcode (xcrun devicectl list devices).
rustup target add aarch64-apple-ios
python3 scripts/build_ios.py --physical-device <UDID> --team <TEAM_ID>

# Unsigned ARM64 IPA for re-signing (e.g. AltStore); no device or team needed.
python3 scripts/build_ios.py --release --ipa
```

Device builds use `packaging/ios/CalibRaw.xcodeproj` for automatic development
signing and install `de.duecki.calibraw.ios-dev`; free accounts allow three
development apps with short-lived profiles. The IPA is written to
`target/ios-ipa/release/CalibRaw-ios-arm64.ipa`; the Build iOS workflow uploads
it and tagged releases attach it.

Tests: `python3 -m unittest discover -s scripts/tests -p 'test_build_ios.py'`
checks target selection without Xcode. `packaging/ios/tests/picker_lifecycle.m`
checks that the native pickers complete exactly once; run it on a booted Apple
Silicon simulator:

```sh
sdk=$(xcrun --sdk iphonesimulator --show-sdk-path)
xcrun --sdk iphonesimulator clang -target arm64-apple-ios17.0-simulator \
  -isysroot "$sdk" -fobjc-arc -Werror packaging/ios/tests/picker_lifecycle.m \
  -framework UIKit -framework Foundation -framework CoreGraphics \
  -framework UniformTypeIdentifiers -framework Photos -framework PhotosUI \
  -o target/picker-lifecycle-test
xcrun simctl spawn booted "$PWD/target/picker-lifecycle-test"
```

## Android Build & Signing

### Requirements

- Rust target `aarch64-linux-android`
- JDK 17, Python 3, Git, `patch`, `libclang`, `make`, and `pkg-config`
- Android SDK, Build Tools, and NDK versions from `Cargo.toml`
- The SDK's CMake 3.22.1 with Ninja, and its CMake package
  `android_onnxruntime_cmake_version` from `Cargo.toml` for ONNX Runtime
- `cargo-ndk` 4.1.2

```sh
export ANDROID_SDK_ROOT="$HOME/Android/Sdk"
sdkmanager 'cmake;3.22.1' 'cmake;4.1.2'
rustup target add aarch64-linux-android
cargo install cargo-ndk --version 4.1.2 --locked
```

Set `LIBCLANG_PATH` when `libclang.so` is outside the system search path.

### Build

```sh
./gradlew assembleDebug
adb install -r android/app/build/outputs/apk/debug/app-debug.apk
```

Gradle builds pinned LibRaw and Lensfun dependencies and packages the APK at
`android/app/build/outputs/apk/debug/app-debug.apk`. It also builds ONNX
Runtime with its WebGPU execution provider from source
(`android/app/src/main/cpp/cmake/OnnxRuntime.cmake`), which takes most of an
hour the first time and needs network access for the archives and Dawn
commits ONNX Runtime pins. The library is staged in
`android/native/onnxruntime/arm64-v8a` and reused while its recipe and the NDK
stay the same; set `CALIBRAW_ONNXRUNTIME_BUILD_JOBS` below the core count on
machines with less than about 2 GiB of memory per core. To build one ABI through
the compatibility helper, use `cargo xtask build-android arm64-v8a release`.

Depth Range masks, Fog, Relight and the other depth effects share one scene depth
result on every platform, from DA3Metric-Large at the longer side the Scene depth
quality names (504, 756 or 1008 px). The model predicts the depth and the sky; the
surface normals are derived from that depth on the CPU
(`SceneNormals::of_inverse_depth`). Depth made by an older model keeps its own
normals and renders as before until it is estimated again.

The app supports 16 KB pages. Verify a built APK with:

```sh
cargo xtask verify-android-16kb android/app/build/outputs/apk/debug/app-debug.apk
```

### Profiling on a device

`./gradlew assembleProfiling` builds
`android/app/build/outputs/apk/profiling/app-profiling.apk`: release Rust and
native libraries from the working tree (`cargo xtask build-android ABI
profiling`), signed with the debug key and `profileable` by the shell, so
simpleperf, heapprofd and `dumpsys` can attach. It installs as
`de.duecki.calibraw.profiling` ("CalibRaw Profiling") beside the release app
and keeps its own data.

GPU stage timing writes a timestamp around every compute pass of the editor's
preview stages and logs one diagnostics line per stage once the GPU ran it:
`GPU stage Output 652x978: 54.21 ms in 3 passes (...)`. Stage totals are
reliable; the split between passes is not, because GPUs overlap dispatches.
It needs the adapter's `TIMESTAMP_QUERY` and costs one atomic load per pass
when off. Turn it on with `CALIBRAW_GPU_STAGE_TIMING=1` on the desktop, or by
launching Android with the extra
`--ez de.duecki.calibraw.GPU_STAGE_TIMING true`.

While a control or a mask is dragged, a slow GPU shows a half-size preview that the full one replaces on release, fitted or zoomed in (`interactive_preview.rs`); a mask drag rasterizes only the layers it changes, at the reduced graph's mask atlas. The editor chooses by timing the batches of the preview that is shown. The Settings toggle "Allow lower quality while dragging" (`interactive_preview_fallback`, on by default on Android, off on desktop) allows this path at all; on the desktop `CALIBRAW_INTERACTIVE_PREVIEW=always`, `auto` or `off` overrides the setting to compare the paths. After every control drag the diagnostics line `Control drag: …` (`Control drag (zoomed in): …` when zoomed) logs how many GPU batches each preview ran and their median times, which is how to compare the two paths on a device.

A part of a frame that takes the UI thread longer than 250 ms logs
`UI thread held for 0.42s by the previews` (`app/frame_watch.rs`), in every
build. Look for it after using a new feature with a large photo and a heavy
edit, on a slow device where possible
([The UI thread does not wait](ARCHITECTURE.md#the-ui-thread-does-not-wait)).

`cargo xtask android-bench LABEL` measures the connected device. It installs
the profiling APK (`--apk PATH`, or `--no-install`), copies the scenario's
photo from `CALIBRAW_BENCH_PHOTOS` (checked against its SHA-256) and its
sidecar into the app's library, launches it with stage timing on and plays
the scenario's steps through `adb shell input`. For each step it records
SurfaceFlinger timestats (frames, present-to-present and post-to-acquire
percentiles), the GPU stage times and how often each stage ran, RSS and
`MemAvailable` sampled every second, memory after the step (`/proc`,
`dumpsys meminfo`, `dumpsys gpu --gpumem`), the app's heap purges and every
low-memory-killer kill. The report, `android-bench.json`, and the device log
of the run go to a new `$CALIBRAW_BASELINE_DIR/<date>-<revision>-LABEL`
folder; the app is stopped afterwards.

```sh
./gradlew assembleProfiling
CALIBRAW_BENCH_PHOTOS=/path/to/Demo cargo xtask android-bench before
cargo xtask android-bench-compare "$CALIBRAW_BASELINE_DIR"/<before> "$CALIBRAW_BASELINE_DIR"/<after>
```

The default scenario, `xtask/android-bench/tab-m11.json`, holds the Lenovo Tab
M11's coordinates in landscape (`--scenario` picks another; `--package`
another installed build). Its taps open the first library tile, so the
profiling app's library must hold only the scenario's photo, and the app
must have been opened once, with onboarding finished and update checks
declined. Its last steps run every AI job (Sky, Depth, Object, Remove,
Subject; each waits for the `AI job … finished` diagnostics line), so the
profiling app must also have downloaded every model, which it keeps in its
private storage, and have Show tutorials turned off in Settings, since a
tutorial covers the screen the taps expect; run each job by hand once. The
Subject job runs last because the system may kill the app during it, which
ends the run. The bench refuses a display whose current size differs from
the scenario's.

Scenario steps list measured `actions` and unmeasured `then` actions (undo,
opening a panel section): `launch`, `tap`, `double_tap`, `swipe`, `sleep_ms`,
`wait_log` (a line the app logs) and `screenshot`, which saves
`screens/<step>-<name>.png` in the run folder for checking coordinates.
Coordinates must not depend on a scroll position: `adb shell input` swipes
scroll a different distance from run to run, so the scenario reaches lower
controls by collapsing the sections above them, from the top of the panel.
Each launch starts with only Light expanded.
`android-bench-compare BEFORE AFTER` prints every figure of both runs side by
side, matched by step and figure name.

### GitHub release signing

Direct pushes to `main` and `v*` tags published through the **Release** workflow
build the same signed release APK. Pull requests, pushes to other branches, and
manual runs build a debug APK and do not access the release-signing secrets.
Signed APKs use `1000000 + git rev-list --count HEAD` as their Android version
code, so a release tag on a main-branch commit has the same code as that commit's
main build. This also keeps new signed APKs above the older run-number-based
builds, allowing Android to install them as updates when the signing key matches.

Create the upload keystore once and keep it backed up securely. Losing it means
future APK updates cannot be signed with the same identity.

```sh
keytool -genkeypair \
  -keystore calibraw-release.keystore \
  -storetype PKCS12 \
  -alias calibraw \
  -keyalg RSA \
  -keysize 4096 \
  -validity 10000
openssl base64 -A -in calibraw-release.keystore > calibraw-release.keystore.base64
```

In the GitHub repository, open **Settings > Secrets and variables > Actions**,
choose **New repository secret**, and add:

- `CALIBRAW_ANDROID_KEYSTORE_BASE64`: contents of
  `calibraw-release.keystore.base64`
- `CALIBRAW_ANDROID_STORE_PASSWORD`: the keystore password
- `CALIBRAW_ANDROID_KEY_ALIAS`: the alias passed to `keytool` (`calibraw` above)
- `CALIBRAW_ANDROID_KEY_PASSWORD`: the key password (use the keystore password
  for the PKCS12 keystore generated above)

The release job fails instead of creating an unsigned release when any secret
is absent or invalid. Its artifact is named
`calibraw-android-release-arm64-v8a` and contains the APK plus its SHA-256 file.

### Storage

Imports use Android's document picker and are copied to
`Android/media/de.duecki.calibraw/.library`; matching `.calibraw` sidecars, also those of
virtual copies, remain next to each RAW. Legacy layouts are migrated only after a successful copy.

Settings › Export folder says where exports, Share, carousels, library batches
and edit replays go:

- CalibRaw folder (the default): `Pictures/CalibRaw`, and `Movies/CalibRaw`
  for edit replays, through MediaStore where available; MediaStore numbers a
  name that is already taken, and the reported location is read back from it.
- Photo's folder: beside the photo in its linked folder, named `name-1.jpg`
  when the name is taken. Photos copied into `.library` go to
  `Pictures/CalibRaw`, as `.library` is hidden from galleries and the folder
  they came from is unknown.
- Ask every time: the system folder picker opens for each export, batch,
  carousel or replay, at the folder picked last. Its grant is not kept, so the
  folder does not become a linked folder.

An export that cannot be copied into its folder (the folder was unlinked, a
card was removed) is saved to `Pictures/CalibRaw` instead, and a dialog or the
batch summary says so. On Android 8 and 9 that needs the storage permission
already granted; without it the export fails.

A linked folder is worked on where it is: photos, `.calibraw` sidecars, XMP
sidecars and AI results stay in the folder the person picked, so syncing it with another device
behaves as on desktop. Linking takes no manifest permission. The system picker
refuses the top level of storage, `Download` and `Android`. Unlinking only
releases the grant. Photos other apps send always go to `.library`, and the
library switches to it to show them.

The LUT folder (Settings › LUT folder) is only read: CalibRaw keeps no write
access to it, so Import… in the LUT card copies into the app's own library on
Android, where on the desktop it copies into the folder the card shows. A LUT
that is used is kept as `luts/<id>.cube` in the app's data folder without an
entry in `luts.json`, and stays there when no photo uses it any more. The last
scan is cached in `luts/folder-index.json`, which may be deleted at any time.


Exports, merges, AI jobs and model downloads go on while the app stays open in
the background, in a foreground service with a progress notification
([Running without a window](ARCHITECTURE.md#running-without-a-window-android)).
Android 13 and newer ask once for the notification permission; without it the
tasks still run, but show nothing outside the app. To check a change to a long
task on a device, start it and

- stay in the app: there is no notification, and a toast says how an export or
  a merge went;
- press Home: the notification follows the task, and a second one says how it
  went;
- return to the app, during the task and after it: every notification is gone;
- swipe the app out of the recent apps: the service stops, and its
  notification goes without another one;
- end the process with `adb shell run-as de.duecki.calibraw kill -9 PID` (debug
  builds): a notification says that the task was interrupted;
- cancel it from the notification;
- open the app after it finished: previews are back and the edit is saved.

`adb shell dumpsys activity services de.duecki.calibraw` shows the service, and
`adb shell dumpsys activity processes de.duecki.calibraw` the priority Android
gives the process.
