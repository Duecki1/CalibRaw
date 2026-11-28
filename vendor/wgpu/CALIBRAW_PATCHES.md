# CalibRaw diagnostic patch

Source: the unmodified crates.io `wgpu` 30.0.2 package, with its upstream
MIT/Apache-2.0 licenses retained. The local change is confined to
`src/backend/wgpu_core.rs`:

- Log a failed `Queue::write_buffer_with` operation's phase (destination
  validation versus staging allocation/map), requested bytes, and original
  wgpu-core error before passing that error to the existing handler.

wgpu 30 reports surface texture discard errors through the error sink, which
ignores a lost device and leaves it to the device-lost callback, so the
discard patch CalibRaw carried on 29.0.4 was dropped.
Keep the version pinned and review/remove this patch when updating wgpu.
