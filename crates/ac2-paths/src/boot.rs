//! Which boot of the host this is: state that only holds within one boot (links made in a
//! host's audio graph, gone at a reboot or a power cut) is stored with it and dropped when
//! read back in another.

/// A name of the host's current boot, the same for every process of one boot and different
/// after a reboot; `None` where the host cannot tell, and then nothing tied to a boot may
/// outlive the process. Linux: the kernel's boot id (a wall-clock step, as when a host
/// without a battery-backed clock first syncs, does not change it). macOS: the kernel's boot
/// time. Windows: the time now less the time since boot, to 10 s (the two reads are not
/// taken at once).
pub fn boot_id() -> Option<String> {
    imp::boot_id()
}

#[cfg(target_os = "linux")]
mod imp {
    pub(super) fn boot_id() -> Option<String> {
        let id = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
        let id = id.trim();
        (!id.is_empty()).then(|| id.to_owned())
    }
}

#[cfg(target_os = "macos")]
mod imp {
    #[allow(unsafe_code)]
    pub(super) fn boot_id() -> Option<String> {
        let mut tv = libc::timeval {
            tv_sec: 0,
            tv_usec: 0,
        };
        let mut len = std::mem::size_of::<libc::timeval>();
        // SAFETY: the name is a NUL-terminated literal; `tv` and `len` are valid for writes
        // and `len` holds the size of `tv`; no new value is set.
        let r = unsafe {
            libc::sysctlbyname(
                c"kern.boottime".as_ptr(),
                std::ptr::from_mut(&mut tv).cast(),
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        };
        (r == 0 && len == std::mem::size_of::<libc::timeval>() && tv.tv_sec > 0)
            .then(|| format!("{}.{:06}", tv.tv_sec, tv.tv_usec))
    }
}

#[cfg(windows)]
mod imp {
    use std::time::{SystemTime, UNIX_EPOCH};

    #[allow(unsafe_code)]
    pub(super) fn boot_id() -> Option<String> {
        // SAFETY: takes no arguments, reads a counter.
        let up_ms = unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() };
        let now_ms = u64::try_from(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .ok()?
                .as_millis(),
        )
        .ok()?;
        let boot_s = now_ms.checked_sub(up_ms)? / 1000;
        Some((boot_s / 10 * 10).to_string())
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
mod imp {
    pub(super) fn boot_id() -> Option<String> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_boot_is_named_alike_twice() {
        let a = boot_id();
        if cfg!(any(target_os = "linux", target_os = "macos", windows)) {
            assert!(a.is_some());
        }
        assert_eq!(a, boot_id());
    }
}
