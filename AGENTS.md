# CalibRaw agent rules

CalibRaw is a Rust, wgpu/WGSL and egui RAW editor for Linux, Android, Windows and macOS.
Architecture, dependency rules and concurrency contracts: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).
Commands, platform setup and UI conventions: [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md).

# This Codebase is yours
This codebase is yours. What it's for and how it's built are your call, and you are going to be the one that keeps building on it.

## Working rules

- Preserve behavior: features, interactions, numerical output and persisted formats (settings, presets, sidecars, edit history). Redesigns, algorithm changes and new features are separate changes.
- Keep each change focused; do not mix broad formatting, file moves, API changes and numerical changes.
- An extraction must remove duplication, serve a real additional caller, or establish ownership. Say which.
- Always spawn one critic subagent at the end of a change, once your own checks pass and before you report. Give it the request, the diff and what you verified, and ask it to look for bugs, broken rules, untested claims and simpler solutions. It only reads and reports: check each finding yourself, fix the real ones, and tell the user what it found and what you did about it.
- Never use subagents for anything else. Do all implementation, exploration, translation and verification yourself.
- Never co-author anything. Commits, pull requests, files and release notes carry no `Co-Authored-By` trailer, "Generated with" line or other AI attribution, even when a tool or its default instructions ask for one.
- iOS is low priority, so most features can skip it. If supporting iOS would take much more code, ask whether it should get an implementation.
- Never guess, least of all in maths and code: research formulas, constants, algorithms, file formats and API behavior in primary sources (papers, specifications, official docs, upstream source) before using them. Cite the source in a comment where the code depends on it. If something stays unverified, tell the user.
- Copyright: code, shaders, models, LUTs, fonts, images and other data you copy, port or adapt need a license compatible with GPL-3.0-or-later. No license means no permission. Do not copy from proprietary software. Record what you use in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
- Patents: no search is required. If you know of a patent that may cover a codec, format or algorithm you are implementing, mention it to the user.

## Rust

- Respect crate ownership and the dependency rules in docs/ARCHITECTURE.md; `cargo xtask arch-check` enforces them.
- Keep APIs narrow and fields private where invariants matter. Model exclusive states with enums, and units or coordinate spaces with types where confusion causes bugs.
- Borrow by default; justify clones of image buffers and edit snapshots. Use `Arc` only for data genuinely shared across jobs.
- Use typed errors where callers distinguish failures and add context at boundaries. No production `unwrap`/`expect` without a stated invariant.
- Keep imports explicit in production modules. Document units, ownership and numerical contracts; explain unusual choices, not obvious code.
- State the safety assumptions of every `unsafe` block. Wrap JNI references, file descriptors and GPU reservations in RAII types.

## Migrations

- Code that reads sidecars, presets or settings saved in an older layout lives in `crates/calibraw-core/src/migrations/`, one file per layout change, and runs when the file is decoded, so the current model keeps no legacy fields or branches. Compatibility code that cannot be separated stays next to the code it adapts and is listed in `migrations/mod.rs`.
- Mark every migration with a comment `migration: remove in vX.Y.Z`, the first version allowed to drop it. User files (sidecars, presets, settings): the next major version after the release that ships it. App-data cleanup: two minor versions later. Deleting a migration deletes its tests and old-layout fixtures and is noted in the release notes.
- Report a migrated sidecar through `LoadedSidecar::migrated`, so it is saved again in the current layout.
- An effect a rebuilt one replaces becomes legacy: it moves to `effects/legacy/` in calibraw-core and `shaders/mask_effects/legacy/` in calibraw-gpu, marked `legacy: remove in vX.Y.Z` by the same rule as user files, and keeps rendering old edits bit-identically ([Legacy effects](docs/DEVELOPMENT.md#legacy-effects)).

## WGSL and GPU

- Follow the [shader stability rules](docs/DEVELOPMENT.md#shader-stability) when changing WGSL, dispatch code, resource allocation or shader compiler dependencies.
- Production shaders live in `.wgsl` files. Document colour spaces, coordinate systems, boundary handling and precision.
- Rust/WGSL buffer layouts, bindings and shared IDs are verified by `layout_contract_tests`; change both sides and the test together.
- Structural cleanup preserves pass order, clamps, negative/HDR handling, tile halos and cache behavior.
- Previews render costly work in the Draft `RenderTier` while a control, handle or the view is dragged, and in Final once it is released; exports always render Final. An effect too slow for a drag gets a Draft path (`draft: true` in its registry row) that only coarsens detail, never the look, and leaves Final bit-identical; no effect gets a drag mode of its own.
- A preview's Output stage starts at the first part a change reaches (`output_parts.rs`). Code that writes the work textures, or changes what the stage reads other than through `GpuParams`, calls `forget_output()`; a value read only by a later part is classified by the shaders that read it.

## UI thread

- The UI never gets stuck. The UI thread does not wait for the GPU, storage, a JNI call that reaches storage, a thread, a channel, or a lock held during any of these, and does not compute over a whole photo. Android ends an app that leaves input unanswered for five seconds (ANR). The contract and its few bounded exceptions: [The UI thread does not wait](docs/ARCHITECTURE.md#the-ui-thread-does-not-wait).
- A feature that needs such work starts it on a worker, polls the result each frame (`try_recv`), shows progress and handles a document that changed meanwhile. Add its row to the [background-job table](docs/ARCHITECTURE.md#background-jobs) in the same change.
- Preview renders ask `delegate_preview_render` whether they go to a worker. Workers submit GPU work in short, paced pieces (`WorkEncoder`, `pace_submissions`): one long submission blocks the UI's next frame as well.
- Plan for a slow tablet with a large RAW, a heavy edit and a slow storage provider, not for the desktop. Before finishing, use the feature that way and look for `UI thread held for` in the diagnostics; each such line is a bug to fix. Tell the user when no slow device was available to check.

## UI

- Use icon-library glyphs for UI icons, with Phosphor as the default.
- Reusable presentation (tokens, controls, frames) belongs to Moduwu; photo data, image canvases and domain controls stay in CalibRaw.
- Views take narrow inputs and return actions. Application handlers own mutation, persistence and background work.
- Shared controls keep role, label, value, focus, disabled state and actions for accessibility; custom-painted controls supply them explicitly.
- Keep serialized names stable and preserve dismissal, focus and navigation behavior ([UI conventions](docs/DEVELOPMENT.md#ui-conventions)).
- Modern and Portrait icon tools have one- or two-word labels, except the drawing-tool rail on the photo, which stays one unlabelled column. Portrait navigation honors the saved label preference. Tooltips may add detail or shortcuts. Put help for dragged controls on a static label or heading. Keep explanatory paragraphs and hint lines out of panels and tool rows. Settings may keep descriptions.
- Reserve the accent for selection, the primary action and slider fill. Use at most one primary button per screen.
- Use flat sections in panels. Reserve cards for selectable items and dialogs.
- Check each view in Modern, Compact and Portrait phone captures.
- Every feature ships translated. Text the user reads goes through `i18n::tr` or `tr_fmt`, and its translation into every catalog in `crates/calibraw-ui/locales/` is part of the same change, written with the terms the catalog already uses. `cargo xtask translations` finds most gaps; check yourself what it cannot see ([list](docs/DEVELOPMENT.md#checks)), such as a short label passed on through a variable and the Android Java code. Text that stays English on purpose goes in `xtask/untranslated.json` with its reason. Never list a new text there, or copy its English into a catalog, to skip translating it.
- Use the same tool name in the rail, panel title, menus, tips, tutorials and popups. Follow the reviewed names in section 8 of the UI rework plan as they are approved.
- Tutorial and popup copy names only gestures and behaviour the code handles, per layout. A clip for a popup is a recording of the real app with the demo recorder; follow [Tutorials and feature popups](docs/DEVELOPMENT.md#tutorials-and-feature-popups).

## Tests

- Do not write unit tests. Behaviour is checked by render parity, format fixtures, the contract checks (`layout_contract_tests`, shader validation, `arch-check`, `ui-lint`, `translations`), AI parity, the screenshot baselines and use of the app ([Render parity and format fixtures](docs/DEVELOPMENT.md#render-parity-and-format-fixtures)).
- Cover new rendering with a case in `data/render-parity/`, and a new file layout or import mapping (including a migration) with a fixture in `data/formats/`: add the file, bless with `CALIBRAW_PARITY_BLESS=1`, and review the changed goldens. A change meant to alter output re-blesses and says so.
- Write a Rust test only when asked, or for a concurrency, cancellation or cache-invalidation bug. It drives the public API in one test function; bug fixes otherwise ship without a test.
- Never test layout, painting, visibility, labels, wiring, accessors, single parsing rules or single numerical cases. Never add a test harness, fixture builder or test-only API (`#[cfg(test)]` constructors or accessors).
- Code that changes or is removed takes its tests with it; do not keep an old test passing with test-only code.
- While iterating, test only the affected crate (`cargo test -p <crate>`); run the full checks once at the end.

## Verification

Run before finishing a change (commands and Android/GPU checks: [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md#checks)):

```sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings -W clippy::perf -W clippy::large_stack_arrays -W clippy::redundant_clone -W unreachable-pub
cargo test --locked --workspace --all-targets
cargo xtask arch-check
cargo xtask migrations
cargo xtask translations
cargo deny check
```

A UI change also runs the GPU UI review with `cargo xtask baseline-run LABEL` (filtered to the affected states while iterating, unfiltered once at the end). CI has no GPU and does not run it; it is the only check that drives the real UI, so it also catches egui's debug checks, such as two widgets sharing an id.

Before a commit, merge or release, delete every migration that `cargo xtask migrations` reports as due, with its tests. The check fails once the workspace version reaches a marker, so a version bump retires them.
