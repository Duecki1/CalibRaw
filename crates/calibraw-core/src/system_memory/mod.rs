//! Installed and available physical memory, for sizing background work pools
//! and export tiles, and returning freed heap memory to the system. Each
//! platform has its own source.

#[cfg(any(target_os = "android", all(target_os = "linux", target_env = "gnu")))]
mod heap_purge;
#[cfg(any(target_os = "linux", target_os = "android", test))]
mod procfs;
#[cfg(target_os = "macos")]
mod sysctl;
#[cfg(windows)]
mod win32;

/// Total physical memory in bytes, or `None` when the platform does not report it.
pub fn total_memory_bytes() -> Option<u64> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let bytes = procfs::total_memory_bytes();
    #[cfg(windows)]
    let bytes = win32::total_memory_bytes();
    #[cfg(target_os = "macos")]
    let bytes = sysctl::total_memory_bytes();
    #[cfg(not(any(
        target_os = "linux",
        target_os = "android",
        windows,
        target_os = "macos"
    )))]
    let bytes = None;
    bytes
}

/// Memory the system can give to new allocations without swapping, in bytes
/// (Linux and Android `MemAvailable`, Windows `GlobalMemoryStatusEx::ullAvailPhys`),
/// or `None` when the platform does not report it. It changes from moment to
/// moment; read it when sizing work, not once per process.
pub fn available_memory_bytes() -> Option<u64> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let bytes = procfs::available_memory_bytes();
    #[cfg(windows)]
    let bytes = win32::available_memory_bytes();
    #[cfg(not(any(target_os = "linux", target_os = "android", windows)))]
    let bytes = None;
    bytes
}

/// Number of physical CPU cores (excluding SMT/Hyper-Threading siblings), or
/// `None` when the platform does not report topology.
pub fn physical_core_count() -> Option<usize> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let cores = procfs::physical_core_count();
    #[cfg(windows)]
    let cores = win32::physical_core_count();
    #[cfg(target_os = "macos")]
    let cores = sysctl::physical_core_count();
    #[cfg(not(any(
        target_os = "linux",
        target_os = "android",
        windows,
        target_os = "macos"
    )))]
    let cores = None;
    cores
}

/// Asks a background thread to return the heap's free pages to the system.
/// Requests made while a purge is queued or running are served by one more.
///
/// Bionic and glibc keep the pages of freed allocations in the process, so
/// after a large job the system still counts memory as used that the app gave
/// back. On Android, whose app default `M_DECAY_TIME` 1 releases them only
/// during later allocations, the low-memory killer then ends other apps, or
/// this one; measured on a Lenovo Tab M11 after a subject mask: 1.68 GB of
/// native heap mapped, 275 MB of it allocated. Elsewhere the allocator
/// returns freed memory by itself and this does nothing.
///
/// A purge blocks for up to a few hundred milliseconds (0.36 s for 1.3 GB on
/// a Helio G88), so it never runs on the caller's thread.
pub fn release_free_heap() {
    #[cfg(any(target_os = "android", all(target_os = "linux", target_env = "gnu")))]
    heap_purge::request();
}

/// While one lives, the heap returns freed memory to the system at once
/// instead of keeping it for later allocations. For jobs that free and
/// allocate large buffers all the time, as ONNX Runtime does for the tensors
/// between a model's nodes.
///
/// Only Android's allocator keeps so much that it matters: on a Lenovo Tab
/// M11 (Android 15) two BiRefNet runs in one session peaked at 1930 and
/// 2233 MiB of heap, against 1283 MiB for both with this, with the same output
/// and in the same time (99 and 96 s). Elsewhere it does nothing.
///
/// Starting and ending it can block for as long as a purge does
/// ([`release_free_heap`]): for worker threads.
#[must_use = "the heap keeps freed memory again once this is dropped"]
pub struct PromptHeapRelease(());

impl PromptHeapRelease {
    pub fn begin() -> Self {
        #[cfg(target_os = "android")]
        heap_purge::begin_prompt_release();
        Self(())
    }
}

impl Drop for PromptHeapRelease {
    fn drop(&mut self) {
        #[cfg(target_os = "android")]
        heap_purge::end_prompt_release();
    }
}
