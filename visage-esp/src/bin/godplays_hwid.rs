#![windows_subsystem = "windows"]

#[path = "../license.rs"]
mod license;

use std::{iter, process::ExitCode};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    MessageBoxW, IDYES, MB_ICONERROR, MB_ICONINFORMATION, MB_OK, MB_YESNO,
};

fn main() -> ExitCode {
    match license::hwid() {
        Ok(hwid) => {
            let text: Vec<u16> = format!(
                "Your HWID:\n{hwid}\n\nYes = copy HWID to clipboard.\nNo = close.\n\nSend only the HWID to the license issuer."
            )
            .encode_utf16()
            .chain(Some(0))
            .collect();
            let answer = dialog(&text, "godplays HWID", MB_YESNO | MB_ICONINFORMATION);
            if answer == IDYES {
                match license::copy_hwid_to_clipboard() {
                    Ok(_) => {
                        dialog(
                            &wide("HWID copied. Paste it with Ctrl+V and send it to the issuer."),
                            "godplays HWID",
                            MB_OK | MB_ICONINFORMATION,
                        );
                        ExitCode::SUCCESS
                    }
                    Err(error) => fail(&format!("Cannot copy HWID: {error}")),
                }
            } else {
                ExitCode::SUCCESS
            }
        }
        Err(error) => fail(&format!("Cannot determine HWID: {error}")),
    }
}

fn fail(error: &str) -> ExitCode {
    dialog(&wide(error), "godplays HWID", MB_OK | MB_ICONERROR);
    ExitCode::FAILURE
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(iter::once(0)).collect()
}

fn dialog(text: &[u16], title: &str, kind: u32) -> i32 {
    let title = wide(title);
    unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), kind) }
}
