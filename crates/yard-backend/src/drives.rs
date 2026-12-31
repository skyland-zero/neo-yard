//! Drives / filesystem roots for the directory browser (local machine and
//! remote hosts via `yard-agent`).

use yard_core::DriveEntry;

/// Enumerate the drives (`C:`, `D:`, …) of this machine on Windows, or the
/// single filesystem root `/` on POSIX hosts.
pub fn local_drives() -> Vec<DriveEntry> {
    #[cfg(target_os = "windows")]
    {
        windows::drives()
    }
    #[cfg(not(target_os = "windows"))]
    {
        vec![DriveEntry {
            name: "/".to_owned(),
            kind: "root".to_owned(),
            label: String::new(),
            ready: true,
        }]
    }
}

#[cfg(target_os = "windows")]
mod windows {
    use windows_sys::Win32::Storage::FileSystem::{
        GetDriveTypeW, GetLogicalDriveStringsW, GetVolumeInformationW,
    };
    use yard_core::DriveEntry;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn kind_name(code: u32) -> &'static str {
        match code {
            2 => "removable",
            3 => "fixed",
            4 => "network",
            5 => "cdrom",
            6 => "ram",
            _ => "unknown",
        }
    }

    pub fn drives() -> Vec<DriveEntry> {
        let mut out = Vec::new();
        // Up to 26 roots, each `X:\` plus its NUL terminator, plus the final NUL.
        let mut buf = vec![0u16; 512];
        let n = unsafe { GetLogicalDriveStringsW(buf.len() as u32, buf.as_mut_ptr()) } as usize;
        if n == 0 {
            return out;
        }
        let n = n.min(buf.len());
        for chunk in buf[..n].split(|&u| u == 0) {
            if chunk.is_empty() {
                continue;
            }
            let root = String::from_utf16_lossy(chunk);
            let root_w = wide(&root);
            let code = unsafe { GetDriveTypeW(root_w.as_ptr()) };
            let kind = kind_name(code);
            // Network shares are not queried for a label: a disconnected share
            // would stall the browser for seconds.
            let mut label = String::new();
            let ready = if kind == "network" {
                true
            } else {
                let mut label_buf = vec![0u16; 128];
                let mut fs_buf = vec![0u16; 64];
                let ok = unsafe {
                    GetVolumeInformationW(
                        root_w.as_ptr(),
                        label_buf.as_mut_ptr(),
                        label_buf.len() as u32,
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                        fs_buf.as_mut_ptr(),
                        fs_buf.len() as u32,
                    ) != 0
                };
                if ok {
                    let end = label_buf
                        .iter()
                        .position(|&u| u == 0)
                        .unwrap_or(label_buf.len());
                    label = String::from_utf16_lossy(&label_buf[..end]);
                }
                ok
            };
            out.push(DriveEntry {
                name: root.trim_end_matches('\\').to_owned(),
                kind: kind.to_owned(),
                label,
                ready,
            });
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_drives_lists_at_least_one_root() {
        let drives = local_drives();
        assert!(!drives.is_empty(), "expected at least one drive/root");
        #[cfg(target_os = "windows")]
        assert!(
            drives.iter().any(|d| d.name.len() == 2 && d.name.ends_with(':')),
            "expected a drive letter: {drives:?}"
        );
        #[cfg(not(target_os = "windows"))]
        assert_eq!(drives[0].name, "/");
    }
}
