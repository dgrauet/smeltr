//! Machine facts read once at session start: installed memory, chip name and
//! the performance/efficiency core split. A viewer needs them to draw a
//! session's memory to scale.

use smeltr_core::session::MachineInfo;

/// Machine facts of this host, or `None` where they cannot be read (not
/// macOS, or `hw.memsize` unavailable). The chip name and core counts are
/// each optional: a missing one never hides the memory size.
pub fn machine_info() -> Option<MachineInfo> {
    #[cfg(target_os = "macos")]
    {
        let ram_bytes = sys::read_u64(c"hw.memsize")?;
        let cores = |name| sys::read_u64(name).and_then(|n| u8::try_from(n).ok());
        Some(MachineInfo {
            ram_bytes,
            chip: sys::read_string(c"machdep.cpu.brand_string").filter(|s| !s.is_empty()),
            p_cores: cores(c"hw.perflevel0.logicalcpu"),
            e_cores: cores(c"hw.perflevel1.logicalcpu"),
        })
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

/// An integer sysctl, for the sibling modules of this crate.
#[cfg(target_os = "macos")]
pub(crate) fn read_sysctl_u64(name: &std::ffi::CStr) -> Option<u64> {
    sys::read_u64(name)
}

#[cfg(target_os = "macos")]
mod sys {
    use std::ffi::CStr;

    /// An integer sysctl. The kernel reports 4-byte and 8-byte integers
    /// through the same call; both are accepted.
    pub(super) fn read_u64(name: &CStr) -> Option<u64> {
        let mut buf = [0u8; 8];
        let mut size = buf.len();
        // SAFETY: `buf` is 8 writable bytes and `size` says so; the kernel
        // writes at most `size` bytes and updates it to the length written.
        let rc = unsafe {
            libc::sysctlbyname(
                name.as_ptr(),
                buf.as_mut_ptr().cast(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if rc != 0 {
            return None;
        }
        match size {
            8 => Some(u64::from_ne_bytes(buf)),
            4 => Some(u64::from(u32::from_ne_bytes([
                buf[0], buf[1], buf[2], buf[3],
            ]))),
            _ => None,
        }
    }

    /// A string sysctl, without its trailing NUL.
    pub(super) fn read_string(name: &CStr) -> Option<String> {
        let mut buf = [0u8; 256];
        let mut size = buf.len();
        // SAFETY: as in `read_u64`; a value longer than the buffer makes
        // the call fail with ENOMEM, which is reported as `None`.
        let rc = unsafe {
            libc::sysctlbyname(
                name.as_ptr(),
                buf.as_mut_ptr().cast(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if rc != 0 {
            return None;
        }
        let bytes = &buf[..size.min(buf.len())];
        let end = bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len());
        Some(String::from_utf8_lossy(&bytes[..end]).trim().to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn machine_info_reports_this_host() {
        let m = machine_info().expect("sysctl works on macOS");
        assert!(m.ram_bytes >= 4 * 1024 * 1024 * 1024);
        assert!(m.ram_bytes.is_multiple_of(1024 * 1024 * 1024));
        assert!(m.chip.as_deref().is_some_and(|c| !c.is_empty()));
        assert!(m.p_cores.unwrap_or(0) >= 1);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn an_unknown_sysctl_name_reads_as_none() {
        assert_eq!(sys::read_u64(c"hw.smeltr_no_such_key"), None);
        assert_eq!(sys::read_string(c"hw.smeltr_no_such_key"), None);
    }
}
