//! Keep QuickSwitch's environment variables current, so programs it starts
//! see the PATH (and other variables) as they are now, not as they were when
//! QuickSwitch started.
//!
//! A program started with `ShellExecuteW` inherits QuickSwitch's own
//! environment. That is a copy taken at QuickSwitch's start (usually at
//! sign-in), so a tool installed later (one that adds itself to PATH) would be
//! missing from it. Before each launch, the environment is rebuilt from the
//! registry the way Windows builds it at sign-in (`CreateEnvironmentBlock`
//! without inheriting), and each variable is written into this process.
//! Variables that only exist in this process are left alone.

/// Split a Windows environment block (UTF-16 `NAME=value` strings, each
/// ending in NUL, the block ending in an empty string) into pairs.
///
/// Entries whose name starts with `=` (the per-drive current folders such as
/// `=C:=C:\`) and entries without `=` are skipped.
pub fn parse_block(block: &[u16]) -> Vec<(String, String)> {
    block
        .split(|&c| c == 0)
        .take_while(|entry| !entry.is_empty())
        .filter_map(|entry| {
            let text = String::from_utf16_lossy(entry);
            let (name, value) = text.split_once('=')?;
            if name.is_empty() {
                return None;
            }
            Some((name.to_string(), value.to_string()))
        })
        .collect()
}

/// Refresh this process's environment from the registry (system and user
/// variables, with `%VAR%` references expanded). Failures are ignored: the
/// launch then simply uses the environment as it was.
#[cfg(windows)]
pub fn refresh() {
    use std::ffi::c_void;
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{TOKEN_DUPLICATE, TOKEN_IMPERSONATE, TOKEN_QUERY};
    use windows::Win32::System::Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock};
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    let vars = unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_QUERY | TOKEN_DUPLICATE | TOKEN_IMPERSONATE,
            &mut token,
        )
        .is_err()
        {
            return;
        }
        let mut block: *mut c_void = std::ptr::null_mut();
        let made = CreateEnvironmentBlock(&mut block, Some(token), false);
        let _ = CloseHandle(token);
        if made.is_err() || block.is_null() {
            return;
        }
        // The block ends with two NULs in a row; find them to get its length.
        let start = block as *const u16;
        let mut len = 0usize;
        while !(*start.add(len) == 0 && *start.add(len + 1) == 0) {
            len += 1;
        }
        let vars = parse_block(std::slice::from_raw_parts(start, len + 2));
        let _ = DestroyEnvironmentBlock(block);
        vars
    };
    for (name, value) in vars {
        if std::env::var_os(&name).is_some_and(|v| v == *value) {
            continue;
        }
        // SAFETY: on Windows, std sets variables with SetEnvironmentVariableW,
        // which Windows serialises; nothing in QuickSwitch holds pointers into
        // the environment.
        unsafe { std::env::set_var(&name, &value) };
    }
}

#[cfg(test)]
mod tests {
    use super::parse_block;

    fn block(entries: &[&str]) -> Vec<u16> {
        let mut out = Vec::new();
        for e in entries {
            out.extend(e.encode_utf16());
            out.push(0);
        }
        out.push(0);
        out
    }

    #[test]
    fn parses_names_and_values() {
        let b = block(&["Path=C:\\Windows;C:\\Tools", "USERNAME=me", "EMPTY="]);
        assert_eq!(
            parse_block(&b),
            vec![
                ("Path".into(), "C:\\Windows;C:\\Tools".into()),
                ("USERNAME".into(), "me".into()),
                ("EMPTY".into(), String::new()),
            ]
        );
    }

    #[test]
    fn keeps_equals_signs_in_values() {
        let b = block(&["OPTS=a=b=c"]);
        assert_eq!(parse_block(&b), vec![("OPTS".into(), "a=b=c".into())]);
    }

    #[test]
    fn skips_drive_folders_and_malformed_entries() {
        let b = block(&["=C:=C:\\Users", "nonsense", "A=1"]);
        assert_eq!(parse_block(&b), vec![("A".into(), "1".into())]);
    }

    #[test]
    fn stops_at_the_end_of_the_block() {
        let mut b = block(&["A=1"]);
        b.extend("B=2".encode_utf16());
        b.push(0);
        assert_eq!(parse_block(&b), vec![("A".into(), "1".into())]);
    }

    #[test]
    fn empty_block() {
        assert!(parse_block(&[0, 0]).is_empty());
    }

    /// A stale PATH in this process is replaced by the one from the registry.
    #[cfg(windows)]
    #[test]
    fn refresh_replaces_a_stale_path() {
        unsafe { std::env::set_var("Path", r"C:\stale") };
        super::refresh();
        let path = std::env::var("Path").unwrap();
        assert_ne!(path, r"C:\stale");
        assert!(path.to_lowercase().contains(r"\windows"), "{path}");
    }
}
