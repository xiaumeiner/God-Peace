//! Offline key generation, license signing and one-file client issuance.
//! Keep the generated private key outside the client distribution.

#[path = "../license.rs"]
mod license;
use license::payload_format as payload;

use std::{env, fs, io, path::PathBuf, process::ExitCode};
use windows_sys::Win32::Foundation::MAX_PATH;
use windows_sys::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleW};

fn main() -> ExitCode {
    let arguments = env::args().skip(1).collect::<Vec<_>>();
    let interactive = arguments.is_empty();
    let result = if interactive {
        interactive_issue()
    } else {
        run(arguments)
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            if !interactive {
                println!("{USAGE}");
            }
            ExitCode::FAILURE
        }
    }
}

fn interactive_issue() -> Result<(), String> {
    println!("godplays: issue one EXE with an embedded license");
    println!("Keep private.key, godplays_loader.exe and godplays.exe beside this builder.");
    let result = (|| {
        let hwid = prompt("Recipient HWID (64 lowercase hex): ")?;
        let days = prompt("Validity in days, e.g. 30: ")?;
        // Auto-generate a unique id from current Unix timestamp in seconds.
        let id = format!(
            "client-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0)
        );
        println!();
        run(vec!["issue".into(), id, days, "--hwid".into(), hwid])
    })();
    println!();
    wait_before_exit();
    result
}

fn prompt(label: &str) -> Result<String, String> {
    use io::Write;
    print!("{label}");
    io::stdout().flush().map_err(|error| error.to_string())?;
    let mut value = String::new();
    io::stdin()
        .read_line(&mut value)
        .map_err(|error| format!("read input: {error}"))?;
    let value = value.trim().to_owned();
    if value.is_empty() {
        Err("input cannot be empty".into())
    } else {
        Ok(value)
    }
}

fn wait_before_exit() {
    let _ = prompt("Press Enter to close...");
}

const USAGE: &str = "usage:\n  godplays_builder [issue interactively]\n  godplays_builder issue <license-id> <days> [--hwid <sha256>]\n  godplays_builder verify <issued-exe> [--hwid <sha256>]\n  godplays_builder hwid\n  godplays_builder keygen <private-key-output>\n\nRun issue beside private.key, godplays_loader.exe and godplays.exe.\nIt creates <license-id>.exe with an embedded license. No .lic file is needed.\nWithout --hwid the license is bound to the issuer's machine.";

fn run(arguments: Vec<String>) -> Result<(), String> {
    match arguments.first().map(String::as_str) {
        Some("issue") if (3..=5).contains(&arguments.len()) => issue(&arguments),
        Some("keygen") if arguments.len() == 2 => {
            let (private, public) = license::generate_keypair()?;
            fs::write(&arguments[1], format!("{private}\n"))
                .map_err(|error| format!("write private key: {error}"))?;
            println!("public_key={public}");
            Ok(())
        }
        Some("hwid") if arguments.len() == 1 => {
            println!("hwid={}", license::hwid()?);
            Ok(())
        }
        Some("verify") if (2..=4).contains(&arguments.len()) => {
            let executable = PathBuf::from(&arguments[1]);
            let bytes = fs::read(&executable)
                .map_err(|error| format!("read issued executable: {error}"))?;
            let text = license::embedded_license(&bytes)
                .ok_or("issued executable has no embedded license")?;
            let signed_bytes = license::payload_format::executable_without_license(&bytes);
            let options = license::Options {
                executable: Some(executable.clone()),
                public_key: None,
                revocation_file: None,
            };
            license::payload_format::extract_loader_payload(signed_bytes)?;
            license::check_text_for_builder(
                text,
                signed_bytes,
                &options,
                &hwid_argument(&arguments)?,
            )?;
            println!("verified={}", executable.display());
            println!("embedded_license=yes");
            println!("executable was not started");
            Ok(())
        }
        // Original commands remain available for explicit low-level operations.
        Some("sign") if (5..=7).contains(&arguments.len()) => sign(&arguments),
        Some("revoke") if arguments.len() >= 4 => {
            let private = read_key(&arguments[1])?;
            let expires = parse_expiry(&arguments[3])?;
            let text = license::sign_revocations(&arguments[4..], expires, &private)?;
            fs::write(&arguments[2], text).map_err(|error| format!("write revocation: {error}"))
        }
        Some("pack") if arguments.len() == 4 => {
            let mut loader =
                fs::read(&arguments[1]).map_err(|error| format!("read loader: {error}"))?;
            let client =
                fs::read(&arguments[2]).map_err(|error| format!("read client: {error}"))?;
            payload::append_loader_payload(&mut loader, &client)?;
            fs::write(&arguments[3], &loader)
                .map_err(|error| format!("write packed loader: {error}"))
        }
        _ => Err("invalid arguments".into()),
    }
}

fn issue(arguments: &[String]) -> Result<(), String> {
    let id = &arguments[1];
    if id.is_empty()
        || id.len() > 64
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err("license id must be 1-64 letters, digits, '-' or '_'".into());
    }
    let days = arguments[2]
        .parse::<u64>()
        .ok()
        .filter(|days| (1..=3650).contains(days))
        .ok_or_else(|| "days must be between 1 and 3650".to_owned())?;
    let expires = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| "system clock is before 1970")?
        .as_secs()
        .checked_add(days * 86_400)
        .ok_or_else(|| "expiry is too far in the future".to_owned())?;
    let hwid = match arguments.get(3).map(String::as_str) {
        Some("--hwid") => arguments
            .get(4)
            .filter(|value| {
                value.len() == 64
                    && value
                        .bytes()
                        .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
            })
            .cloned()
            .ok_or_else(|| "HWID must be exactly 64 lowercase hex characters".to_owned())?,
        Some(_) => return Err("expected --hwid <64 lowercase hex>".into()),
        None => license::hwid()?,
    };
    let directory = executable_path()?
        .parent()
        .ok_or_else(|| "builder has no parent directory".to_owned())?
        .to_owned();
    let private = read_key(directory.join("private.key"))?;
    let loader = directory.join("godplays_loader.exe");
    let client = directory.join("godplays.exe");
    let output = directory.join(format!("{id}.exe"));
    if output.exists() {
        return Err(format!(
            "refusing to overwrite existing {}",
            output.display()
        ));
    }
    let mut bytes = fs::read(&loader).map_err(|error| format!("read loader: {error}"))?;
    let client = fs::read(&client).map_err(|error| format!("read client: {error}"))?;
    payload::append_loader_payload(&mut bytes, &client)?;
    let license = license::License {
        hwid,
        sha256: license::hex(&license::hash_bytes(&bytes)?),
        expires,
        license_id: Some(id.to_owned()),
    };
    let text = license::sign(&license, &private)?;
    payload::append_embedded_license(&mut bytes, &text)?;
    // Use a new file only after every operation above has succeeded.
    fs::write(&output, &bytes).map_err(|error| format!("write issued client: {error}"))?;
    println!("ready={}", output.display());
    println!("bytes={}", bytes.len());
    println!("embedded_license=yes");
    println!("send only this EXE; no .lic file is needed");
    Ok(())
}

fn hwid_argument(arguments: &[String]) -> Result<String, String> {
    match arguments.get(2).map(String::as_str) {
        Some("--hwid") => arguments
            .get(3)
            .filter(|value| {
                value.len() == 64
                    && value
                        .bytes()
                        .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
            })
            .cloned()
            .ok_or_else(|| "--hwid requires 64 lowercase hex characters".into()),
        Some(_) => Err("expected --hwid <64 lowercase hex>".into()),
        None => license::hwid(),
    }
}

fn sign(arguments: &[String]) -> Result<(), String> {
    let private = read_key(&arguments[1])?;
    let executable = PathBuf::from(&arguments[2]);
    let expires = parse_expiry(&arguments[4])?;
    let (hwid, id) = if arguments.get(5).map(String::as_str) == Some("--hwid") {
        let hwid = arguments
            .get(6)
            .filter(|value| {
                value.len() == 64
                    && value
                        .bytes()
                        .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
            })
            .cloned()
            .ok_or_else(|| "--hwid requires 64 lowercase hex characters".to_owned())?;
        (hwid, None)
    } else {
        (license::hwid()?, arguments.get(5).cloned())
    };
    let license = license::License {
        hwid,
        sha256: license::hex(&license::hash_file(&executable)?),
        expires,
        license_id: id,
    };
    fs::write(&arguments[3], license::sign(&license, &private)?)
        .map_err(|error| format!("write license: {error}"))
}

fn read_key(path: impl AsRef<std::path::Path>) -> Result<String, String> {
    fs::read_to_string(path.as_ref())
        .map(|text| text.trim().to_owned())
        .map_err(|error| format!("read private key {}: {error}", path.as_ref().display()))
}

fn parse_expiry(text: &str) -> Result<u64, String> {
    text.parse::<u64>()
        .ok()
        .filter(|expiry| *expiry > 0 && *expiry <= 4_102_444_800)
        .ok_or_else(|| "expiry must be a Unix timestamp before 2100-01-01".into())
}

fn executable_path() -> Result<PathBuf, String> {
    let mut path = [0_u16; MAX_PATH as usize];
    let length = unsafe {
        GetModuleFileNameW(
            GetModuleHandleW(std::ptr::null()),
            path.as_mut_ptr(),
            MAX_PATH,
        )
    };
    if length == 0 || length as usize >= path.len() {
        Err("cannot locate builder directory".into())
    } else {
        Ok(PathBuf::from(String::from_utf16_lossy(
            &path[..length as usize],
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_file_license_round_trip() {
        let mut bytes = b"unlicensed executable".to_vec();
        let text = "GODPLAYS-LICENSE-V1\nhwid=test\n";
        payload::append_embedded_license(&mut bytes, text).unwrap();
        assert_eq!(payload::embedded_license(&bytes), Some(text.as_bytes()));
        assert!(payload::embedded_license(b"no license").is_none());
    }
}
