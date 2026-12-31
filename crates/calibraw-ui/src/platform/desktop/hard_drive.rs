//! Whether a folder is on a spinning hard drive, as its drive reports it.

use std::path::Path;

/// `false` also where the drive does not say, as for network folders.
pub(in crate::platform) fn is_on_hard_drive(folder: &Path) -> bool {
    imp::is_on_hard_drive(folder).unwrap_or(false)
}

#[cfg(target_os = "linux")]
mod imp {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::MetadataExt;
    use std::path::{Path, PathBuf};

    pub(super) fn is_on_hard_drive(folder: &Path) -> Option<bool> {
        let folder = std::fs::File::open(folder).ok()?;
        let device = folder.metadata().ok()?.dev();
        let (major, minor) = (libc::major(device), libc::minor(device));
        disk_is_rotational(Path::new(&format!("/sys/dev/block/{major}:{minor}"))).or_else(|| {
            // Btrfs and others number their volumes apart from the drive
            // they are on, which the mount still names.
            let drive = mounted_drive(&folder)?;
            disk_is_rotational(&Path::new("/sys/class/block").join(drive.file_name()?))
        })
    }

    /// `queue/rotational` and `removable` of the disk behind a block device's
    /// sysfs folder, <https://docs.kernel.org/admin-guide/abi-stable.html>
    /// (`/sys/block/<disk>/…`). USB sticks and card readers, whose media are
    /// removable, often report themselves as rotational.
    fn disk_is_rotational(device: &Path) -> Option<bool> {
        // A partition's folder lies in that of its disk.
        let disk = [device.to_owned(), device.join("..")]
            .into_iter()
            .find(|folder| folder.join("queue").is_dir())?;
        let flag = |name: &str| {
            let value = std::fs::read_to_string(disk.join(name)).ok()?;
            Some(value.trim() == "1")
        };
        Some(flag("queue/rotational")? && !flag("removable")?)
    }

    /// The device `file`'s file system is mounted from: the mount id in
    /// <https://man7.org/linux/man-pages/man5/proc_pid_fdinfo.5.html> finds
    /// its line of
    /// <https://man7.org/linux/man-pages/man5/proc_pid_mountinfo.5.html>.
    fn mounted_drive(file: &std::fs::File) -> Option<PathBuf> {
        let fdinfo =
            std::fs::read_to_string(format!("/proc/self/fdinfo/{}", file.as_raw_fd())).ok()?;
        let mount_id = fdinfo
            .lines()
            .find_map(|line| line.strip_prefix("mnt_id:"))?
            .trim();
        let mounts = std::fs::read("/proc/self/mountinfo").ok()?;
        let mounts = String::from_utf8_lossy(&mounts);
        let mount = mounts
            .lines()
            .find(|line| line.split(' ').next() == Some(mount_id))?;
        // "… - type source options"
        let (_, file_system) = mount.split_once(" - ")?;
        let source = Path::new(file_system.split(' ').nth(1)?);
        // `/dev/mapper` names are links to the device.
        source
            .starts_with("/dev")
            .then(|| source.canonicalize().unwrap_or_else(|_| source.to_owned()))
    }
}

#[cfg(target_os = "windows")]
mod imp {
    use std::mem::offset_of;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use std::path::Path;
    use windows_sys::Win32::Foundation::MAX_PATH;
    use windows_sys::Win32::Storage::FileSystem::{
        GetVolumeNameForVolumeMountPointW, GetVolumePathNameW,
    };
    use windows_sys::Win32::System::Ioctl::{
        PropertyStandardQuery, StorageDeviceSeekPenaltyProperty, DEVICE_SEEK_PENALTY_DESCRIPTOR,
        IOCTL_STORAGE_QUERY_PROPERTY, STORAGE_PROPERTY_QUERY,
    };
    use windows_sys::Win32::System::IO::DeviceIoControl;

    /// Asks the folder's volume whether seeking costs time,
    /// <https://learn.microsoft.com/en-us/windows/win32/api/winioctl/ns-winioctl-device_seek_penalty_descriptor>.
    pub(super) fn is_on_hard_drive(folder: &Path) -> Option<bool> {
        // No access to the volume's contents, which would need an
        // administrator, is requested.
        let volume = std::fs::OpenOptions::new()
            .access_mode(0)
            .open(volume_device(folder)?)
            .ok()?;
        let query = STORAGE_PROPERTY_QUERY {
            PropertyId: StorageDeviceSeekPenaltyProperty,
            QueryType: PropertyStandardQuery,
            AdditionalParameters: [0],
        };
        // Read as integers, as a driver may answer `IncursSeekPenalty` with
        // a value that is no `bool`.
        let mut answer = [0u32; size_of::<DEVICE_SEEK_PENALTY_DESCRIPTOR>().div_ceil(4)];
        let mut answered_bytes = 0;
        // SAFETY: the handle outlives the call, both buffers are valid for
        // the sizes given, and no overlapped operation is started.
        let answered = unsafe {
            DeviceIoControl(
                volume.as_raw_handle(),
                IOCTL_STORAGE_QUERY_PROPERTY,
                std::ptr::from_ref(&query).cast(),
                size_of_val(&query) as u32,
                answer.as_mut_ptr().cast(),
                size_of_val(&answer) as u32,
                &mut answered_bytes,
                std::ptr::null_mut(),
            )
        };
        let penalty = offset_of!(DEVICE_SEEK_PENALTY_DESCRIPTOR, IncursSeekPenalty);
        if answered == 0 || answered_bytes as usize <= penalty {
            return None;
        }
        Some(answer[penalty / 4].to_ne_bytes()[penalty % 4] != 0)
    }

    /// The device of the volume `folder` is on, `\\?\Volume{…}`. A network
    /// folder has none.
    fn volume_device(folder: &Path) -> Option<String> {
        let folder = std::path::absolute(folder).ok()?;
        let folder: Vec<u16> = folder.as_os_str().encode_wide().chain([0]).collect();
        // The mount point is at most the folder's path and a backslash.
        let mut mount_point = vec![0u16; folder.len().max(MAX_PATH as usize) + 1];
        // SAFETY: `folder` ends in NUL and `mount_point` has the length given.
        let found = unsafe {
            GetVolumePathNameW(
                folder.as_ptr(),
                mount_point.as_mut_ptr(),
                mount_point.len() as u32,
            )
        };
        if found == 0 {
            return None;
        }
        // "A reasonable size for the buffer to accommodate the largest
        // possible volume GUID path is 50 characters",
        // <https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-getvolumenameforvolumemountpointw>.
        let mut name = [0u16; 50];
        // SAFETY: the call before wrote a NUL-terminated path that ends in a
        // backslash, and `name` has the length given.
        let found = unsafe {
            GetVolumeNameForVolumeMountPointW(
                mount_point.as_ptr(),
                name.as_mut_ptr(),
                name.len() as u32,
            )
        };
        if found == 0 {
            return None;
        }
        let length = name.iter().position(|&unit| unit == 0)?;
        let name = String::from_utf16(&name[..length]).ok()?;
        // With its trailing backslash the name is the volume's root folder.
        Some(name.trim_end_matches('\\').to_owned())
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use objc2_core_foundation::{CFDictionary, CFRetained, CFString, CFType};
    use objc2_io_kit::{
        kIOMainPortDefault, kIORegistryIterateParents, kIORegistryIterateRecursively,
        kIOServicePlane, IOBSDNameMatching, IOObjectRelease, IORegistryEntrySearchCFProperty,
        IOServiceGetMatchingService,
    };
    use std::ffi::{CStr, CString};
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    /// Reads the medium type of the drive that holds the folder's volume,
    /// <https://developer.apple.com/documentation/iokit/iostoragedevicecharacteristics_h>
    /// (`kIOPropertyDeviceCharacteristicsKey`, `kIOPropertyMediumTypeKey` and
    /// `kIOPropertyMediumTypeRotationalKey`).
    pub(super) fn is_on_hard_drive(folder: &Path) -> Option<bool> {
        let device = volume_device(folder)?;
        let device = device.to_bytes_with_nul().strip_prefix(b"/dev/")?;
        let characteristics = CFString::from_static_str("Device Characteristics");
        // SAFETY: `device` ends in NUL. The call takes over the matching
        // dictionary; the service it returns is released below.
        let service = unsafe {
            let matching = IOBSDNameMatching(kIOMainPortDefault, 0, device.as_ptr().cast())?;
            IOServiceGetMatchingService(
                kIOMainPortDefault,
                Some(CFRetained::cast_unchecked::<CFDictionary>(matching)),
            )
        };
        if service == 0 {
            return None;
        }
        // The drive is an ancestor of the volume in the service plane.
        // SAFETY: `service` is valid until it is released, and the plane is
        // a NUL-terminated constant the call only reads.
        let characteristics = unsafe {
            IORegistryEntrySearchCFProperty(
                service,
                kIOServicePlane.as_ptr().cast_mut().cast(),
                Some(&characteristics),
                None,
                kIORegistryIterateRecursively | kIORegistryIterateParents,
            )
        };
        IOObjectRelease(service);
        let characteristics = characteristics?.downcast::<CFDictionary>().ok()?;
        // SAFETY: a registry property's dictionary has strings as keys and
        // Core Foundation objects as values.
        let characteristics = unsafe { characteristics.cast_unchecked::<CFString, CFType>() };
        let medium_type = characteristics.get(&CFString::from_static_str("Medium Type"))?;
        Some(medium_type.downcast_ref::<CFString>()?.to_string() == "Rotational")
    }

    /// The device the folder's volume is mounted from, such as
    /// `/dev/disk3s5`.
    fn volume_device(folder: &Path) -> Option<CString> {
        let folder = CString::new(folder.as_os_str().as_bytes()).ok()?;
        let mut volume = std::mem::MaybeUninit::<libc::statfs>::uninit();
        // SAFETY: `folder` ends in NUL and `volume` is a valid place for the
        // answer.
        if unsafe { libc::statfs(folder.as_ptr(), volume.as_mut_ptr()) } != 0 {
            return None;
        }
        // SAFETY: the call succeeded, so it filled `volume`, whose names end
        // in NUL.
        unsafe {
            let volume = volume.assume_init_ref();
            Some(CStr::from_ptr(volume.f_mntfromname.as_ptr()).to_owned())
        }
    }
}
