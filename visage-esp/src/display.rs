use std::{mem, ptr};

use windows_sys::Win32::{
    Foundation::{POINT, RECT},
    Graphics::Gdi::{
        EnumDisplayMonitors, GetMonitorInfoW, MonitorFromPoint, HMONITOR, MONITORINFO,
        MONITOR_DEFAULTTONEAREST,
    },
};

/// Select a different physical display from the *baseline* game area, not from
/// the overlay window itself. Choosing by our own position flips the target
/// every poll once the overlay has moved. The caller falls back to the current
/// area when no other monitor exists.
pub fn secondary_client_area(baseline: (i32, i32, i32, i32)) -> Option<RECT> {
    #[repr(C)]
    struct Search {
        current: HMONITOR,
        others: Vec<HMONITOR>,
    }
    unsafe extern "system" fn collect(
        monitor: HMONITOR,
        _dc: *mut core::ffi::c_void,
        _rect: *mut RECT,
        parameter: isize,
    ) -> i32 {
        let search = &mut *(parameter as *mut Search);
        if monitor != search.current {
            search.others.push(monitor);
        }
        1
    }
    let (x, y, width, height) = baseline;
    let center = POINT {
        x: x + width / 2,
        y: y + height / 2,
    };
    let mut search = Search {
        current: unsafe { MonitorFromPoint(center, MONITOR_DEFAULTTONEAREST) },
        others: Vec::new(),
    };
    if unsafe {
        EnumDisplayMonitors(
            ptr::null_mut(),
            ptr::null(),
            Some(collect),
            &mut search as *mut Search as isize,
        )
    } == 0
    {
        return None;
    }
    if search.others.is_empty() {
        return None;
    }
    let monitor = search.others[0];
    let mut info: MONITORINFO = unsafe { mem::zeroed() };
    info.cbSize = mem::size_of::<MONITORINFO>() as u32;
    (unsafe { GetMonitorInfoW(monitor, &mut info) } != 0).then_some(info.rcMonitor)
}
