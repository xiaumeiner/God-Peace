//! Opt-in, current-user history removal for paths explicitly owned by the client.
//!
//! This module never clears an MRU, deletes a registry tree, or changes an
//! unrecognised value. Only an explicit value name or a fully decoded ShellBag
//! directory chain matching an owned path is eligible.
use std::{
    io,
    path::{Path, PathBuf},
};
use windows_sys::{
    core::PWSTR,
    Win32::{
        Foundation::{
            CloseHandle, LocalFree, ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_ITEMS,
            ERROR_PATH_NOT_FOUND, ERROR_SUCCESS, HANDLE,
        },
        Security::{
            Authorization::ConvertSidToStringSidW, GetTokenInformation, TokenUser, TOKEN_QUERY,
        },
        System::{
            Registry::{
                RegCloseKey, RegDeleteValueW, RegEnumKeyExW, RegEnumValueW, RegOpenKeyExW,
                RegQueryInfoKeyW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE,
                KEY_READ, KEY_SET_VALUE, REG_BINARY,
            },
            Threading::{GetCurrentProcess, OpenProcessToken},
        },
    },
};

#[derive(Default)]
pub struct HistoryReport {
    pub removed: usize,
    pub failed: Vec<String>,
}

struct Traces {
    files: Vec<Vec<u16>>,
    folders: Vec<String>,
}

impl Traces {
    fn new(executable: &Path, owned: &[PathBuf]) -> Option<Self> {
        let mut files = Vec::new();
        let mut folders = Vec::new();
        for path in std::iter::once(executable).chain(owned.iter().map(PathBuf::as_path)) {
            files.push(normalized_wide(path));
            if let Some(parent) = path.parent() {
                let folder = normalized_text(parent);
                if !folders.contains(&folder) {
                    folders.push(folder);
                }
            }
        }
        (!files.is_empty() && !folders.is_empty()).then_some(Self { files, folders })
    }

    fn owns_path(&self, candidate: &str) -> bool {
        let candidate = normalized_wide(Path::new(candidate));
        self.files.contains(&candidate)
    }

    fn owns_registry_name(&self, text: &str) -> bool {
        let text = text.trim_matches(|character| character == '"' || character == ' ');
        let Some(index) = text.find(":\\").or_else(|| text.find(":/")) else {
            return false;
        };
        if text[..index].contains('{') || text[..index].contains('}') {
            return false;
        }
        drive_paths(text).take(1).any(|path| self.owns_path(path))
    }

    fn owns_shell_items(&self, data: &[u8]) -> bool {
        shell_item_paths(data).is_some_and(|paths| {
            paths.iter().any(|path| {
                let path = normalized_text(Path::new(path));
                self.folders.contains(&path)
            })
        })
    }

    fn owns_dialog_data(&self, data: &[u8]) -> bool {
        shell_item_paths(data).is_some_and(|paths| paths.iter().any(|path| self.owns_path(path)))
            || utf16_nul_strings(data)
                .is_some_and(|texts| texts.iter().any(|text| self.owns_registry_name(text)))
    }
}

pub fn is_confirmed_export(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
        && crate::config::is_session_export(path)
}

/// Called only by the second removal confirmation. Tests use only the pure
/// decoders below; they never enumerate or mutate the operator's registry.
pub fn remove_current_user_traces(owned: &[PathBuf]) -> HistoryReport {
    let Ok(executable) = std::env::current_exe() else {
        return HistoryReport {
            failed: vec!["история: неизвестен путь EXE".into()],
            ..HistoryReport::default()
        };
    };
    let Some(traces) = Traces::new(&executable, owned) else {
        return HistoryReport::default();
    };
    let mut report = HistoryReport::default();
    for (hive, key, encoded_name) in [
        (
            HKEY_CURRENT_USER,
            r"Software\Microsoft\Windows\CurrentVersion\Explorer\UserAssist",
            true,
        ),
        (
            HKEY_CURRENT_USER,
            r"Software\Classes\Local Settings\Software\Microsoft\Windows\Shell\MuiCache",
            false,
        ),
        (
            HKEY_CURRENT_USER,
            r"Software\Microsoft\Windows\ShellNoRoam\MUICache",
            false,
        ),
    ] {
        clean_tree(
            hive,
            key,
            encoded_name,
            &traces,
            ValueKind::FullPath,
            0,
            &mut report,
        );
    }
    match current_user_sid() {
        Ok(sid) => {
            for root in [
                r"SYSTEM\CurrentControlSet\Services\bam\State\UserSettings",
                r"SYSTEM\CurrentControlSet\Services\bam\UserSettings",
                r"SYSTEM\CurrentControlSet\Services\dam\State\UserSettings",
                r"SYSTEM\CurrentControlSet\Services\dam\UserSettings",
            ] {
                clean_key(
                    HKEY_LOCAL_MACHINE,
                    &format!(r"{root}\{sid}"),
                    false,
                    &traces,
                    ValueKind::FullPath,
                    &mut report,
                );
            }
        }
        Err(error) => report.failed.push(format!("BAM/DAM SID: {error}")),
    }
    let mut dialog_keys = vec![
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\ComDlg32\LastVisitedPidlMRU"
            .to_owned(),
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\ComDlg32\OpenSavePidlMRU\godplays.exe"
            .to_owned(),
    ];
    dialog_keys.extend(owned.iter().filter_map(|path| {
        let extension = path.extension()?.to_string_lossy();
        (extension.len() <= 16
            && extension
                .chars()
                .all(|character| character.is_ascii_alphanumeric()))
        .then(|| {
            format!(
                r"Software\Microsoft\Windows\CurrentVersion\Explorer\ComDlg32\OpenSavePidlMRU\{}",
                extension.to_ascii_lowercase()
            )
        })
    }));
    for key in dialog_keys {
        clean_key(
            HKEY_CURRENT_USER,
            &key,
            false,
            &traces,
            ValueKind::DialogData,
            &mut report,
        );
    }
    for root in [
        r"Software\Classes\Local Settings\Software\Microsoft\Windows\Shell\BagMRU",
        r"Software\Classes\Local Settings\Software\Microsoft\Windows\Shell\Bags",
        r"Software\Microsoft\Windows\ShellNoRoam\BagMRU",
        r"Software\Microsoft\Windows\ShellNoRoam\Bags",
    ] {
        clean_tree(
            HKEY_CURRENT_USER,
            root,
            false,
            &traces,
            ValueKind::ShellItems,
            0,
            &mut report,
        );
    }
    report
}

#[derive(Clone, Copy)]
enum ValueKind {
    FullPath,
    ShellItems,
    DialogData,
}

fn clean_tree(
    hive: HKEY,
    path: &str,
    encoded_name: bool,
    traces: &Traces,
    kind: ValueKind,
    depth: usize,
    report: &mut HistoryReport,
) {
    if depth > 64 {
        report
            .failed
            .push(format!("{path}: слишком глубокое дерево"));
        return;
    }
    match RegistryKey::open(hive, path) {
        Ok(key) => {
            clean_values(&key, path, encoded_name, traces, kind, report);
            match key.subkeys() {
                Ok(children) => {
                    for child in children {
                        clean_tree(
                            hive,
                            &format!(r"{path}\{child}"),
                            encoded_name,
                            traces,
                            kind,
                            depth + 1,
                            report,
                        );
                    }
                }
                Err(error) => report.failed.push(format!("{path}: {error}")),
            }
        }
        Err(error) if is_missing_registry(&error) => {}
        Err(error) => report.failed.push(format!("{path}: {error}")),
    }
}

fn clean_key(
    hive: HKEY,
    path: &str,
    encoded_name: bool,
    traces: &Traces,
    kind: ValueKind,
    report: &mut HistoryReport,
) {
    match RegistryKey::open(hive, path) {
        Ok(key) => clean_values(&key, path, encoded_name, traces, kind, report),
        Err(error) if is_missing_registry(&error) => {}
        Err(error) => report.failed.push(format!("{path}: {error}")),
    }
}

fn delete_allowed(expected_kind: u32, current_kind: u32, expected: &[u8], current: &[u8]) -> bool {
    expected_kind == current_kind && expected == current
}

fn clean_values(
    key: &RegistryKey,
    path: &str,
    encoded_name: bool,
    traces: &Traces,
    kind: ValueKind,
    report: &mut HistoryReport,
) {
    let values = match key.values() {
        Ok(values) => values,
        Err(error) => {
            report.failed.push(format!("{path}: {error}"));
            return;
        }
    };
    for (name, value_kind, data) in values {
        let name_text = if encoded_name {
            rot13(&String::from_utf16_lossy(trim_nul(&name)))
        } else {
            String::from_utf16_lossy(trim_nul(&name))
        };
        let text_matches = traces.owns_registry_name(&name_text);
        let shell_matches = matches!(kind, ValueKind::ShellItems)
            && value_kind == REG_BINARY
            && traces.owns_shell_items(&data);
        let dialog_matches = matches!(kind, ValueKind::DialogData)
            && value_kind == REG_BINARY
            && traces.owns_dialog_data(&data);
        if !(text_matches || shell_matches || dialog_matches) {
            continue;
        }
        if name.is_empty() {
            report.failed.push(format!(
                "{path}: пустое имя совпавшего значения; не удалено"
            ));
            continue;
        }
        match key.delete_unchanged(&name, value_kind, &data) {
            Ok(()) => report.removed += 1,
            Err(error) => report.failed.push(format!("{path}: {error}")),
        }
    }
}

#[derive(Clone, Copy)]
struct KeyLimits {
    subkeys: u32,
    value_name: u32,
    value_data: u32,
}

type RegistryValue = (Vec<u16>, u32, Vec<u8>);

struct RegistryKey(HKEY);

impl RegistryKey {
    fn open(hive: HKEY, path: &str) -> io::Result<Self> {
        let path = wide(path);
        let mut key = std::ptr::null_mut();
        let status =
            unsafe { RegOpenKeyExW(hive, path.as_ptr(), 0, KEY_READ | KEY_SET_VALUE, &mut key) };
        if status == ERROR_SUCCESS {
            Ok(Self(key))
        } else {
            Err(registry_error(status))
        }
    }

    fn subkeys(&self) -> io::Result<Vec<String>> {
        let max_length = self.limits()?.subkeys;
        let mut result = Vec::new();
        for index in 0.. {
            let mut name = vec![0_u16; max_length as usize + 1];
            let mut length = name.len() as u32;
            let status = unsafe {
                RegEnumKeyExW(
                    self.0,
                    index,
                    name.as_mut_ptr(),
                    &mut length,
                    std::ptr::null(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            };
            match status {
                ERROR_SUCCESS => result.push(String::from_utf16_lossy(&name[..length as usize])),
                ERROR_NO_MORE_ITEMS => return Ok(result),
                _ => return Err(registry_error(status)),
            }
        }
        unreachable!()
    }

    fn values(&self) -> io::Result<Vec<RegistryValue>> {
        let limits = self.limits()?;
        let max_name = limits.value_name;
        let max_data = limits.value_data;
        let mut result = Vec::new();
        for index in 0.. {
            let mut name = vec![0_u16; max_name as usize + 1];
            let mut data = vec![0_u8; max_data.max(1) as usize];
            let (mut name_length, mut data_length, mut kind) =
                (name.len() as u32, data.len() as u32, 0);
            let status = unsafe {
                RegEnumValueW(
                    self.0,
                    index,
                    name.as_mut_ptr(),
                    &mut name_length,
                    std::ptr::null(),
                    &mut kind,
                    data.as_mut_ptr(),
                    &mut data_length,
                )
            };
            match status {
                ERROR_SUCCESS => {
                    name.truncate(name_length as usize);
                    data.truncate(data_length as usize);
                    result.push((name, kind, data));
                }
                ERROR_NO_MORE_ITEMS => return Ok(result),
                _ => return Err(registry_error(status)),
            }
        }
        unreachable!()
    }

    fn limits(&self) -> io::Result<KeyLimits> {
        let (mut subkey_count, mut subkey_name, mut value_name, mut value_data) = (0, 0, 0, 0);
        let status = unsafe {
            RegQueryInfoKeyW(
                self.0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
                &mut subkey_count,
                &mut subkey_name,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut value_name,
                &mut value_data,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if status == ERROR_SUCCESS {
            Ok(KeyLimits {
                subkeys: subkey_name,
                value_name,
                value_data,
            })
        } else {
            Err(registry_error(status))
        }
    }

    fn delete_unchanged(
        &self,
        name: &[u16],
        expected_kind: u32,
        expected: &[u8],
    ) -> io::Result<()> {
        let name = nul_terminated(name);
        let (mut kind, mut length) = (0, 0);
        let status = unsafe {
            RegQueryValueExW(
                self.0,
                name.as_ptr(),
                std::ptr::null(),
                &mut kind,
                std::ptr::null_mut(),
                &mut length,
            )
        };
        if status != ERROR_SUCCESS {
            return Err(registry_error(status));
        }
        let mut data = vec![0_u8; length.max(1) as usize];
        let status = unsafe {
            RegQueryValueExW(
                self.0,
                name.as_ptr(),
                std::ptr::null(),
                &mut kind,
                data.as_mut_ptr(),
                &mut length,
            )
        };
        if status != ERROR_SUCCESS {
            return Err(registry_error(status));
        }
        data.truncate(length as usize);
        if !delete_allowed(expected_kind, kind, expected, &data) {
            return Err(io::Error::other("значение изменилось; не удалено"));
        }
        let status = unsafe { RegDeleteValueW(self.0, name.as_ptr()) };
        if status == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(registry_error(status))
        }
    }
}

impl Drop for RegistryKey {
    fn drop(&mut self) {
        unsafe { RegCloseKey(self.0) };
    }
}

/// Every returned path requires a drive and a complete sequence of file items.
/// A desktop prefix is accepted only for drive-rooted PIDLs. The caller still
/// rejects UNC, virtual-shell paths and any partial/truncated item list.
fn shell_item_paths(data: &[u8]) -> Option<Vec<String>> {
    if data.len() < 4 || data.len() > 64 * 1024 {
        return None;
    }
    let mut offset = 0;
    let mut components: Vec<String> = Vec::new();
    while offset + 2 <= data.len() {
        if data[offset] == 0 && data[offset + 1] == 0 {
            offset += 2;
            if offset != data.len() {
                return None;
            }
            let mut paths = Vec::new();
            for start in 0..components.len() {
                let mut path = components[start].clone();
                if !is_drive(&path) {
                    continue;
                }
                if !path.ends_with('\\') {
                    path.push('\\');
                }
                path.push_str(&components[start + 1..].join("\\"));
                paths.push(path);
            }
            return (!paths.is_empty()).then_some(paths);
        }
        let size = read_u16(data, offset)? as usize;
        if size < 3 || offset.checked_add(size)? > data.len() {
            return None;
        }
        let item = &data[offset..offset + size];
        let class = item[2];
        if class & 0xF0 == 0x20 {
            let text = c_string(item.get(3..)?)?;
            if !is_drive(&text) {
                return None;
            }
            components.push(text.trim_end_matches('\\').to_owned());
        } else if class & 0x70 == 0x30 {
            let name = file_entry_name(item).or_else(|| c_string(item.get(0x12..)?))?;
            if name.is_empty() || name.contains(['\\', '/', ':', '\0']) {
                return None;
            }
            components.push(name);
        }
        offset += size;
    }
    None
}

fn file_entry_name(item: &[u8]) -> Option<String> {
    for signature in 2..item.len().saturating_sub(18) {
        if item.get(signature) != Some(&0xEF) || item.get(signature + 1) != Some(&0xBE) {
            continue;
        }
        if signature + 18 > item.len() {
            continue;
        }
        let version = u32::from_le_bytes(item.get(signature + 4..signature + 8)?.try_into().ok()?);
        let name_offset =
            u32::from_le_bytes(item.get(signature + 12..signature + 16)?.try_into().ok()?) as usize;
        let name_size = read_u16(item, signature + 16)? as usize;
        if !(3..=9).contains(&version) || name_offset < 16 {
            continue;
        }
        let start = signature.checked_add(name_offset)?;
        if start >= item.len() {
            continue;
        }
        let available = item.len() - start;
        let bytes = if name_size >= 2 {
            if name_size > available || name_size % 2 != 0 {
                continue;
            }
            &item[start..start + name_size - 2]
        } else {
            let length = item[start..]
                .chunks_exact(2)
                .position(|pair| pair == [0, 0])?
                * 2;
            &item[start..start + length]
        };
        let text: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        let text = String::from_utf16(&text).ok()?;
        if !text.is_empty() && !text.contains(['\\', '/', ':', '\0']) {
            return Some(text);
        }
    }
    None
}

fn utf16_nul_strings(data: &[u8]) -> Option<Vec<String>> {
    if data.is_empty() || data.len() > 64 * 1024 || data.len() % 2 != 0 {
        return None;
    }
    let mut texts = Vec::new();
    let mut current = Vec::new();
    for pair in data.chunks_exact(2) {
        let character = u16::from_le_bytes([pair[0], pair[1]]);
        if character == 0 {
            if !current.is_empty() {
                texts.push(String::from_utf16(&current).ok()?);
                current.clear();
            }
        } else {
            current.push(character);
        }
    }
    if !current.is_empty() {
        texts.push(String::from_utf16(&current).ok()?);
    }
    (!texts.is_empty()).then_some(texts)
}

fn drive_paths(text: &str) -> impl Iterator<Item = &str> {
    let indices: Vec<usize> = text
        .char_indices()
        .filter_map(|(index, character)| character.is_ascii_alphabetic().then_some(index))
        .filter(|index| {
            let suffix = &text[*index + 1..];
            suffix.starts_with(":\\") || suffix.starts_with(":/")
        })
        .collect();
    indices.into_iter().map(|index| &text[index..])
}

fn is_drive(text: &str) -> bool {
    let text = text.trim_end_matches('\\');
    text.len() == 2
        && text.starts_with(|character: char| character.is_ascii_alphabetic())
        && text.ends_with(':')
}

fn normalized_text(path: &Path) -> String {
    let text = path.to_string_lossy().replace('/', "\\");
    text.trim_end_matches('\\').to_lowercase()
}

fn normalized_wide(path: &Path) -> Vec<u16> {
    wide(&normalized_text(path))
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

fn trim_nul(text: &[u16]) -> &[u16] {
    &text[..text
        .iter()
        .position(|character| *character == 0)
        .unwrap_or(text.len())]
}

fn nul_terminated(text: &[u16]) -> Vec<u16> {
    trim_nul(text).iter().copied().chain(Some(0)).collect()
}

fn c_string(data: &[u8]) -> Option<String> {
    let length = data.iter().position(|byte| *byte == 0)?;
    (length > 0).then(|| String::from_utf8_lossy(&data[..length]).into_owned())
}

fn read_u16(data: &[u8], offset: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        data.get(offset..offset + 2)?.try_into().ok()?,
    ))
}

fn rot13(text: &str) -> String {
    text.chars()
        .map(|character| match character {
            'a'..='m' | 'A'..='M' => char::from_u32(character as u32 + 13).unwrap(),
            'n'..='z' | 'N'..='Z' => char::from_u32(character as u32 - 13).unwrap(),
            _ => character,
        })
        .collect()
}

fn registry_error(status: u32) -> io::Error {
    io::Error::from_raw_os_error(status as i32)
}

fn is_missing_registry(error: &io::Error) -> bool {
    matches!(
        error.raw_os_error(),
        Some(status) if status == ERROR_FILE_NOT_FOUND as i32 || status == ERROR_PATH_NOT_FOUND as i32
    )
}

fn current_user_sid() -> Result<String, String> {
    let mut token: HANDLE = std::ptr::null_mut();
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(io::Error::last_os_error().to_string());
    }
    struct Token(HANDLE);
    impl Drop for Token {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.0) };
        }
    }
    let token = Token(token);
    let mut length = 0;
    unsafe {
        GetTokenInformation(token.0, TokenUser, std::ptr::null_mut(), 0, &mut length);
    }
    if length == 0 {
        return Err("пустой TOKEN_USER".into());
    }
    let mut buffer = vec![0_u8; length as usize];
    if unsafe {
        GetTokenInformation(
            token.0,
            TokenUser,
            buffer.as_mut_ptr().cast(),
            length,
            &mut length,
        )
    } == 0
    {
        return Err(io::Error::last_os_error().to_string());
    }
    let sid = unsafe {
        (*buffer
            .as_ptr()
            .cast::<windows_sys::Win32::Security::TOKEN_USER>())
        .User
        .Sid
    };
    let mut text: PWSTR = std::ptr::null_mut();
    if unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 {
        return Err(io::Error::last_os_error().to_string());
    }
    let length = (0..256).position(|index| unsafe { *text.add(index) } == 0);
    let result = length.map(|length| {
        String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, length) })
    });
    unsafe { LocalFree(text.cast()) };
    result.ok_or_else(|| "SID слишком длинный".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn traces() -> Traces {
        Traces::new(
            Path::new(r"C:\Client\godplays.exe"),
            &[PathBuf::from(r"C:\Client\godplays.json")],
        )
        .unwrap()
    }

    fn shell_item(class: u8, name: &str) -> Vec<u8> {
        let mut item = if class & 0xF0 == 0x20 {
            vec![0_u8; 3]
        } else {
            vec![0_u8; 0x12]
        };
        item[2] = class;
        item.extend(name.as_bytes());
        item.push(0);
        let length = item.len() as u16;
        item[..2].copy_from_slice(&length.to_le_bytes());
        item
    }

    fn long_shell_item(name: &str) -> Vec<u8> {
        // Exact file-entry layout consumed by `file_entry_name`: version at
        // signature + 4, relative name offset at +12, UTF-16 byte size at +16.
        let mut item = vec![0_u8; 0x12];
        item[2] = 0x31;
        let signature = 0x12;
        let name_offset = 18_u32;
        let name: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
        let name_size = (name.len() as u16 * 2).to_le_bytes();
        item.extend([0xEF, 0xBE]);
        item.extend([0, 0]);
        item.extend(9_u32.to_le_bytes());
        item.extend([0; 4]);
        item.extend(name_offset.to_le_bytes());
        item.extend(name_size);
        item.extend(name.iter().flat_map(|character| character.to_le_bytes()));
        let length = item.len() as u16;
        item[..2].copy_from_slice(&length.to_le_bytes());
        assert_eq!(
            signature + usize::try_from(name_offset).unwrap(),
            item.len() - name.len() * 2
        );
        item
    }

    #[test]
    fn user_assist_matches_only_the_exact_decoded_executable() {
        let traces = traces();
        let encoded = wide(&rot13(r"HRZR_EHACNGU:C:\Client\godplays.exe"));
        let decoded = rot13(&String::from_utf16_lossy(trim_nul(&encoded)));
        assert!(traces.owns_registry_name(&decoded));
        assert!(!traces.owns_registry_name(r"::{GUID}\C:\Client\godplays.exe"));
        assert!(!traces.owns_registry_name(&rot13(r"HRZR_EHACNGU:C:\Client\other.exe")));
        assert!(!traces.owns_registry_name(r"C:\Client\godplays.exe.helper"));
    }

    #[test]
    fn dialog_data_matches_full_path_not_similar_names() {
        let traces = traces();
        let data: Vec<u8> = [r"C:\Client\godplays.exe", r"C:\Client\godplays.json"]
            .iter()
            .flat_map(|text| text.encode_utf16().chain(Some(0)))
            .flat_map(u16::to_le_bytes)
            .collect();
        let names: Vec<String> = data
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect::<Vec<_>>()
            .split(|character| *character == 0)
            .map(String::from_utf16_lossy)
            .collect();
        assert!(names.iter().any(|text| traces.owns_registry_name(text)));
        assert!(!traces.owns_registry_name(r"C:\Other\godplays.exe"));
    }

    #[test]
    fn shell_items_require_a_complete_owned_folder_chain() {
        let traces = traces();
        let mut data = shell_item(0x2F, r"C:\");
        data.extend(shell_item(0x31, "Client"));
        data.extend([0, 0]);
        assert!(traces.owns_shell_items(&data));
        let mut other = shell_item(0x2F, r"C:\");
        other.extend(shell_item(0x31, "Other"));
        other.extend(shell_item(0x31, "Client"));
        other.extend([0, 0]);
        assert!(!traces.owns_shell_items(&other));
        assert!(!traces.owns_shell_items(&shell_item(0x31, "Client")));
    }

    #[test]
    fn shell_items_use_utf16_long_names_and_reject_truncation() {
        let traces = Traces::new(
            Path::new(r"C:\Папка\godplays.exe"),
            &[PathBuf::from(r"C:\Папка\godplays.json")],
        )
        .unwrap();
        let mut data = shell_item(0x2F, r"C:\");
        let item = long_shell_item("Папка");
        assert_eq!(file_entry_name(&item), Some("Папка".to_owned()));
        data.extend(item);
        data.extend([0, 0]);
        assert!(traces.owns_shell_items(&data));
        data.pop();
        assert!(!traces.owns_shell_items(&data));
    }

    #[test]
    fn unchanged_value_policy_requires_type_and_all_bytes() {
        let observed = [0xEF, 0xBE, 0x01, 0x02];
        assert!(delete_allowed(REG_BINARY, REG_BINARY, &observed, &observed));
        assert!(!delete_allowed(REG_BINARY, 1, &observed, &observed));
        assert!(!delete_allowed(REG_BINARY, REG_BINARY, &observed, &[0]));
    }

    #[test]
    fn registry_open_errors_keep_missing_and_denied_distinct() {
        let missing = io::Error::from_raw_os_error(ERROR_FILE_NOT_FOUND as i32);
        let missing_path = io::Error::from_raw_os_error(ERROR_PATH_NOT_FOUND as i32);
        let denied = io::Error::from_raw_os_error(5);
        assert!(is_missing_registry(&missing));
        assert!(is_missing_registry(&missing_path));
        assert!(!is_missing_registry(&denied));
    }

    #[test]
    fn shell_item_parser_does_not_scan_random_binary_strings() {
        let shell = shell_item(0x2F, r"C:\");
        let mut no_terminator = shell.clone();
        no_terminator.extend(shell_item(0x31, "Client"));
        assert_eq!(shell_item_paths(&no_terminator), None);
        let mut trailing = shell.clone();
        trailing.extend(shell_item(0x31, "Client"));
        trailing.extend([0, 0]);
        trailing.extend([0x90]);
        assert_eq!(shell_item_paths(&trailing), None);

        let mut data = shell_item(0x2F, r"C:\");
        data.extend(shell_item(0x31, "Client"));
        data[1] = 0;
        assert_eq!(shell_item_paths(&data), None);
        assert!(!traces().owns_shell_items(&[0xFF; 64]));
    }
}
