# CalibRaw's wgpu-core patch

**Remove this directory when CalibRaw moves to wgpu 31 or later.** wgpu 31.0.0
contains the fix; wgpu 30.0.2 does not.

Source: the unmodified crates.io `wgpu-core` 30.0.2 package, with its upstream
MIT/Apache-2.0 licenses retained. The only change is a backport of upstream
[PR 9958](https://github.com/gfx-rs/wgpu/pull/9958) (commit `385520f7`),
without its changelog entry, in `Device::maintain` in `src/device/resource.rs`:

- A poll whose wait timed out no longer reports an empty queue. Before, another
  thread could retire the last submissions between this poll's read of the
  fence and its look at the queue, and the poll panicked with "If the queue is
  empty, the current submission index (…) should be at least the wait
  submission index (…)".

CalibRaw waits in 100 ms slices (`wait.rs` in calibraw-gpu) while other threads
submit and poll on the same device, so slow GPU work can hit this. An export of
a 102 MP GFX100 II RAF in the background on a Galaxy S25 Ultra ended with
"export worker stopped unexpectedly".

## Removing it

egui-wgpu decides the wgpu version. Its newest release on 2026-12-25, 0.38.1,
still needs wgpu 30; the update to 31 is
[egui PR 9018](https://github.com/emilk/egui/pull/9018). Once an egui release
uses wgpu 31:

1. Delete `vendor/wgpu-core`.
2. In the root `Cargo.toml`, delete its `[patch.crates-io]` line and its
   `exclude` entry. Cargo warns that the patch "was not used in the crate
   graph" until then.
3. Regenerate the Flatpak sources with `scripts/flatpak.sh sources`.

A later 30.x release may still lack the fix: before removing the patch for one,
check that its `Device::maintain` has `wait_succeeded`. The other wgpu patches
(`vendor/wgpu`, `vendor/wgpu-hal`, `vendor/naga`) are reviewed separately; see
their `CALIBRAW_PATCHES.md`.
