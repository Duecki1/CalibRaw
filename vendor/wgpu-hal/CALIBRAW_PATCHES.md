# CalibRaw diagnostic patch

Source: the unmodified crates.io `wgpu-hal` 30.0.2 package, with its upstream
MIT/Apache-2.0 licenses retained. Local Vulkan changes include:

- Before converting a Vulkan failure into `DeviceError::Unexpected`,
  `OutOfMemory` or `Lost`, log the original Vulkan result and a Rust backtrace
  identifying the backend operation. Unexpected results otherwise lose their
  native error code before the application receives its device-lost callback.

- Native swapchain semaphores retain their device and are destroyed when their
  last owner drops. The swapchain releases its references after its idle wait.
  An acquired frame can outlive that wait during device-loss cleanup.

- On Arm's proprietary Mali Vulkan driver (`vk::DriverId::ARM_PROPRIETARY`),
  isolate `DescriptorAllocator` pool buckets per `VkDescriptorSetLayout`
  (`Workarounds::ISOLATE_DESCRIPTOR_POOLS_PER_LAYOUT`) with lazy 4-set initial
  pools. In `libGLES_mali.so` (verified on Pixel 8 Pro crash reports and Pixel
  7 Pro Android 17 driver disassembly), `vulkan::descriptor_pool::free_descriptor_set`
  releases its reference on `vulkan::descriptor_set_layout` without clearing the
  cached `hal::descriptor_set_layout*` inside the freed `gfx::descriptor_set`;
  sharing a `VkDescriptorPool` across layouts then causes a use-after-free in
  `gfx::descriptor_set::is_compatible_with_layout` (`SEGV_MTESERR` under ARM
  MTE) when another layout allocates from that pool after the first layout is
  destroyed.

Backtraces are
captured only on these error paths. CalibRaw's bounded persistent logger keeps
these records outside logcat. Keep the version pinned and review/remove this
patch when updating wgpu.
