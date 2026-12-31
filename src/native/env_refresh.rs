//! Refresh the inherited process `PATH` from the Windows registry at startup.
//!
//! A GUI app launched from a long-running `explorer.exe` inherits that
//! process's environment block, which can be stale: CLIs installed (or added to
//! `PATH`) afterwards — `pi`, `copilot`, `.cargo\bin`, … — are missing from
//! `PATH`, so every child we spawn (`herdr-core`, terminal shells, the Agent CLI
//! probe) fails to find them. Prepending the current registry `Machine` + `User`
//! `Path` once at startup makes children see what a freshly started shell sees.

/// Merge the registry `PATH` pieces (`Machine`, then `User`) in front of the
/// inherited process `PATH`, dropping empties and case-insensitive duplicates.
/// Returns `None` when neither registry piece is available.
fn merge_windows_path(
    machine: Option<&str>,
    user: Option<&str>,
    inherited: Option<&str>,
) -> Option<String> {
    if machine.is_none() && user.is_none() {
        return None;
    }
    let mut entries: Vec<String> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for raw in [machine, user, inherited].into_iter().flatten() {
        for entry in raw.split(';') {
            let entry = entry.trim().trim_matches('"');
            if entry.is_empty() {
                continue;
            }
            let key = entry.to_lowercase();
            if seen.iter().any(|s| s == &key) {
                continue;
            }
            seen.push(key);
            entries.push(entry.to_owned());
        }
    }
    Some(entries.join(";"))
}

/// Prepend the current registry `PATH` (`Machine`, then `User`) to the process
/// `PATH`, keeping inherited entries as a fallback. No-op on non-Windows or
/// when neither registry value can be read.
pub fn refresh_path_from_registry() {
    #[cfg(target_os = "windows")]
    windows_impl::refresh();
}

#[cfg(target_os = "windows")]
mod windows_impl {
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Environment::SetEnvironmentVariableW;
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ,
        RegGetValueW,
    };

    use super::merge_windows_path;

    const MACHINE_ENV_KEY: &str = "SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Environment";
    const USER_ENV_KEY: &str = "Environment";

    fn wide(value: &str) -> Vec<u16> {
        value.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// Read `Path` (`REG_SZ` / `REG_EXPAND_SZ`, expanded) from `hkey\subkey`.
    fn read_path(hkey: HKEY, subkey: &str) -> Option<String> {
        let subkey_w = wide(subkey);
        let value_w = wide("Path");
        let flags = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ;
        // The Win32 per-variable limit for a user-editable PATH is 32767 chars.
        let mut buf = vec![0u16; 32768];
        let mut size = (buf.len() * 2) as u32;
        let mut ty = 0u32;
        let status = unsafe {
            RegGetValueW(
                hkey,
                subkey_w.as_ptr(),
                value_w.as_ptr(),
                flags,
                &mut ty,
                buf.as_mut_ptr().cast(),
                &mut size,
            )
        };
        if status != ERROR_SUCCESS {
            return None;
        }
        let len = (size as usize / 2).min(buf.len());
        buf.truncate(len);
        while buf.last() == Some(&0) {
            buf.pop();
        }
        Some(String::from_utf16_lossy(&buf))
    }

    pub fn refresh() {
        let machine = read_path(HKEY_LOCAL_MACHINE, MACHINE_ENV_KEY);
        let user = read_path(HKEY_CURRENT_USER, USER_ENV_KEY);
        let inherited = std::env::var_os("PATH").map(|p| p.to_string_lossy().into_owned());
        let Some(merged) =
            merge_windows_path(machine.as_deref(), user.as_deref(), inherited.as_deref())
        else {
            return;
        };
        let name_w = wide("PATH");
        let value_w = wide(&merged);
        unsafe {
            SetEnvironmentVariableW(name_w.as_ptr(), value_w.as_ptr());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::merge_windows_path;

    #[test]
    fn registry_entries_come_first_and_inherited_entries_are_kept() {
        let merged = merge_windows_path(
            Some(r"C:\Windows\system32;C:\Program Files\Common"),
            Some(r"C:\Users\me\.pi\agent\bin;%SHOULD_NOT_APPEAR%"),
            Some(r"C:\Windows\system32;C:\extra\bin"),
        )
        .expect("merged path");
        let parts: Vec<&str> = merged.split(';').collect();
        assert_eq!(
            parts,
            vec![
                r"C:\Windows\system32",
                r"C:\Program Files\Common",
                r"C:\Users\me\.pi\agent\bin",
                r"%SHOULD_NOT_APPEAR%",
                r"C:\extra\bin",
            ],
            "machine, then user, then the non-duplicate inherited entries"
        );
    }

    #[test]
    fn deduplicates_case_insensitively_and_strips_quotes_and_blanks() {
        let merged = merge_windows_path(
            Some(r#"C:\Tools;"C:\Program Files\Pi";;"#),
            Some(r"c:\tools;C:\User\bin"),
            Some(r#"C:\USER\BIN ; C:\Late"#),
        )
        .expect("merged path");
        assert_eq!(
            merged,
            r"C:\Tools;C:\Program Files\Pi;C:\User\bin;C:\Late"
        );
    }

    #[test]
    fn missing_registry_paths_leave_the_inherited_value_alone() {
        assert_eq!(merge_windows_path(None, None, Some(r"C:\x")), None);
        assert_eq!(
            merge_windows_path(None, Some(r"C:\User\bin"), None).as_deref(),
            Some(r"C:\User\bin")
        );
    }
}
