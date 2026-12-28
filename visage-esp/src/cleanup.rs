use std::{
    fmt, fs,
    path::{Path, PathBuf},
};

#[derive(Debug, Default, PartialEq, Eq)]
pub struct CleanupReport {
    pub removed: usize,
    pub missing: usize,
    pub failed: Vec<String>,
    pub scheduled_exe: Option<PathBuf>,
}

impl fmt::Display for CleanupReport {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.failed.is_empty() {
            write!(
                formatter,
                "Удалено: {}; отсутствовали файлы: {}",
                self.removed, self.missing
            )?;
        } else {
            write!(formatter, "Не удалось удалить: {}", self.failed.join("; "))?;
        }
        if self.scheduled_exe.is_some() {
            write!(formatter, "; EXE удалится после выхода")?;
        }
        Ok(())
    }
}

fn auxiliary_paths(executable: &Path) -> Result<Vec<PathBuf>, String> {
    let legacy = executable.parent().ok_or("EXE has no parent directory")?;
    let mut paths = vec![
        legacy.join("godplays.json"),
        legacy.join("godplays.json.tmp"),
        legacy.join("godplays-diagnostic.log"),
    ];
    if let Ok(storage) = crate::config::storage_directory() {
        paths.extend([
            storage.join("godplays.json"),
            storage.join("godplays.json.tmp"),
            storage.join("godplays-diagnostic.log"),
        ]);
    }
    Ok(paths)
}

/// Only owned configs and exports explicitly selected in this session are
/// eligible. No directory traversal, wildcard matching or other-user artifacts.
fn remove_auxiliary_files(paths: &[PathBuf]) -> CleanupReport {
    let mut report = CleanupReport::default();
    for path in paths {
        match path.file_name().and_then(|name| name.to_str()) {
            Some("godplays.json" | "godplays.json.tmp" | "godplays-diagnostic.log") => {}
            Some(_) if crate::history::is_confirmed_export(path) => {}
            _ => {
                report
                    .failed
                    .push(format!("неизвестный путь: {}", path.display()));
                continue;
            }
        }
        match fs::symlink_metadata(path) {
            Ok(metadata) if metadata.file_type().is_file() => match fs::remove_file(path) {
                Ok(()) => report.removed += 1,
                Err(error) => report.failed.push(format!("{}: {error}", path.display())),
            },
            Ok(_) => report
                .failed
                .push(format!("не обычный файл: {}", path.display())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => report.missing += 1,
            Err(error) => report.failed.push(format!("{}: {error}", path.display())),
        }
    }
    report
}

pub fn request_removal() -> Result<CleanupReport, String> {
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    let paths = auxiliary_paths(&executable)?;
    let exports = crate::config::take_session_exports();
    let paths: Vec<PathBuf> = paths
        .into_iter()
        .filter(|path| {
            path.file_name().and_then(|name| name.to_str()) != Some("godplays-diagnostic.log")
        })
        .chain(exports.iter().cloned())
        .collect();
    let mut report = remove_auxiliary_files(&paths);
    if report.failed.is_empty() {
        let history = crate::history::remove_current_user_traces(&paths);
        report.removed += history.removed;
        report.failed.extend(history.failed);
    }
    if !report.failed.is_empty() {
        for path in exports {
            crate::config::remember_export(&path);
        }
        return Err(report.to_string());
    }
    // First block shutdown so an unattended process cannot delete the client.
    crate::diagnostic(
        crate::diagnostic_path().as_deref(),
        "confirmed removal: client-owned files only; awaiting process exit",
    );
    schedule_self_delete(&executable)?;
    report.scheduled_exe = Some(executable);
    Ok(report)
}

/// PowerShell receives a UTF-16 command so non-ASCII paths are not mangled by
/// a temporary batch file's code page. It also leaves no helper script behind.
/// The diagnostic file is removed only after process exit, when no final log
/// entry can recreate it. Removal is attempted once; an occupied file is left
/// alone rather than making the helper loop indefinitely.
fn schedule_self_delete(executable: &Path) -> Result<(), String> {
    let diagnostics: Vec<PathBuf> = auxiliary_paths(executable)?
        .into_iter()
        .filter(|path| {
            path.file_name().and_then(|name| name.to_str()) == Some("godplays-diagnostic.log")
        })
        .collect();
    let command = self_delete_command(executable, &diagnostics, std::process::id());
    let utf16: Vec<u8> = command.encode_utf16().flat_map(u16::to_le_bytes).collect();
    std::process::Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-EncodedCommand",
        ])
        .arg(base64(&utf16))
        .spawn()
        .map_err(|error| format!("cleanup process: {error}"))?;
    Ok(())
}

fn self_delete_command(executable: &Path, diagnostics: &[PathBuf], pid: u32) -> String {
    let quoted = format!("'{}'", executable.to_string_lossy().replace('\'', "''"));
    let diagnostics = diagnostics
        .iter()
        .map(|path| format!("'{}'", path.to_string_lossy().replace('\'', "''")))
        .collect::<Vec<_>>()
        .join(",");
    format!(
        "$ProgressPreference='SilentlyContinue'; \
         $p={pid}; Wait-Process -Id $p -ErrorAction SilentlyContinue; \
         for($i=0;$i -lt 40;$i++){{try{{Remove-Item -LiteralPath {quoted} -Force \
         -ErrorAction Stop;break}}catch{{Start-Sleep -Milliseconds 250}}}}; \
         Remove-Item -LiteralPath @({diagnostics}) -Force -ErrorAction SilentlyContinue"
    )
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut output = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let value = u32::from(chunk[0]) << 16
            | u32::from(*chunk.get(1).unwrap_or(&0)) << 8
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for index in 0..4 {
            output.push(if index > chunk.len() {
                '='
            } else {
                ALPHABET[((value >> (18 - index * 6)) & 63) as usize] as char
            });
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removes_only_the_three_owned_names() {
        let root =
            std::env::temp_dir().join(format!("godplays-cleanup-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let config = root.join("godplays.json");
        let temporary = root.join("godplays.json.tmp");
        let log = root.join("godplays-diagnostic.log");
        let unrelated = root.join("other.exe");
        fs::write(&config, "config").unwrap();
        fs::write(&log, "log").unwrap();
        fs::write(&unrelated, "keep").unwrap();
        let report =
            remove_auxiliary_files(&[config.clone(), temporary, log.clone(), unrelated.clone()]);
        assert_eq!(report.removed, 2);
        assert_eq!(report.missing, 1);
        assert_eq!(report.failed.len(), 1);
        assert!(!config.exists() && !log.exists() && unrelated.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn cleanup_paths_include_storage_and_legacy_only() {
        let root = Path::new(r"C:\client");
        let paths = auxiliary_paths(&root.join("godplays.exe")).unwrap();
        assert!(paths.iter().all(|path| matches!(
            path.file_name().and_then(|name| name.to_str()),
            Some("godplays.json" | "godplays.json.tmp" | "godplays-diagnostic.log")
        )));
        assert!(paths.iter().any(|path| path.starts_with(root)));
        if let Ok(storage) = crate::config::storage_directory() {
            assert!(paths.iter().any(|path| path.starts_with(&storage)));
        }
        let diagnostics = paths
            .iter()
            .filter(|path| path.extension().and_then(|extension| extension.to_str()) == Some("log"))
            .cloned()
            .collect::<Vec<_>>();
        let command = self_delete_command(&root.join("godplays.exe"), &diagnostics, 1234);
        assert!(command.contains("Wait-Process -Id $p"));
        assert!(!command.contains("DeleteJournal") && !command.contains("vssadmin"));
    }

    #[test]
    fn powershell_command_encoding_is_valid() {
        assert_eq!(base64(b"Hello"), "SGVsbG8=");
        assert_eq!(base64(b"a"), "YQ==");
        assert_eq!(base64(b"ab"), "YWI=");
        assert_eq!(base64(b"abc"), "YWJj");
    }
}
