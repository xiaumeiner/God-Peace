use std::{ffi::c_void, mem};

use windows_sys::Win32::{
    Foundation::{CloseHandle, GetLastError, BOOL, HANDLE, INVALID_HANDLE_VALUE},
    System::{
        Diagnostics::{
            Debug::{ReadProcessMemory, IMAGE_NT_HEADERS64},
            ToolHelp::{
                CreateToolhelp32Snapshot, Module32FirstW, Process32FirstW, Process32NextW,
                MODULEENTRY32W, PROCESSENTRY32W, TH32CS_SNAPMODULE, TH32CS_SNAPMODULE32,
                TH32CS_SNAPPROCESS,
            },
        },
        Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_VM_READ},
    },
};

use crate::memory::{is_pointer, MemoryError, ReadMemory};

const PROCESS_NAMES: [&[u16]; 2] = [
    &[
        b'G' as u16,
        b'T' as u16,
        b'A' as u16,
        b'5' as u16,
        b'.' as u16,
        b'E' as u16,
        b'X' as u16,
        b'E' as u16,
    ],
    &[
        b'G' as u16,
        b'T' as u16,
        b'A' as u16,
        b'5' as u16,
        b'_' as u16,
        b'E' as u16,
        b'n' as u16,
        b'h' as u16,
        b'a' as u16,
        b'n' as u16,
        b'c' as u16,
        b'e' as u16,
        b'd' as u16,
        b'.' as u16,
        b'E' as u16,
        b'X' as u16,
        b'E' as u16,
    ],
];

#[derive(Clone, Debug)]
pub struct ProcessInfo {
    pub pid: u32,
    pub name: String,
    pub base: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClientArea {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
}

impl ClientArea {
    pub fn from_window(hwnd: windows_sys::Win32::Foundation::HWND) -> Option<Self> {
        use windows_sys::Win32::{
            Foundation::{POINT, RECT},
            Graphics::Gdi::ClientToScreen,
            UI::WindowsAndMessaging::{GetClientRect, IsWindowVisible},
        };
        if unsafe { IsWindowVisible(hwnd) } == 0 {
            return None;
        }
        let mut rect: RECT = unsafe { mem::zeroed() };
        let mut point = POINT { x: 0, y: 0 };
        if unsafe { GetClientRect(hwnd, &mut rect) } == 0
            || unsafe { ClientToScreen(hwnd, &mut point) } == 0
        {
            return None;
        }
        let width = rect.right - rect.left;
        let height = rect.bottom - rect.top;
        if width <= 0 || height <= 0 {
            return None;
        }
        Some(Self {
            left: point.x,
            top: point.y,
            width,
            height,
        })
    }
}

#[cfg(debug_assertions)]
pub fn discover_test_window() -> Option<u32> {
    use windows_sys::Win32::UI::WindowsAndMessaging::FindWindowW;
    let title: Vec<u16> = "GodplaysWindowTrackingTarget"
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let hwnd = unsafe { FindWindowW(std::ptr::null(), title.as_ptr()) };
    if hwnd.is_null() {
        return None;
    }
    let mut pid = 0;
    unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(hwnd, &mut pid)
    };
    (pid != 0).then_some(pid)
}

/// Mouse deltas belong only to the connected game's foreground process.
pub fn foreground_pid() -> Option<u32> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowThreadProcessId,
    };
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.is_null() {
        return None;
    }
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    (pid != 0).then_some(pid)
}

pub struct GameWindow {
    hwnd: windows_sys::Win32::Foundation::HWND,
    pid: u32,
}

impl GameWindow {
    pub fn new(pid: u32) -> Self {
        Self {
            hwnd: std::ptr::null_mut(),
            pid,
        }
    }

    pub fn process_id(&self) -> u32 {
        self.pid
    }

    pub fn client_area(&mut self) -> Option<ClientArea> {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetWindowLongW, GetWindowThreadProcessId, GWL_EXSTYLE, WS_EX_TOOLWINDOW,
        };
        if !self.hwnd.is_null() {
            let mut owner = 0;
            unsafe { GetWindowThreadProcessId(self.hwnd, &mut owner) };
            let is_tool =
                unsafe { GetWindowLongW(self.hwnd, GWL_EXSTYLE) } as u32 & WS_EX_TOOLWINDOW != 0;
            if owner == self.pid && !is_tool {
                return ClientArea::from_window(self.hwnd);
            }
            self.hwnd = std::ptr::null_mut();
        }
        self.hwnd = find_game_window(self.pid)?;
        ClientArea::from_window(self.hwnd)
    }
}

// Keep the cached HWND: EnumWindows may synchronously visit an application that
// is in the middle of a fullscreen transition, so it must not run every 50 ms.
fn find_game_window(pid: u32) -> Option<windows_sys::Win32::Foundation::HWND> {
    use windows_sys::Win32::{
        Foundation::{HWND, LPARAM, RECT},
        UI::WindowsAndMessaging::{
            EnumWindows, GetWindowLongW, GetWindowRect, GetWindowThreadProcessId, IsWindowVisible,
            GWL_EXSTYLE, WS_EX_TOOLWINDOW,
        },
    };
    #[repr(C)]
    struct Search {
        pid: u32,
        best: HWND,
        best_area: i64,
    }
    unsafe extern "system" fn callback(hwnd: HWND, parameter: LPARAM) -> i32 {
        let search = &mut *(parameter as *mut Search);
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid != search.pid || IsWindowVisible(hwnd) == 0 {
            return 1;
        }
        if GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW != 0 {
            return 1;
        }
        let mut rect: RECT = mem::zeroed();
        if GetWindowRect(hwnd, &mut rect) == 0 {
            return 1;
        }
        let width = i64::from(rect.right - rect.left);
        let height = i64::from(rect.bottom - rect.top);
        if width < 128 || height < 128 {
            return 1;
        }
        let area = width * height;
        if area > search.best_area {
            search.best = hwnd;
            search.best_area = area;
        }
        1
    }
    let mut search = Search {
        pid,
        best: std::ptr::null_mut(),
        best_area: 0,
    };
    unsafe { EnumWindows(Some(callback), &mut search as *mut Search as LPARAM) };
    if search.best.is_null() {
        None
    } else {
        Some(search.best)
    }
}

#[cfg(debug_assertions)]
pub fn game_client_area(pid: u32) -> Option<ClientArea> {
    GameWindow::new(pid).client_area()
}

pub struct OwnedHandle(pub HANDLE);

impl OwnedHandle {
    pub fn new(handle: HANDLE) -> Option<Self> {
        (!handle.is_null() && handle != INVALID_HANDLE_VALUE).then_some(Self(handle))
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            unsafe { CloseHandle(self.0) };
        }
    }
}

pub struct Process {
    pub pid: u32,
    pub name: String,
    pub base: u64,
    handle: OwnedHandle,
}

impl Process {
    pub fn discover() -> Result<Vec<ProcessInfo>, MemoryError> {
        let snapshot = snapshot(TH32CS_SNAPPROCESS, 0)?;
        let mut entry: PROCESSENTRY32W = unsafe { mem::zeroed() };
        entry.dwSize = mem::size_of::<PROCESSENTRY32W>() as u32;
        if unsafe { Process32FirstW(snapshot.0, &mut entry) } == 0 {
            return Err(os_error("Process32FirstW"));
        }
        let mut processes = Vec::new();
        loop {
            let length = entry
                .szExeFile
                .iter()
                .position(|character| *character == 0)
                .unwrap_or(entry.szExeFile.len());
            let executable = &entry.szExeFile[..length];
            if let Some(name) = PROCESS_NAMES.iter().find(|name| {
                name.len() == executable.len()
                    && name.iter().zip(executable).all(|(left, right)| {
                        char::from_u32(u32::from(*left))
                            .unwrap_or('\0')
                            .eq_ignore_ascii_case(
                                &char::from_u32(u32::from(*right)).unwrap_or('\0'),
                            )
                    })
            }) {
                processes.push(ProcessInfo {
                    pid: entry.th32ProcessID,
                    name: String::from_utf16_lossy(name),
                    base: module_base(entry.th32ProcessID).unwrap_or(0),
                });
            }
            if unsafe { Process32NextW(snapshot.0, &mut entry) } == 0 {
                break;
            }
        }
        Ok(processes)
    }

    pub fn open(info: ProcessInfo) -> Result<Self, MemoryError> {
        // No PROCESS_VM_WRITE, PROCESS_VM_OPERATION, thread or handle-duplication rights.
        let handle = unsafe {
            OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ,
                0,
                info.pid,
            )
        };
        let handle = OwnedHandle::new(handle).ok_or_else(|| os_error("OpenProcess(read-only)"))?;
        let base = if info.base != 0 {
            info.base
        } else {
            module_base(info.pid)?
        };
        Ok(Self {
            pid: info.pid,
            name: info.name,
            base,
            handle,
        })
    }

    pub fn validate_build(&self) -> Result<crate::signatures::RuntimeProfile, String> {
        crate::signatures::resolve_profile(self, self.base)
    }
}

impl ReadMemory for Process {
    fn read_memory(&self, address: u64, buffer: &mut [u8]) -> Result<usize, MemoryError> {
        let mut actual = 0;
        let result: BOOL = unsafe {
            ReadProcessMemory(
                self.handle.0,
                address as *const c_void,
                buffer.as_mut_ptr().cast(),
                buffer.len(),
                &mut actual,
            )
        };
        if result == 0 && actual == 0 {
            return Err(os_error("ReadProcessMemory"));
        }
        Ok(actual)
    }
}

fn snapshot(flags: u32, pid: u32) -> Result<OwnedHandle, MemoryError> {
    let handle = unsafe { CreateToolhelp32Snapshot(flags, pid) };
    OwnedHandle::new(handle).ok_or_else(|| os_error("CreateToolhelp32Snapshot"))
}

pub fn module_base(pid: u32) -> Result<u64, MemoryError> {
    let mut last_error = 0;
    for _ in 0..4 {
        match snapshot(TH32CS_SNAPMODULE | TH32CS_SNAPMODULE32, pid) {
            Ok(snapshot) => {
                let mut entry: MODULEENTRY32W = unsafe { mem::zeroed() };
                entry.dwSize = mem::size_of::<MODULEENTRY32W>() as u32;
                if unsafe { Module32FirstW(snapshot.0, &mut entry) } == 0 {
                    last_error = unsafe { GetLastError() };
                    continue;
                }
                if !is_pointer(entry.modBaseAddr as u64) {
                    return Err(MemoryError::InvalidAddress(entry.modBaseAddr as u64));
                }
                return Ok(entry.modBaseAddr as u64);
            }
            Err(MemoryError::Os { code, .. }) => last_error = code,
            Err(error) => return Err(error),
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    Err(MemoryError::Os {
        operation: "Module32FirstW",
        code: last_error,
    })
}

pub fn os_error(operation: &'static str) -> MemoryError {
    MemoryError::Os {
        operation,
        code: unsafe { GetLastError() },
    }
}

#[allow(dead_code)]
fn _assert_layout() {
    // Fail at compile time if a windows-sys update changes the fixed PE structures.
    let _ = std::ptr::null::<IMAGE_NT_HEADERS64>();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn process_names_are_uppercase_wide_ascii() {
        assert_eq!(String::from_utf16_lossy(PROCESS_NAMES[0]), "GTA5.EXE");
        assert_eq!(
            String::from_utf16_lossy(PROCESS_NAMES[1]),
            "GTA5_Enhanced.EXE"
        );
    }
}
