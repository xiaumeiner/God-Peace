//! Offline client license enforcement using Windows CNG ECDSA P-256 signatures.
// Builder and client intentionally use disjoint subsets of this module.
#![allow(dead_code)]
//!
//! Licenses and the optional signed revocation list are ordinary readable text
//! A license may be appended to the loader by the builder. Ordinary text-file
//! licenses beside the executable remain supported for the standalone client.
//! There is no network access. Only the public verification key is embedded.
//! This cannot stop an administrator who deliberately patches the executable.

use std::{
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
#[cfg(any(test, feature = "builder"))]
use windows_sys::Win32::Security::Cryptography::{
    BCryptExportKey, BCryptFinalizeKeyPair, BCryptGenerateKeyPair, BCryptSignHash,
};
use windows_sys::Win32::{
    Foundation::MAX_PATH,
    Security::Cryptography::{
        BCryptCreateHash, BCryptDestroyHash, BCryptDestroyKey, BCryptFinishHash, BCryptGetProperty,
        BCryptHashData, BCryptImportKeyPair, BCryptOpenAlgorithmProvider, BCryptVerifySignature,
        BCRYPT_ECCPRIVATE_BLOB, BCRYPT_ECCPUBLIC_BLOB, BCRYPT_ECDSA_P256_ALGORITHM,
        BCRYPT_ECDSA_PRIVATE_P256_MAGIC, BCRYPT_ECDSA_PUBLIC_P256_MAGIC, BCRYPT_HASH_LENGTH,
        BCRYPT_OBJECT_LENGTH, BCRYPT_SHA256_ALGORITHM,
    },
    Storage::FileSystem::GetVolumeInformationW,
    System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RRF_SUBKEY_WOW6464KEY},
    System::SystemInformation::GetSystemDirectoryW,
};

/// Base64 of the raw 64-byte uncompressed P-256 public key (X || Y).
/// Replace with the key printed by `godplays_builder keygen`; no private key
/// belongs in this crate.
const PUBLIC_KEY_B64: &str =
    "SFq1vXhTelO6Xmx56Nqe/jxa8ZwccBg0IDgzzmXMsAXVY/B8F0mXOyYqbOBeNrhnqw3BEJ0Iu5iJT/UzpzPy9A==";
const LICENSE_FILE: &str = "godplays.lic";
const REVOCATION_FILE: &str = "godplays-revocations.txt";
const SIGNATURE_SIZE: usize = 64;
const PUBLIC_KEY_SIZE: usize = 64;
/// CNG private key blob body: public X || public Y || private scalar.
const PRIVATE_KEY_SIZE: usize = 96;

#[derive(Clone, Debug, PartialEq)]
pub struct License {
    pub hwid: String,
    pub sha256: String,
    pub expires: u64,
    pub license_id: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Options {
    pub public_key: Option<String>,
    pub executable: Option<PathBuf>,
    pub revocation_file: Option<PathBuf>,
}

struct Algorithm(*mut core::ffi::c_void);

impl Algorithm {
    fn open(name: windows_sys::core::PCWSTR) -> Result<Self, String> {
        let mut handle = std::ptr::null_mut();
        status(
            unsafe { BCryptOpenAlgorithmProvider(&mut handle, name, std::ptr::null(), 0) },
            "open CNG algorithm",
        )?;
        Ok(Self(handle))
    }

    fn property(&self, name: windows_sys::core::PCWSTR) -> Result<u32, String> {
        let mut value = 0_u32;
        let mut size = 0_u32;
        status(
            unsafe {
                BCryptGetProperty(
                    self.0,
                    name,
                    (&mut value as *mut u32).cast(),
                    4,
                    &mut size,
                    0,
                )
            },
            "read CNG property",
        )?;
        Ok(value)
    }
}

impl Drop for Algorithm {
    fn drop(&mut self) {
        unsafe {
            windows_sys::Win32::Security::Cryptography::BCryptCloseAlgorithmProvider(self.0, 0)
        };
    }
}

struct Key(*mut core::ffi::c_void);

impl Drop for Key {
    fn drop(&mut self) {
        unsafe { BCryptDestroyKey(self.0) };
    }
}

fn status(code: i32, operation: &str) -> Result<(), String> {
    if code >= 0 {
        Ok(())
    } else {
        Err(format!("{operation}: NTSTATUS 0x{:08X}", code as u32))
    }
}

pub fn sha256(data: &[u8]) -> Result<[u8; 32], String> {
    let algorithm = Algorithm::open(BCRYPT_SHA256_ALGORITHM)?;
    let object_size = algorithm.property(BCRYPT_OBJECT_LENGTH)?;
    if algorithm.property(BCRYPT_HASH_LENGTH)? != 32 || !(32..=4096).contains(&object_size) {
        return Err("unexpected SHA256 provider layout".into());
    }
    let mut object = vec![0_u8; object_size as usize];
    let mut hash = std::ptr::null_mut();
    status(
        unsafe {
            BCryptCreateHash(
                algorithm.0,
                &mut hash,
                object.as_mut_ptr(),
                object_size,
                std::ptr::null(),
                0,
                0,
            )
        },
        "create SHA256 hash",
    )?;
    struct Hash(*mut core::ffi::c_void);
    impl Drop for Hash {
        fn drop(&mut self) {
            unsafe { BCryptDestroyHash(self.0) };
        }
    }
    let hash = Hash(hash);
    for chunk in data.chunks(u32::MAX as usize) {
        status(
            unsafe { BCryptHashData(hash.0, chunk.as_ptr(), chunk.len() as u32, 0) },
            "hash data",
        )?;
    }
    let mut digest = [0_u8; 32];
    status(
        unsafe { BCryptFinishHash(hash.0, digest.as_mut_ptr(), 32, 0) },
        "finish SHA256",
    )?;
    Ok(digest)
}

pub fn hash_file(path: &Path) -> Result<[u8; 32], String> {
    hash_bytes(&fs::read(path).map_err(|error| format!("read {}: {error}", path.display()))?)
}

pub fn hash_bytes(data: &[u8]) -> Result<[u8; 32], String> {
    sha256(data)
}

#[path = "payload.rs"]
pub(crate) mod payload_format;

pub fn embedded_license(data: &[u8]) -> Option<&str> {
    std::str::from_utf8(payload_format::embedded_license(data)?).ok()
}

pub fn copy_hwid_to_clipboard() -> Result<String, String> {
    let value = hwid()?;
    let wide: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        use windows_sys::Win32::Foundation::GlobalFree;
        use windows_sys::Win32::System::DataExchange::{
            CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
        };
        use windows_sys::Win32::System::Memory::{
            GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE,
        };
        use windows_sys::Win32::System::Ole::CF_UNICODETEXT;
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return Err("cannot open clipboard".into());
        }
        let result = (|| {
            if EmptyClipboard() == 0 {
                return Err("cannot clear clipboard".into());
            }
            let memory = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2);
            if memory.is_null() {
                return Err("cannot allocate clipboard text".into());
            }
            let pointer = GlobalLock(memory).cast::<u16>();
            if pointer.is_null() {
                GlobalFree(memory);
                return Err("cannot lock clipboard text".into());
            }
            std::ptr::copy_nonoverlapping(wide.as_ptr(), pointer, wide.len());
            GlobalUnlock(memory);
            if SetClipboardData(CF_UNICODETEXT.into(), memory).is_null() {
                GlobalFree(memory);
                return Err("cannot copy HWID".into());
            }
            Ok(value.clone())
        })();
        CloseClipboard();
        result
    }
}

pub fn show_license_error(error: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        MessageBoxW, IDYES, MB_DEFBUTTON2, MB_ICONERROR, MB_OK, MB_YESNO,
    };
    let id = hwid().unwrap_or_else(|reason| format!("unavailable: {reason}"));
    let text: Vec<u16> = format!(
        "godplays\n\n{error}\n\nYour HWID:\n{id}\n\nYes = copy HWID to clipboard.\nNo = close.\nSend only the HWID to the license issuer."
    )
    .encode_utf16()
    .chain(Some(0))
    .collect();
    let title: Vec<u16> = "godplays license\0".encode_utf16().collect();
    let answer = unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            MB_YESNO | MB_ICONERROR | MB_DEFBUTTON2,
        )
    };
    if answer == IDYES {
        if let Err(reason) = copy_hwid_to_clipboard() {
            let message: Vec<u16> = format!("Cannot copy HWID: {reason}")
                .encode_utf16()
                .chain(Some(0))
                .collect();
            unsafe {
                MessageBoxW(
                    std::ptr::null_mut(),
                    message.as_ptr(),
                    title.as_ptr(),
                    MB_OK | MB_ICONERROR,
                )
            };
        }
    }
}

fn import_key(public: bool, raw: &[u8]) -> Result<Key, String> {
    let expected = if public {
        PUBLIC_KEY_SIZE
    } else {
        PRIVATE_KEY_SIZE
    };
    if raw.len() != expected {
        return Err(format!("P-256 key must be {expected} bytes"));
    }
    let algorithm = Algorithm::open(BCRYPT_ECDSA_P256_ALGORITHM)?;
    let mut blob = Vec::with_capacity(8 + expected);
    blob.extend_from_slice(
        &if public {
            BCRYPT_ECDSA_PUBLIC_P256_MAGIC
        } else {
            BCRYPT_ECDSA_PRIVATE_P256_MAGIC
        }
        .to_le_bytes(),
    );
    blob.extend_from_slice(&32_u32.to_le_bytes());
    blob.extend_from_slice(raw);
    let mut handle = std::ptr::null_mut();
    status(
        unsafe {
            BCryptImportKeyPair(
                algorithm.0,
                std::ptr::null_mut(),
                if public {
                    BCRYPT_ECCPUBLIC_BLOB
                } else {
                    BCRYPT_ECCPRIVATE_BLOB
                },
                &mut handle,
                blob.as_ptr(),
                blob.len() as u32,
                0,
            )
        },
        "import P-256 key",
    )?;
    Ok(Key(handle))
}

#[cfg(any(test, feature = "builder"))]
pub fn generate_keypair() -> Result<(String, String), String> {
    let algorithm = Algorithm::open(BCRYPT_ECDSA_P256_ALGORITHM)?;
    let mut handle = std::ptr::null_mut();
    status(
        unsafe { BCryptGenerateKeyPair(algorithm.0, &mut handle, 256, 0) },
        "generate P-256 keypair",
    )?;
    let key = Key(handle);
    status(
        unsafe { BCryptFinalizeKeyPair(key.0, 0) },
        "finalize P-256 key",
    )?;
    let export = |kind, expected| -> Result<Vec<u8>, String> {
        // Private blobs include the public X/Y coordinates as well as the
        // scalar, so always query the provider's required size first.
        let mut size = 0_u32;
        status(
            unsafe {
                BCryptExportKey(
                    key.0,
                    std::ptr::null_mut(),
                    kind,
                    std::ptr::null_mut(),
                    0,
                    &mut size,
                    0,
                )
            },
            "size P-256 key blob",
        )?;
        if !(8..=4096).contains(&size) {
            return Err("unexpected P-256 key blob size".into());
        }
        let mut blob = vec![0_u8; size as usize];
        let mut written = 0_u32;
        status(
            unsafe {
                BCryptExportKey(
                    key.0,
                    std::ptr::null_mut(),
                    kind,
                    blob.as_mut_ptr(),
                    blob.len() as u32,
                    &mut written,
                    0,
                )
            },
            "export P-256 key",
        )?;
        if written < 8 || written as usize > blob.len() {
            return Err("unexpected P-256 key blob size".into());
        }
        // For private keys the public X/Y precede the secret scalar.
        let raw = &blob[8..written as usize];
        if raw.len() != expected {
            return Err("unexpected P-256 key size".into());
        }
        Ok(raw.to_vec())
    };
    let private = export(BCRYPT_ECCPRIVATE_BLOB, PRIVATE_KEY_SIZE)?;
    let public = export(BCRYPT_ECCPUBLIC_BLOB, PUBLIC_KEY_SIZE)?;
    if private.len() != PRIVATE_KEY_SIZE || public.len() != PUBLIC_KEY_SIZE {
        return Err("unexpected P-256 key size".into());
    }
    Ok((base64_encode(&private), base64_encode(&public)))
}

fn payload(license: &License) -> Result<Vec<u8>, String> {
    if !valid_digest(&license.hwid)
        || !valid_digest(&license.sha256)
        || license.expires == 0
        || license.expires > 4_102_444_800
        || license
            .license_id
            .as_deref()
            .is_some_and(|id| id.is_empty() || id.len() > 64 || !valid_id(id))
    {
        return Err("license contains invalid fields".into());
    }
    Ok(format!(
        "GODPLAYS-LICENSE-V1\nhwid={}\nsha256={}\nexpires={}\nid={}\n",
        license.hwid,
        license.sha256,
        license.expires,
        license.license_id.as_deref().unwrap_or("")
    )
    .into_bytes())
}

fn valid_digest(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn valid_id(id: &str) -> bool {
    id.bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

#[cfg(any(test, feature = "builder"))]
fn sign_payload(payload: &[u8], private_key_b64: &str) -> Result<String, String> {
    let private = base64_decode(private_key_b64)?;
    let key = import_key(false, &private)?;
    let digest = sha256(payload)?;
    let mut signature = [0_u8; SIGNATURE_SIZE];
    let mut written = 0_u32;
    status(
        unsafe {
            BCryptSignHash(
                key.0,
                std::ptr::null(),
                digest.as_ptr(),
                32,
                signature.as_mut_ptr(),
                SIGNATURE_SIZE as u32,
                &mut written,
                0,
            )
        },
        "sign data",
    )?;
    if written as usize != SIGNATURE_SIZE {
        return Err("unexpected P-256 signature length".into());
    }
    Ok(base64_encode(&signature))
}

#[cfg(any(test, feature = "builder"))]
pub fn sign(license: &License, private_key_b64: &str) -> Result<String, String> {
    let payload = payload(license)?;
    let signature = sign_payload(&payload, private_key_b64)?;
    let mut text = String::from_utf8(payload).map_err(|_| "payload encoding")?;
    text.push_str(&format!("signature={signature}\n"));
    Ok(text)
}

fn verify_payload(payload: &[u8], signature: &[u8], public_key_b64: &str) -> Result<(), String> {
    if signature.len() != SIGNATURE_SIZE {
        return Err("signature must be 64 bytes".into());
    }
    let public = base64_decode(public_key_b64)?;
    let key = import_key(true, &public)?;
    let digest = sha256(payload)?;
    status(
        unsafe {
            BCryptVerifySignature(
                key.0,
                std::ptr::null(),
                digest.as_ptr(),
                32,
                signature.as_ptr(),
                SIGNATURE_SIZE as u32,
                0,
            )
        },
        "signature invalid",
    )
}

pub fn parse(text: &str) -> Result<(License, String), String> {
    let (license, signature) = parse_document(text, "GODPLAYS-LICENSE-V1")?;
    Ok((license, signature))
}

fn parse_document(text: &str, header: &str) -> Result<(License, String), String> {
    if text.len() > 8192 || text.contains('\0') {
        return Err("signed document is malformed".into());
    }
    let mut fields = Vec::new();
    let mut version = false;
    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            if line == header {
                if version {
                    return Err("duplicate document header".into());
                }
                version = true;
                continue;
            }
            return Err("document line is missing '='".into());
        };
        if key != key.trim() || value != value.trim() {
            return Err("whitespace around fields is not allowed".into());
        }
        if key == header {
            // A header containing '=' is never valid.
            if version || !value.is_empty() {
                return Err("invalid document header".into());
            }
            version = true;
            continue;
        }
        if !matches!(key, "hwid" | "sha256" | "expires" | "id" | "signature")
            || fields.iter().any(|(existing, _)| existing == &key)
        {
            return Err(format!("unknown or duplicate field {key}"));
        }
        fields.push((key, value));
    }
    if !version {
        return Err("document version is missing".into());
    }
    let get = |name| {
        fields
            .iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| *value)
    };
    let license = License {
        hwid: get("hwid").unwrap_or("").to_owned(),
        sha256: get("sha256").unwrap_or("").to_owned(),
        expires: get("expires")
            .unwrap_or("0")
            .parse()
            .map_err(|_| "document expiry is not an integer")?,
        license_id: get("id").filter(|id| !id.is_empty()).map(str::to_owned),
    };
    if !valid_digest(&license.hwid) || !valid_digest(&license.sha256) || license.expires == 0 {
        return Err("document is missing required fields".into());
    }
    if header == "GODPLAYS-LICENSE-V1" {
        payload(&license)?;
    }
    Ok((
        license,
        get("signature")
            .ok_or("document is missing signature")?
            .to_owned(),
    ))
}

pub fn hwid() -> Result<String, String> {
    let mut system = [0_u16; MAX_PATH as usize];
    let length = unsafe { GetSystemDirectoryW(system.as_mut_ptr(), system.len() as u32) };
    if length == 0 || length as usize >= system.len() {
        return Err("cannot locate Windows system directory".into());
    }
    let mut root = [system[0], b':' as u16, b'\\' as u16, 0];
    let mut serial = 0_u32;
    if unsafe {
        GetVolumeInformationW(
            root.as_mut_ptr(),
            std::ptr::null_mut(),
            0,
            &mut serial,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            0,
        )
    } == 0
    {
        return Err("cannot read system volume serial".into());
    }
    let key: Vec<u16> = "SOFTWARE\\Microsoft\\Cryptography"
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let name: Vec<u16> = "MachineGuid".encode_utf16().chain(Some(0)).collect();
    let mut buffer = [0_u16; 128];
    let mut bytes = (buffer.len() * 2) as u32;
    let code = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ | RRF_SUBKEY_WOW6464KEY,
            std::ptr::null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    if code != 0 || bytes < 4 || bytes as usize > buffer.len() * 2 {
        return Err(format!("cannot read MachineGuid: Win32 error {code}"));
    }
    let guid = String::from_utf16(&buffer[..bytes as usize / 2 - 1])
        .map_err(|_| "MachineGuid is not UTF-16")?;
    let digest = sha256(format!("godplays-hwid-v1\n{guid}\n{serial:08X}\n").as_bytes())?;
    Ok(hex(&digest))
}

pub fn executable_path() -> Result<PathBuf, String> {
    std::env::current_exe().map_err(|error| format!("locate executable: {error}"))
}

#[cfg(not(feature = "builder"))]
pub fn storage_directory() -> Result<PathBuf, String> {
    let mut buffer = std::ptr::null_mut();
    let code = unsafe {
        windows_sys::Win32::UI::Shell::SHGetKnownFolderPath(
            &windows_sys::Win32::UI::Shell::FOLDERID_Documents,
            windows_sys::Win32::UI::Shell::KF_FLAG_DEFAULT as u32,
            std::ptr::null_mut(),
            &mut buffer,
        )
    };
    if code != 0 || buffer.is_null() {
        return Err(format!("cannot resolve Documents: HRESULT 0x{code:08X}"));
    }
    let length = (0..MAX_PATH as usize)
        .position(|index| unsafe { *buffer.add(index) } == 0)
        .ok_or_else(|| "Documents path is too long".to_owned());
    let path = length.map(|length| {
        PathBuf::from(String::from_utf16_lossy(unsafe {
            std::slice::from_raw_parts(buffer, length)
        }))
    });
    unsafe { windows_sys::Win32::System::Com::CoTaskMemFree(buffer.cast()) };
    let directory = path?.join("godplays");
    fs::create_dir_all(&directory)
        .map_err(|error| format!("create Documents\\godplays: {error}"))?;
    Ok(directory)
}

fn data_directories(executable: &Path) -> Vec<PathBuf> {
    let mut directories = Vec::new();
    if let Some(directory) = executable.parent() {
        directories.push(directory.to_path_buf());
    }
    directories
}

pub fn enforce() -> Result<(), String> {
    let executable = executable_path()?;
    #[cfg(not(feature = "builder"))]
    let mut directories = data_directories(&executable);
    #[cfg(feature = "builder")]
    let directories = data_directories(&executable);
    #[cfg(not(feature = "builder"))]
    if let Ok(directory) = storage_directory() {
        if !directories.contains(&directory) {
            directories.push(directory);
        }
    }
    enforce_with_data_directories(&executable, &directories)
}

pub fn enforce_with_data_directories(
    executable: &Path,
    directories: &[PathBuf],
) -> Result<(), String> {
    let executable = executable.to_path_buf();
    if let Ok(bytes) = fs::read(&executable) {
        if let Some(text) = embedded_license(&bytes) {
            let signed_bytes = payload_format::executable_without_license(&bytes);
            // A standalone client may carry its own embedded license; a loader
            // carries a signed PE payload. Do not require a loader trailer here.
            let _ = payload_format::extract_loader_payload(signed_bytes);
            return check_bytes(text, signed_bytes, PUBLIC_KEY_B64, None, &hwid()?);
        }
    }
    let license_path = directories
        .iter()
        .map(|directory| directory.join(LICENSE_FILE))
        .find(|path| path.is_file())
        .ok_or_else(|| {
            format!(
                "license not found beside executable or in Documents\\godplays ({LICENSE_FILE})"
            )
        })?;
    let revocation_path = directories
        .iter()
        .map(|directory| directory.join(REVOCATION_FILE))
        .find(|path| path.is_file());
    let options = Options {
        executable: Some(executable),
        revocation_file: revocation_path,
        ..Options::default()
    };
    enforce_with_options(&license_path, &options)
}

pub fn enforce_with_options(license_path: &Path, options: &Options) -> Result<(), String> {
    let text = fs::read_to_string(license_path)
        .map_err(|error| format!("read license {}: {error}", license_path.display()))?;
    let executable = options
        .executable
        .clone()
        .map_or_else(executable_path, Ok)?;
    let public = options.public_key.as_deref().unwrap_or(PUBLIC_KEY_B64);
    check_text(
        &text,
        &executable,
        public,
        options.revocation_file.as_deref(),
    )
}

fn check_text(
    text: &str,
    executable: &Path,
    public_key: &str,
    revocation_file: Option<&Path>,
) -> Result<(), String> {
    let bytes =
        fs::read(executable).map_err(|error| format!("read {}: {error}", executable.display()))?;
    check_bytes(text, &bytes, public_key, revocation_file, &hwid()?)
}

#[cfg(feature = "builder")]
pub fn check_text_for_builder(
    text: &str,
    signed_bytes: &[u8],
    options: &Options,
    expected_hwid: &str,
) -> Result<(), String> {
    check_bytes(
        text,
        signed_bytes,
        options.public_key.as_deref().unwrap_or(PUBLIC_KEY_B64),
        options.revocation_file.as_deref(),
        expected_hwid,
    )
}

fn check_bytes(
    text: &str,
    signed_bytes: &[u8],
    public_key: &str,
    revocation_file: Option<&Path>,
    expected_hwid: &str,
) -> Result<(), String> {
    let (license, signature) = parse(text)?;
    verify_payload(&payload(&license)?, &base64_decode(&signature)?, public_key)?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "system clock is before 1970")?
        .as_secs();
    if license.expires <= now {
        return Err("license has expired".into());
    }
    if license.hwid != expected_hwid {
        return Err("license belongs to a different machine".into());
    }
    if license.sha256 != hex(&hash_bytes(signed_bytes)?) {
        return Err("license does not match this executable".into());
    }
    if let Some(path) = revocation_file {
        let revoked = fs::read_to_string(path)
            .map_err(|error| format!("read revocation list {}: {error}", path.display()))?;
        check_revocation(&revoked, license.license_id.as_deref(), public_key)?;
    }
    Ok(())
}

/// Revocation file is signed by the same key, expires with the license fields,
/// and lists revoked license IDs on separate `#` comment-tolerant lines.
#[cfg(any(test, feature = "builder"))]
pub fn sign_revocations(ids: &[String], expires: u64, private_key: &str) -> Result<String, String> {
    if ids
        .iter()
        .any(|id| !valid_id(id) || id.is_empty() || id.len() > 64)
    {
        return Err("invalid revocation ID".into());
    }
    if expires == 0 || expires > 4_102_444_800 {
        return Err("invalid revocation expiry".into());
    }
    let mut payload = format!("GODPLAYS-REVOCATIONS-V1\nexpires={expires}\n");
    for id in ids {
        payload.push_str(id);
        payload.push('\n');
    }
    let signature = sign_payload(payload.as_bytes(), private_key)?;
    Ok(format!("{payload}signature={signature}\n"))
}

fn check_revocation(text: &str, license_id: Option<&str>, public_key: &str) -> Result<(), String> {
    let Some(signature_line) = text.lines().rev().find(|line| !line.trim().is_empty()) else {
        return Err("revocation list is empty".into());
    };
    let Some(signature) = signature_line.strip_prefix("signature=") else {
        return Err("revocation list signature is missing".into());
    };
    let payload_length = text
        .len()
        .checked_sub(signature_line.len() + 1)
        .ok_or("revocation list is malformed")?;
    let payload = text
        .get(..payload_length)
        .ok_or("revocation list is malformed")?;
    if payload.len() > 65536 || !payload.starts_with("GODPLAYS-REVOCATIONS-V1\n") {
        return Err("revocation list is malformed".into());
    }
    verify_payload(payload.as_bytes(), &base64_decode(signature)?, public_key)?;
    let expires = payload
        .lines()
        .find_map(|line| line.strip_prefix("expires="))
        .ok_or("revocation list expiry is missing")?
        .parse::<u64>()
        .map_err(|_| "revocation list expiry is invalid")?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "system clock is before 1970")?
        .as_secs();
    if expires <= now {
        return Err("revocation list has expired".into());
    }
    if let Some(id) = license_id {
        for line in payload.lines().skip(1) {
            let entry = line.trim();
            if !entry.is_empty()
                && !entry.starts_with('#')
                && !entry.starts_with("expires=")
                && entry == id
            {
                return Err("license has been revoked".into());
            }
        }
    }
    Ok(())
}

pub fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut text = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        text.push(DIGITS[(byte >> 4) as usize] as char);
        text.push(DIGITS[(byte & 15) as usize] as char);
    }
    text
}

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64_encode(data: &[u8]) -> String {
    let mut output = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let value = ((chunk[0] as u32) << 16)
            | ((chunk.get(1).copied().unwrap_or(0) as u32) << 8)
            | chunk.get(2).copied().unwrap_or(0) as u32;
        for index in 0..4 {
            if index == 3 && chunk.len() < 3 || index == 2 && chunk.len() < 2 {
                output.push('=');
            } else {
                output.push(BASE64[((value >> (18 - 6 * index)) & 63) as usize] as char);
            }
        }
    }
    output
}

pub fn base64_decode(text: &str) -> Result<Vec<u8>, String> {
    if text.is_empty() {
        return Ok(Vec::new());
    }
    if text.len() % 4 != 0 {
        return Err("invalid base64 length".into());
    }
    let bytes = text.as_bytes();
    let padding = if bytes.ends_with(b"==") {
        2
    } else if bytes.ends_with(b"=") {
        1
    } else {
        0
    };
    if bytes[..bytes.len() - padding].contains(&b'=') {
        return Err("invalid base64 padding".into());
    }
    let mut output = Vec::with_capacity(text.len() / 4 * 3);
    for (index, chunk) in bytes.chunks_exact(4).enumerate() {
        let last = index + 1 == bytes.len() / 4;
        let mut value = 0_u32;
        for (position, &byte) in chunk.iter().enumerate() {
            let digit = if last && position >= 4 - padding {
                0
            } else {
                BASE64
                    .iter()
                    .position(|&candidate| candidate == byte)
                    .ok_or("invalid base64 character")? as u32
            };
            value = (value << 6) | digit;
        }
        output.push((value >> 16) as u8);
        if !last || padding < 2 {
            output.push((value >> 8) as u8);
        }
        if !last || padding == 0 {
            output.push(value as u8);
        }
    }
    if base64_encode(&output) != text {
        return Err("non-canonical base64".into());
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> License {
        License {
            hwid: "11".repeat(32),
            sha256: "22".repeat(32),
            expires: 4_000_000_000,
            license_id: Some("license-test".into()),
        }
    }

    #[test]
    fn signature_round_trip_and_tamper_rejection() {
        let (private, public) = generate_keypair().unwrap();
        let text = sign(&sample(), &private).unwrap();
        let (parsed, signature) = parse(&text).unwrap();
        assert_eq!(parsed, sample());
        verify_payload(
            &payload(&parsed).unwrap(),
            &base64_decode(&signature).unwrap(),
            &public,
        )
        .unwrap();
        let tampered = text.replace("license-test", "license-tesu");
        let (parsed, signature) = parse(&tampered).unwrap();
        assert!(verify_payload(
            &payload(&parsed).unwrap(),
            &base64_decode(&signature).unwrap(),
            &public
        )
        .is_err());
        let (other_private, _) = generate_keypair().unwrap();
        let (parsed, signature) = parse(&sign(&sample(), &other_private).unwrap()).unwrap();
        assert!(verify_payload(
            &payload(&parsed).unwrap(),
            &base64_decode(&signature).unwrap(),
            &public
        )
        .is_err());
    }

    #[test]
    fn hwid_is_stable_sha256() {
        let first = hwid().unwrap();
        assert_eq!(first, hwid().unwrap());
        assert!(valid_digest(&first));
    }

    #[test]
    fn expiry_machine_and_executable_binding_are_enforced() {
        let (private, public) = generate_keypair().unwrap();
        let executable = executable_path().unwrap();
        let mut license = License {
            hwid: hwid().unwrap(),
            sha256: hex(&hash_file(&executable).unwrap()),
            expires: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs()
                + 60,
            license_id: Some("offline".into()),
        };
        let check = |license: &License| {
            check_text(
                &sign(license, &private).unwrap(),
                &executable,
                &public,
                None,
            )
        };
        check(&license).unwrap();
        license.expires = 1;
        assert!(check(&license).unwrap_err().contains("expired"));
        license.expires = 4_000_000_000;
        license.hwid = "00".repeat(32);
        assert!(check(&license).unwrap_err().contains("different machine"));
        license.hwid = hwid().unwrap();
        license.sha256 = "00".repeat(32);
        assert!(check(&license).is_err());
    }

    #[test]
    fn embedded_license_hashes_only_the_signed_prefix() {
        let (private, public) = generate_keypair().unwrap();
        let mut bytes = b"loader and embedded client with payload trailer".to_vec();
        let mut license = sample();
        license.hwid = hwid().unwrap();
        license.sha256 = hex(&hash_bytes(&bytes).unwrap());
        let text = sign(&license, &private).unwrap();
        payload_format::append_embedded_license(&mut bytes, &text).unwrap();
        let prefix = payload_format::executable_without_license(&bytes);
        check_bytes(
            embedded_license(&bytes).unwrap(),
            prefix,
            &public,
            None,
            &hwid().unwrap(),
        )
        .unwrap();

        let mut tampered = bytes.clone();
        tampered[0] ^= 1;
        let prefix = payload_format::executable_without_license(&tampered);
        assert!(check_bytes(
            embedded_license(&tampered).unwrap(),
            prefix,
            &public,
            None,
            &hwid().unwrap()
        )
        .is_err());
        assert!(check_bytes(
            embedded_license(&bytes).unwrap(),
            prefix,
            &public,
            None,
            &"00".repeat(32)
        )
        .unwrap_err()
        .contains("different machine"));
        assert_ne!(hash_bytes(&bytes).unwrap(), hash_bytes(prefix).unwrap());
    }

    #[test]
    fn parser_revocations_and_base64_are_strict() {
        let (private, public) = generate_keypair().unwrap();
        let valid = sign(&sample(), &private).unwrap();
        assert!(parse(&valid.replace("hwid=", "hwid =")).is_err());
        assert!(parse(&valid.replace("expires=4000000000", "expires=abc")).is_err());
        assert!(parse(&valid.replace("signature=", "unknown=")).is_err());
        assert!(parse(&format!("{valid}hwid={}", "33".repeat(32))).is_err());
        assert!(parse(&valid.replace("id=license-test", "id=bad id")).is_err());
        assert!(parse(&valid.replace(&"22".repeat(32), &"AA".repeat(32))).is_err());
        assert!(parse("").is_err());
        let revoked = sign_revocations(&["license-test".into()], 4_000_000_000, &private).unwrap();
        assert!(check_revocation(&revoked, Some("other"), &public).is_ok());
        assert!(check_revocation(&revoked, Some("license-test"), &public)
            .unwrap_err()
            .contains("revoked"));
        assert!(check_revocation(
            &revoked.replace("license-test", "license-tesu"),
            Some("other"),
            &public
        )
        .is_err());
        assert!(
            check_revocation(&sign_revocations(&[], 1, &private).unwrap(), None, &public).is_err()
        );
        for bytes in [b"".as_slice(), b"a", b"ab", b"abc", &[0, 255, 128]] {
            let encoded = base64_encode(bytes);
            if bytes.is_empty() {
                assert!(encoded.is_empty());
                assert!(base64_decode(&encoded).unwrap().is_empty());
                continue;
            }
            assert_eq!(base64_decode(&encoded).unwrap(), bytes);
        }
        assert!(base64_decode("A").is_err());
        assert!(base64_decode("AA=A").is_err());
        assert!(base64_decode("AB==").is_err());
    }
}
