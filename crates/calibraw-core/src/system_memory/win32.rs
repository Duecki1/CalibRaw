//! Windows: `GlobalMemoryStatusEx` and `GetLogicalProcessorInformationEx`.

use windows_sys::Win32::System::SystemInformation::{
    GetLogicalProcessorInformationEx, GlobalMemoryStatusEx, RelationProcessorCore, MEMORYSTATUSEX,
    SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX,
};

fn memory_status() -> Option<MEMORYSTATUSEX> {
    let mut status = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: `status` is a valid, writable MEMORYSTATUSEX whose `dwLength`
    // is set as the API requires; it lives for the duration of the call.
    let succeeded = unsafe { GlobalMemoryStatusEx(&mut status) } != 0;
    succeeded.then_some(status)
}

pub(super) fn total_memory_bytes() -> Option<u64> {
    let status = memory_status()?;
    (status.ullTotalPhys > 0).then_some(status.ullTotalPhys)
}

pub(super) fn available_memory_bytes() -> Option<u64> {
    let status = memory_status()?;
    (status.ullAvailPhys > 0).then_some(status.ullAvailPhys)
}

/// Counts physical CPU cores across all processor groups via
/// `GetLogicalProcessorInformationEx(RelationProcessorCore)`.
pub(super) fn physical_core_count() -> Option<usize> {
    let mut returned_len: u32 = 0;
    // SAFETY: Passing a null buffer queries the required byte length into
    // `returned_len` (per Microsoft Win32 docs for
    // `GetLogicalProcessorInformationEx`).
    unsafe {
        GetLogicalProcessorInformationEx(
            RelationProcessorCore,
            std::ptr::null_mut(),
            &mut returned_len,
        );
    }
    let byte_len = usize::try_from(returned_len).ok()?;
    if byte_len == 0 {
        return None;
    }
    let elem_size = std::mem::size_of::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX>();
    let mut storage =
        vec![SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX::default(); byte_len.div_ceil(elem_size)];
    let mut actual_len = returned_len;
    // SAFETY: `storage` is properly aligned for
    // `SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX` and has at least `actual_len`
    // writable bytes.
    let ok = unsafe {
        GetLogicalProcessorInformationEx(
            RelationProcessorCore,
            storage.as_mut_ptr(),
            &mut actual_len,
        )
    } != 0;
    if !ok {
        return None;
    }
    let filled_bytes = usize::try_from(actual_len).ok()?;
    let storage_bytes = storage.len().saturating_mul(elem_size);
    let len = filled_bytes.min(storage_bytes);
    // SAFETY: `storage` is initialized and valid for `storage_bytes >= len`
    // contiguous bytes for the lifetime of this slice.
    let bytes = unsafe { std::slice::from_raw_parts(storage.as_ptr().cast::<u8>(), len) };
    // Each `SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX` record begins with
    // `(Relationship: i32, Size: u32)` at offsets 0 and 4 (`#[repr(C)]`).
    let header_size = 8usize;
    let mut offset = 0usize;
    let mut cores = 0usize;
    while offset.saturating_add(header_size) <= bytes.len() {
        let relationship = i32::from_ne_bytes(
            bytes[offset..offset + 4]
                .try_into()
                .expect("4-byte Relationship header"),
        );
        let size = u32::from_ne_bytes(
            bytes[offset + 4..offset + 8]
                .try_into()
                .expect("4-byte Size header"),
        );
        let Ok(size) = usize::try_from(size) else {
            break;
        };
        if size < header_size || offset.saturating_add(size) > bytes.len() {
            break;
        }
        if relationship == RelationProcessorCore {
            cores += 1;
        }
        offset += size;
    }
    (cores > 0).then_some(cores)
}
