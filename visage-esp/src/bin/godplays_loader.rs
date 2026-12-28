#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[path = "../payload.rs"]
mod payload;

#[cfg(not(feature = "builder"))]
#[path = "../license.rs"]
mod license;

#[cfg(feature = "builder")]
use std::iter;
use std::process::ExitCode;
#[cfg(feature = "builder")]
use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};

fn install_panic_hook() {
    use std::fs::OpenOptions;
    use std::io::Write;
    std::panic::set_hook(Box::new(|info| {
        let message = format!("godplays-loader panic: {info}\n");
        let directory = std::env::var_os("USERPROFILE")
            .map(std::path::PathBuf::from)
            .map(|home| home.join("Documents").join("godplays"));
        if let Some(directory) = directory {
            let _ = std::fs::create_dir_all(&directory);
            let path = directory.join("loader-panic.log");
            if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
                let _ = file.write_all(message.as_bytes());
            }
        }
    }));
}

fn main() -> ExitCode {
    install_panic_hook();
    match unsafe { payload::run_embedded() } {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            #[cfg(not(feature = "builder"))]
            license::show_license_error(&error);
            #[cfg(feature = "builder")]
            {
                let text: Vec<u16> = format!("godplays loader\n\n{error}")
                    .encode_utf16()
                    .chain(iter::once(0))
                    .collect();
                let title: Vec<u16> = "godplays\0".encode_utf16().collect();
                unsafe {
                    MessageBoxW(
                        std::ptr::null_mut(),
                        text.as_ptr(),
                        title.as_ptr(),
                        MB_OK | MB_ICONERROR,
                    )
                };
            }
            ExitCode::FAILURE
        }
    }
}
