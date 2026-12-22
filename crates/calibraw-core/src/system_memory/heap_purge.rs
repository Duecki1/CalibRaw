//! Android (Bionic), Linux (glibc): returning the allocator's free pages on a
//! background thread (`super::release_free_heap`), and on Android as soon as
//! they are freed (`super::PromptHeapRelease`).

use std::{ffi::c_int, sync::mpsc, sync::OnceLock, time::Instant};

/// Queues a purge, starting the purge thread on first use.
pub(super) fn request() {
    static PURGES: OnceLock<Option<mpsc::Sender<()>>> = OnceLock::new();
    let purges = PURGES.get_or_init(|| {
        let (sender, requests) = mpsc::channel::<()>();
        std::thread::Builder::new()
            .name("calibraw-heap-purge".to_owned())
            .spawn(move || {
                while requests.recv().is_ok() {
                    while requests.try_recv().is_ok() {}
                    purge_free_heap();
                }
            })
            .map_err(|error| log::warn!("could not start the heap purge thread: {error}"))
            .ok()
            .map(|_| sender)
    });
    if let Some(purges) = purges {
        let _ = purges.send(());
    }
}

fn purge_free_heap() {
    let resident_before = resident_mib();
    let started = Instant::now();
    if !purge_allocator() {
        return;
    }
    if let (Some(before), Some(after)) = (resident_before, resident_mib()) {
        crate::diagnostics::record(format!(
            "Returned freed memory: resident {before} -> {after} MiB in {} ms",
            started.elapsed().as_millis()
        ));
    }
}

/// Returns the allocator's free pages; `false` when it could not.
#[cfg(target_os = "android")]
fn purge_allocator() -> bool {
    /// Purges free memory, including the threads' caches (API 34+).
    const M_PURGE_ALL: c_int = -104;
    /// Purges free memory outside the threads' caches (API 28+).
    const M_PURGE: c_int = -101;
    // Both options ignore the value.
    set_malloc_option(M_PURGE_ALL, 0) || set_malloc_option(M_PURGE, 0)
}

/// Sets a Bionic allocator option; `false` when this Android does not have it.
#[cfg(target_os = "android")]
fn set_malloc_option(option: c_int, value: c_int) -> bool {
    extern "C" {
        /// Bionic's `mallopt`, available since API 26: 1 on success, 0 for
        /// an option this Android does not have.
        fn mallopt(option: c_int, value: c_int) -> c_int;
    }
    // SAFETY: `mallopt` only reads its two integers and is thread-safe. An
    // Android without the option returns 0 and changes nothing. The callers
    // pass only values Bionic's malloc.h documents, as some versions abort
    // on others.
    unsafe { mallopt(option, value) == 1 }
}

/// Counts the live `super::PromptHeapRelease`s. Its lock also orders the
/// changes of the process-wide setting.
#[cfg(target_os = "android")]
static PROMPT_RELEASES: std::sync::Mutex<usize> = std::sync::Mutex::new(0);

#[cfg(target_os = "android")]
pub(super) fn begin_prompt_release() {
    let mut releases = PROMPT_RELEASES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if *releases == 0 {
        set_page_retention(false);
    }
    *releases += 1;
}

#[cfg(target_os = "android")]
pub(super) fn end_prompt_release() {
    let mut releases = PROMPT_RELEASES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *releases = releases.saturating_sub(1);
    if *releases == 0 {
        set_page_retention(true);
    }
}

/// Whether the allocator keeps freed pages for a while, as the zygote sets it
/// for every app (`PreApplicationInit` in Android's
/// core/jni/com_android_internal_os_Zygote.cpp), or returns them at once.
#[cfg(target_os = "android")]
fn set_page_retention(keep: bool) {
    /// 0 returns unused pages immediately, 1 at a device-specific interval
    /// (Bionic's malloc.h, API 27+).
    const M_DECAY_TIME: c_int = -100;
    set_malloc_option(M_DECAY_TIME, c_int::from(keep));
}

/// Returns the allocator's free pages; `false` when it could not.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn purge_allocator() -> bool {
    extern "C" {
        /// glibc's `malloc_trim`: returns the free pages of every arena,
        /// keeping `pad` bytes at the top of the main one; 1 when it released
        /// any memory.
        fn malloc_trim(pad: usize) -> c_int;
    }
    // SAFETY: `malloc_trim` takes a plain integer and locks each arena while
    // it trims it, so it is safe beside allocations on other threads.
    unsafe { malloc_trim(0) == 1 }
}

/// The process's resident memory (`VmRSS`), in MiB.
fn resident_mib() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find(|line| line.starts_with("VmRSS:"))?;
    let kib: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kib / 1024)
}
