//! Small PE64 image mapper for the builder-produced loader.
// The same module is compiled into two binaries with different entry points.
#![allow(dead_code)]
//! The client bytes are embedded as-is; no unpacked executable is written.

use std::{
    ffi::{c_void, CStr},
    mem::{size_of, size_of_val},
    ptr::{copy_nonoverlapping, null, null_mut},
    slice,
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, GetLastError, MAX_PATH, WAIT_FAILED},
    System::{
        Diagnostics::Debug::{
            AddVectoredExceptionHandler, RtlAddFunctionTable, CONTEXT, EXCEPTION_POINTERS,
            IMAGE_NT_HEADERS64, IMAGE_RUNTIME_FUNCTION_ENTRY, IMAGE_SCN_MEM_EXECUTE,
            IMAGE_SCN_MEM_READ, IMAGE_SCN_MEM_WRITE, IMAGE_SECTION_HEADER,
        },
        LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW},
        Memory::{
            VirtualAlloc, VirtualFree, VirtualProtect, MEM_COMMIT, MEM_RELEASE, MEM_RESERVE,
            PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE, PAGE_NOACCESS, PAGE_READONLY,
            PAGE_READWRITE,
        },
        SystemServices::{
            IMAGE_BASE_RELOCATION, IMAGE_DOS_HEADER, IMAGE_IMPORT_DESCRIPTOR,
            IMAGE_REL_BASED_ABSOLUTE, IMAGE_REL_BASED_DIR64,
        },
        Threading::{CreateThread, GetExitCodeThread, WaitForSingleObject, INFINITE},
        WindowsProgramming::IMAGE_THUNK_DATA64,
    },
};

const MZ: u16 = 0x5a4d;
const PE: u32 = 0x4550;
const AMD64: u16 = 0x8664;
const OPTIONAL64: u16 = 0x20b;
const BASERELOC: usize = 5;
const IMPORT: usize = 1;
const EXCEPTION: usize = 3;
const TLS: usize = 9;
const MAX_IMAGE_SIZE: usize = 256 * 1024 * 1024;
const EXCEPTION_CONTINUE_SEARCH: i32 = 0;

struct ClientThread {
    base: *mut u8,
    image: Image,
}

unsafe extern "system" fn client_thread_entry(parameter: *mut c_void) -> u32 {
    let context = Box::from_raw(parameter.cast::<ClientThread>());
    let entry: unsafe extern "C" fn() -> i32 =
        std::mem::transmute(context.base.add(context.image.entry as usize));
    log_loader_panic("mapped loader: entering CRT on client thread\n");
    entry() as u32
}

static mut MAPPED_BASE: *mut u8 = null_mut();
static mut MAPPED_SIZE: usize = 0;

unsafe extern "system" fn mapped_exception_filter(info: *mut EXCEPTION_POINTERS) -> i32 {
    if info.is_null() {
        return EXCEPTION_CONTINUE_SEARCH;
    }
    let record = (*info).ExceptionRecord;
    let context = (*info).ContextRecord.cast::<CONTEXT>();
    if record.is_null() || context.is_null() {
        return EXCEPTION_CONTINUE_SEARCH;
    }
    let code = (*record).ExceptionCode;
    let address = (*record).ExceptionAddress;
    let base = MAPPED_BASE;
    let size = MAPPED_SIZE;
    let in_image = !base.is_null()
        && (address as usize) >= base as usize
        && (address as usize) < base as usize + size;
    let offset = (address as usize).wrapping_sub(base as usize);
    let message = format!(
        "mapped exception 0x{code:08X} at {address:p} (base {base:p}, size 0x{size:X}, \
in_image={in_image}, image_offset=0x{offset:X}) RIP={:#X} RSP={:#X} RBP={:#X}\n",
        (*context).Rip,
        (*context).Rsp,
        (*context).Rbp,
    );
    log_loader_panic(&message);
    // This handler must not resume faulting instructions. Leave the original
    // exception and its code intact for Windows Error Reporting and callers.
    EXCEPTION_CONTINUE_SEARCH
}

fn log_loader_panic(message: &str) {
    use std::io::Write;
    let Some(directory) = std::env::var_os("USERPROFILE")
        .map(std::path::PathBuf::from)
        .map(|home| home.join("Documents").join("godplays"))
    else {
        return;
    };
    let _ = std::fs::create_dir_all(&directory);
    let path = directory.join("loader-panic.log");
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = file.write_all(message.as_bytes());
    }
}

fn checked(bytes: &[u8], offset: usize, size: usize) -> Result<usize, String> {
    offset
        .checked_add(size)
        .filter(|end| *end <= bytes.len())
        .map(|_| offset)
        .ok_or_else(|| "payload has a truncated PE structure".to_owned())
}

fn u16_at(bytes: &[u8], offset: usize) -> Result<u16, String> {
    checked(bytes, offset, 2)?;
    Ok(u16::from_le_bytes(
        bytes[offset..offset + 2].try_into().unwrap(),
    ))
}

fn u32_at(bytes: &[u8], offset: usize) -> Result<u32, String> {
    checked(bytes, offset, 4)?;
    Ok(u32::from_le_bytes(
        bytes[offset..offset + 4].try_into().unwrap(),
    ))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Section {
    pub raw_offset: u32,
    pub raw_size: u32,
    pub virtual_address: u32,
    pub virtual_size: u32,
    pub characteristics: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Image {
    pub preferred_base: u64,
    pub entry: u32,
    pub size: usize,
    pub headers_size: usize,
    pub section_table: usize,
    pub sections: Vec<Section>,
    pub directories: [(u32, u32); 16],
}

pub fn parse(bytes: &[u8]) -> Result<Image, String> {
    let dos = checked(bytes, 0, size_of::<IMAGE_DOS_HEADER>())?;
    let dos = unsafe { &*(bytes.as_ptr().add(dos).cast::<IMAGE_DOS_HEADER>()) };
    if dos.e_magic != MZ {
        return Err("payload is not an MZ executable".into());
    }
    let nt = usize::try_from(dos.e_lfanew)
        .ok()
        .filter(|offset| *offset >= size_of::<IMAGE_DOS_HEADER>())
        .ok_or_else(|| "invalid PE header offset".to_owned())?;
    checked(bytes, nt, size_of::<IMAGE_NT_HEADERS64>())?;
    if u32_at(bytes, nt)? != PE {
        return Err("payload has no PE signature".into());
    }
    let file = nt + 4;
    if u16_at(bytes, file)? != AMD64
        || u16_at(bytes, file + 4)? == 0
        || u16_at(bytes, file + 16)? as usize != size_of::<IMAGE_NT_HEADERS64>() - 24
    {
        return Err("payload must be a PE64 executable with a complete optional header".into());
    }
    let optional = file + 20;
    let headers = unsafe { &*(bytes.as_ptr().add(nt).cast::<IMAGE_NT_HEADERS64>()) };
    let optional_ref = &headers.OptionalHeader;
    if u16_at(bytes, optional)? != OPTIONAL64 || optional_ref.Subsystem != 2 {
        return Err("payload must be an x86-64 GUI executable".into());
    }
    let image_size = optional_ref.SizeOfImage as usize;
    let headers_size = optional_ref.SizeOfHeaders as usize;
    if image_size == 0
        || image_size > MAX_IMAGE_SIZE
        || image_size % 0x1000 != 0
        || headers_size == 0
        || headers_size > image_size
        || headers_size > bytes.len()
    {
        return Err("payload has invalid image or header sizes".into());
    }
    if optional_ref.NumberOfRvaAndSizes < 16 {
        return Err("payload has too few data directories".into());
    }
    let section_table = optional + size_of_val(optional_ref);
    let section_count = u16_at(bytes, file + 2)? as usize;
    checked(
        bytes,
        section_table,
        section_count
            .checked_mul(size_of::<IMAGE_SECTION_HEADER>())
            .ok_or_else(|| "section table overflow".to_owned())?,
    )?;
    let mut sections = Vec::with_capacity(section_count);
    let mut occupied = vec![false; image_size];
    for index in 0..section_count {
        let offset = section_table + index * size_of::<IMAGE_SECTION_HEADER>();
        let section = unsafe { &*(bytes.as_ptr().add(offset).cast::<IMAGE_SECTION_HEADER>()) };
        let virtual_size = unsafe { section.Misc.VirtualSize };
        if section.SizeOfRawData != 0 {
            checked(
                bytes,
                section.PointerToRawData as usize,
                section.SizeOfRawData as usize,
            )?;
        }
        let size = virtual_size.max(section.SizeOfRawData) as usize;
        image_range(image_size, section.VirtualAddress as usize, size)?;
        if (section.VirtualAddress as usize) < headers_size
            || occupied[section.VirtualAddress as usize..section.VirtualAddress as usize + size]
                .iter()
                .any(|used| *used)
        {
            return Err("payload sections overlap or enter PE headers".into());
        }
        occupied[section.VirtualAddress as usize..section.VirtualAddress as usize + size]
            .fill(true);
        sections.push(Section {
            raw_offset: section.PointerToRawData,
            raw_size: section.SizeOfRawData,
            virtual_address: section.VirtualAddress,
            virtual_size,
            characteristics: section.Characteristics,
        });
    }
    let mut directories = [(0, 0); 16];
    for (index, directory) in directories.iter_mut().enumerate() {
        *directory = (
            optional_ref.DataDirectory[index].VirtualAddress,
            optional_ref.DataDirectory[index].Size,
        );
    }
    for &(rva, size) in &directories {
        if size != 0 {
            image_range(image_size, rva as usize, size as usize)?;
        }
    }
    Ok(Image {
        preferred_base: optional_ref.ImageBase,
        entry: optional_ref.AddressOfEntryPoint,
        size: image_size,
        headers_size,
        section_table,
        sections,
        directories,
    })
}

fn image_range(image_size: usize, offset: usize, size: usize) -> Result<(), String> {
    offset
        .checked_add(size)
        .filter(|end| *end <= image_size)
        .map(|_| ())
        .ok_or_else(|| "payload references memory outside its image".into())
}

pub fn append_loader_payload(loader: &mut Vec<u8>, client: &[u8]) -> Result<(), String> {
    parse(client)?;
    let pe_offset = u32_at(loader, 0x3c)? as usize;
    let section_count = u16_at(loader, pe_offset + 6)? as usize;
    let optional = pe_offset + 24;
    if u16_at(loader, optional)? != OPTIONAL64 {
        return Err("loader must be PE64".into());
    }
    let directory_count = u32_at(loader, optional + 108)? as usize;
    if directory_count < 5 {
        return Err("loader has no security data directory".into());
    }
    let security = optional + 112 + 4 * 8;
    if u32_at(loader, security)? != 0 || u32_at(loader, security + 4)? != 0 {
        return Err("signed loaders are not supported: append before Authenticode signing".into());
    }
    let section_table = optional + u16_at(loader, pe_offset + 20)? as usize;
    let mut file_end = 0_usize;
    for index in 0..section_count {
        let offset = section_table + index * size_of::<IMAGE_SECTION_HEADER>();
        file_end = file_end.max(
            (u32_at(loader, offset + 20)? as usize)
                .checked_add(u32_at(loader, offset + 16)? as usize)
                .ok_or_else(|| "loader section overflow".to_owned())?,
        );
    }
    if file_end > loader.len() {
        return Err("loader has truncated sections".into());
    }
    // Keep any existing overlay; the client is appended after it.
    let aligned = (loader.len() + 7) & !7;
    let offset = aligned;
    loader.resize(aligned, 0);
    loader.extend_from_slice(client);
    let trailer_size = (size_of::<u64>() * 2) as u32;
    let last = loader.len();
    loader.resize(last + trailer_size as usize, 0);
    loader[last..last + 8].copy_from_slice(&(offset as u64).to_le_bytes());
    loader[last + 8..].copy_from_slice(&(client.len() as u64).to_le_bytes());
    u32_write(loader, security, offset as u32)?;
    u32_write(loader, security + 4, (client.len() as u32) + trailer_size)?;
    // Not an Authenticode signature: payload bytes start immediately after the
    // loader, while a certificate table starts with its own length header.
    Ok(())
}

/// The license is kept outside the client PE, after its memory-loader trailer.
/// The license's SHA-256 covers every preceding byte, so it cannot change its
/// own hash by being attached. No new PE section or encryption is introduced.
pub const LICENSE_MAGIC: &[u8; 23] = b"GODPLAYS-EMBEDDED-LIC\0\x01";

pub fn append_embedded_license(bytes: &mut Vec<u8>, license: &str) -> Result<(), String> {
    if embedded_license(bytes).is_some() {
        return Err("an embedded license is already present".into());
    }
    if license.len() > 8192 || !license.is_ascii() {
        return Err("embedded license is malformed".into());
    }
    bytes.extend_from_slice(license.as_bytes());
    bytes.extend_from_slice(&(license.len() as u32).to_le_bytes());
    bytes.extend_from_slice(LICENSE_MAGIC);
    Ok(())
}

pub fn executable_without_license(bytes: &[u8]) -> &[u8] {
    embedded_license(bytes).map_or(bytes, |license| {
        &bytes[..bytes.len() - license.len() - LICENSE_MAGIC.len() - 4]
    })
}

pub fn embedded_license(bytes: &[u8]) -> Option<&[u8]> {
    let trailer = bytes.len().checked_sub(LICENSE_MAGIC.len() + 4)?;
    if bytes.get(trailer + 4..)? != LICENSE_MAGIC {
        return None;
    }
    let length = u32::from_le_bytes(bytes.get(trailer..trailer + 4)?.try_into().ok()?) as usize;
    bytes.get(trailer.checked_sub(length)?..trailer)
}

fn u32_write(bytes: &mut [u8], offset: usize, value: u32) -> Result<(), String> {
    checked(bytes, offset, 4)?;
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    Ok(())
}

/// Recover the payload from the loader's final 16-byte offset/length trailer.
/// This is not a certificate parser, so an ordinary signed EXE is not accepted.
pub fn extract_loader_payload(loader: &[u8]) -> Result<&[u8], String> {
    if loader.len() < 16 {
        return Err("loader is too short".into());
    }
    let last = loader.len() - 16;
    let offset = u64::from_le_bytes(loader[last..last + 8].try_into().unwrap()) as usize;
    let length = u64::from_le_bytes(loader[last + 8..].try_into().unwrap()) as usize;
    if offset == 0 || length == 0 || offset.checked_add(length) != Some(last) {
        return Err("loader has no valid embedded payload trailer".into());
    }
    let pe_offset = usize::try_from(u32_at(loader, 0x3c)?)
        .map_err(|_| "loader has an invalid PE offset".to_owned())?;
    let optional = pe_offset + 24;
    let security = optional + 112 + 4 * 8;
    if u32_at(loader, security)? as usize != offset
        || u32_at(loader, security + 4)? as usize != loader.len() - offset
    {
        return Err("embedded payload directory does not match its trailer".into());
    }
    parse(&loader[offset..last])?;
    Ok(&loader[offset..last])
}

pub unsafe fn run_embedded() -> Result<(), String> {
    let module = GetModuleHandleW(null());
    if module.is_null() {
        return Err(format!("GetModuleHandleW failed: {}", GetLastError()));
    }
    // Only the loader itself is read; no unpacked client file is created.
    let mut path = [0_u16; MAX_PATH as usize];
    let length = windows_sys::Win32::System::LibraryLoader::GetModuleFileNameW(
        module,
        path.as_mut_ptr(),
        path.len() as u32,
    );
    if length == 0 || length as usize >= path.len() {
        return Err("cannot determine loader path".into());
    }
    let file = std::fs::read(String::from_utf16_lossy(&path[..length as usize]))
        .map_err(|error| format!("read loader payload: {error}"))?;
    let payload = extract_loader_payload(executable_without_license(&file))?;
    run(payload)
}

pub unsafe fn run(bytes: &[u8]) -> Result<(), String> {
    log_loader_panic("mapped loader: start\n");
    let image = parse(bytes)?;
    let allocation = VirtualAlloc(
        null_mut(),
        image.size,
        MEM_COMMIT | MEM_RESERVE,
        PAGE_READWRITE,
    );
    let base = allocation;
    if base.is_null() {
        return Err(format!("VirtualAlloc failed: {}", GetLastError()));
    }
    MAPPED_BASE = base.cast();
    MAPPED_SIZE = image.size;
    log_loader_panic(&format!(
        "mapped loader: base={base:p} size=0x{:X} entry=0x{:X}\n",
        image.size, image.entry
    ));
    let handler = AddVectoredExceptionHandler(1, Some(mapped_exception_filter));
    if handler.is_null() {
        return Err("AddVectoredExceptionHandler failed".into());
    }
    let result = map_at(base.cast(), &image, bytes);
    if let Err(error) = result {
        VirtualFree(base, 0, MEM_RELEASE);
        return Err(error);
    }
    log_loader_panic("mapped loader: sections copied\n");
    relocate(base.cast(), &image, image.preferred_base)?;
    log_loader_panic("mapped loader: relocations applied\n");
    resolve_imports(base.cast(), &image)?;
    log_loader_panic("mapped loader: imports resolved\n");
    register_tls(base.cast(), &image)?;
    log_loader_panic("mapped loader: static TLS registered\n");
    protect_sections(base.cast(), &image)?;
    log_loader_panic("mapped loader: sections protected\n");
    register_exceptions(base.cast(), &image)?;
    log_loader_panic("mapped loader: exception table registered\n");
    // This is the MSVC CRT entry (__security_init_cookie followed by
    // __scrt_common_main_seh), not WinMain or a thread-start routine. Invoke
    // it with its actual no-argument signature on a fresh native thread, where
    // the loader's Rust current-thread state is not installed.
    let context = Box::into_raw(Box::new(ClientThread {
        base: base.cast(),
        image,
    }));
    let thread = CreateThread(
        null_mut(),
        0,
        Some(client_thread_entry),
        context.cast(),
        0,
        null_mut(),
    );
    if thread.is_null() {
        drop(Box::from_raw(context));
        return Err(format!(
            "CreateThread for mapped client failed: {}",
            GetLastError()
        ));
    }
    let wait = WaitForSingleObject(thread, INFINITE);
    if wait == WAIT_FAILED {
        let error = GetLastError();
        let _ = CloseHandle(thread);
        return Err(format!(
            "WaitForSingleObject on mapped client thread failed: {error}"
        ));
    }
    let mut code = 0_u32;
    if GetExitCodeThread(thread, &mut code) == 0 {
        let error = GetLastError();
        let _ = CloseHandle(thread);
        return Err(format!("GetExitCodeThread failed: {error}"));
    }
    let _ = CloseHandle(thread);
    log_loader_panic(&format!(
        "mapped loader: client thread exited code {code}\n"
    ));
    if code == 0 {
        Ok(())
    } else {
        Err(format!("mapped client exited through CRT with code {code}"))
    }
}

unsafe fn map_at(base: *mut u8, image: &Image, bytes: &[u8]) -> Result<(), String> {
    copy_nonoverlapping(bytes.as_ptr(), base, image.headers_size);
    for section in &image.sections {
        if section.raw_size == 0 {
            continue;
        }
        copy_nonoverlapping(
            bytes.as_ptr().add(section.raw_offset as usize),
            base.add(section.virtual_address as usize),
            section.raw_size as usize,
        );
    }
    Ok(())
}

unsafe fn relocate(base: *mut u8, image: &Image, preferred_base: u64) -> Result<(), String> {
    let (rva, size) = image.directories[BASERELOC];
    if size == 0 {
        return Err("payload cannot be relocated: relocation directory is absent".into());
    }
    let delta = (base as u64).wrapping_sub(preferred_base);
    if delta == 0 {
        return Ok(());
    }
    let mut offset = rva as usize;
    let end = offset + size as usize;
    while offset < end {
        image_range(image.size, offset, size_of::<IMAGE_BASE_RELOCATION>())?;
        let block = &*base.add(offset).cast::<IMAGE_BASE_RELOCATION>();
        let block_size = block.SizeOfBlock as usize;
        if block_size < size_of::<IMAGE_BASE_RELOCATION>()
            || block_size % 2 != 0
            || offset
                .checked_add(block_size)
                .filter(|block_end| *block_end <= end)
                .is_none()
        {
            return Err("invalid base relocation block".into());
        }
        let entries = (block_size - size_of::<IMAGE_BASE_RELOCATION>()) / 2;
        for index in 0..entries {
            let entry = u16::from_le_bytes([
                *base.add(offset + 8 + index * 2),
                *base.add(offset + 9 + index * 2),
            ]);
            let kind = (entry >> 12) as u32;
            if kind == IMAGE_REL_BASED_ABSOLUTE {
                continue;
            }
            if kind != IMAGE_REL_BASED_DIR64 {
                return Err(format!("unsupported PE64 relocation type {kind}"));
            }
            let target = (block.VirtualAddress as usize) + (entry & 0xfff) as usize;
            image_range(image.size, target, 8)?;
            let location = base.add(target).cast::<u64>();
            *location = u64::wrapping_add(*location, delta);
        }
        offset += block_size;
    }
    if offset != end {
        return Err("base relocation directory ends mid-block".into());
    }
    Ok(())
}

unsafe fn resolve_imports(base: *mut u8, image: &Image) -> Result<(), String> {
    let (offset, size) = image.directories[IMPORT];
    let mut offset = offset as usize;
    let end = offset + size as usize;
    let mut libraries = Vec::new();
    while offset < end {
        image_range(image.size, offset, size_of::<IMAGE_IMPORT_DESCRIPTOR>())?;
        let descriptor = &*base.add(offset).cast::<IMAGE_IMPORT_DESCRIPTOR>();
        if descriptor.Name == 0 && descriptor.FirstThunk == 0 {
            break;
        }
        let name = c_string(base, image.size, descriptor.Name as usize)?;
        let wide: Vec<u16> = name
            .to_str()
            .map_err(|_| "import DLL name is not UTF-8".to_owned())?
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let library = LoadLibraryW(wide.as_ptr());
        if library.is_null() {
            return Err(format!(
                "LoadLibraryW({}) failed: {}",
                name.to_string_lossy(),
                GetLastError()
            ));
        }
        libraries.push(library);
        let lookup = unsafe { descriptor.Anonymous.OriginalFirstThunk };
        let lookup = if lookup == 0 {
            descriptor.FirstThunk
        } else {
            lookup
        };
        let mut index = 0_usize;
        loop {
            let thunk_offset = lookup as usize + index * 8;
            image_range(image.size, thunk_offset, 8)?;
            let thunk = &*base.add(thunk_offset).cast::<IMAGE_THUNK_DATA64>();
            let value = unsafe { thunk.u1.AddressOfData };
            if value == 0 {
                break;
            }
            let iat = descriptor.FirstThunk as usize + index * 8;
            image_range(image.size, iat, 8)?;
            let function = if value & (1_u64 << 63) != 0 {
                GetProcAddress(library, (value & 0xffff) as usize as *const u8)
            } else {
                image_range(image.size, value as usize, 2)?;
                let hint_name = base.add(value as usize).add(2).cast();
                GetProcAddress(library, hint_name)
            };
            let function =
                function.ok_or_else(|| format!("missing imported function #{}", index))?;
            *base.add(iat).cast::<usize>() = function as usize;
            index += 1;
        }
        offset += size_of::<IMAGE_IMPORT_DESCRIPTOR>();
    }
    // These DLLs intentionally remain loaded for the lifetime of the process.
    std::mem::forget(libraries);
    Ok(())
}

unsafe fn c_string<'a>(
    base: *mut u8,
    image_size: usize,
    offset: usize,
) -> Result<&'a CStr, String> {
    image_range(image_size, offset, 1)?;
    let tail = slice::from_raw_parts(base.add(offset), image_size - offset);
    CStr::from_bytes_until_nul(tail).map_err(|_| "unterminated import string".into())
}

unsafe fn protect_sections(base: *mut u8, image: &Image) -> Result<(), String> {
    let mut old = 0_u32;
    if VirtualProtect(base.cast(), image.headers_size, PAGE_READONLY, &mut old) == 0 {
        return Err(format!(
            "VirtualProtect(headers) failed: {}",
            GetLastError()
        ));
    }
    for section in &image.sections {
        let size = section.virtual_size.max(section.raw_size) as usize;
        if size == 0 {
            continue;
        }
        let executable = section.characteristics & IMAGE_SCN_MEM_EXECUTE != 0;
        let writable = section.characteristics & IMAGE_SCN_MEM_WRITE != 0;
        let readable = section.characteristics & IMAGE_SCN_MEM_READ != 0;
        let protection = match (executable, writable, readable) {
            (true, true, _) => PAGE_EXECUTE_READWRITE,
            (true, false, _) => PAGE_EXECUTE_READ,
            (false, true, _) => PAGE_READWRITE,
            (false, false, true) => PAGE_READONLY,
            (false, false, false) => PAGE_NOACCESS,
        };
        if VirtualProtect(
            base.add(section.virtual_address as usize).cast(),
            size,
            protection,
            &mut old,
        ) == 0
        {
            return Err(format!(
                "VirtualProtect(section) failed: {}",
                GetLastError()
            ));
        }
    }
    Ok(())
}

unsafe fn register_exceptions(base: *mut u8, image: &Image) -> Result<(), String> {
    let (rva, size) = image.directories[EXCEPTION];
    if size == 0 {
        return Ok(());
    }
    if size as usize % size_of::<IMAGE_RUNTIME_FUNCTION_ENTRY>() != 0 {
        return Err("invalid x64 exception table size".into());
    }
    if RtlAddFunctionTable(
        base.add(rva as usize)
            .cast::<IMAGE_RUNTIME_FUNCTION_ENTRY>(),
        size / size_of::<IMAGE_RUNTIME_FUNCTION_ENTRY>() as u32,
        base as u64,
    ) == 0
    {
        return Err("RtlAddFunctionTable failed".into());
    }
    Ok(())
}

#[repr(C)]
struct TlsDirectory {
    raw_start: u64,
    raw_end: u64,
    index_address: u64,
    callbacks: u64,
    zero_fill: u32,
    characteristics: u32,
}

// LdrpInitializeProcess calls RtlImageDirectoryEntryToData with the TLS
// directory index. Match the instruction operands, not the caller's RVA or
// the call displacement: both change when ntdll is rebuilt. .pdata supplies
// the function boundary, so no guessed backwards offset is needed.
const TLS_DIRECTORY_CALL_PREFIX: [u8; 15] = [
    0x44, 0x8d, 0x46, 0x09, // lea r8d, [rsi + 9]
    0x4c, 0x8d, 0x4c, 0x24, 0x34, // lea r9, [rsp + 0x34]
    0xb2, 0x01, // mov dl, 1
    0x48, 0x8b, 0x49, 0x30, // mov rcx, [rcx + 0x30]
];
const TLS_DIRECTORY_CALL_SUFFIX: [u8; 8] = [
    0x48, 0x8b, 0xd8, // mov rbx, rax
    0x48, 0x85, 0xc0, // test rax, rax
    0x0f, 0x84, // jz ...
];

fn tls_registration_offset(
    text: &[u8],
    text_rva: u32,
    functions: &[u8],
    directory_rva: u32,
) -> Result<u32, String> {
    if functions.len() % size_of::<IMAGE_RUNTIME_FUNCTION_ENTRY>() != 0 {
        return Err("invalid ntdll exception table".into());
    }
    let mut found = None;
    for entry in functions.chunks_exact(size_of::<IMAGE_RUNTIME_FUNCTION_ENTRY>()) {
        let start = u32::from_le_bytes(entry[0..4].try_into().unwrap());
        let end = u32::from_le_bytes(entry[4..8].try_into().unwrap());
        if start >= end {
            return Err("invalid ntdll runtime function range".into());
        }
        let Some(offset) = start.checked_sub(text_rva).map(|rva| rva as usize) else {
            continue;
        };
        if end > text_rva.saturating_add(text.len() as u32) {
            if start < text_rva.saturating_add(text.len() as u32) {
                return Err("invalid ntdll runtime function range".into());
            }
            continue;
        }
        let Some(function) = (end - start)
            .checked_sub(1)
            .and_then(|size| text.get(offset..offset.checked_add(size as usize)?))
        else {
            continue;
        };
        for call in function.windows(TLS_DIRECTORY_CALL_PREFIX.len() + 5) {
            if call[..TLS_DIRECTORY_CALL_PREFIX.len()] != TLS_DIRECTORY_CALL_PREFIX
                || call[TLS_DIRECTORY_CALL_PREFIX.len()] != 0xe8
            {
                continue;
            }
            let call_offset = offset + call.as_ptr() as usize - function.as_ptr() as usize;
            let displacement_offset = call_offset + TLS_DIRECTORY_CALL_PREFIX.len() + 1;
            let displacement = i32::from_le_bytes(
                text[displacement_offset..displacement_offset + 4]
                    .try_into()
                    .unwrap(),
            );
            let next = text_rva as i64 + call_offset as i64 + 20;
            if next + displacement as i64 != directory_rva as i64 {
                continue;
            }
            if text.get(call_offset + 20..call_offset + 28)
                != Some(TLS_DIRECTORY_CALL_SUFFIX.as_slice())
            {
                continue;
            }
            if found.replace(start).is_some() {
                return Err("ambiguous ntdll TLS registration routine".into());
            }
        }
    }
    found.ok_or_else(|| "unsupported ntdll TLS registration call site".into())
}

unsafe fn find_tls_registration(ntdll: *mut u8, directory: usize) -> Result<*const u8, String> {
    let dos = &*ntdll.cast::<IMAGE_DOS_HEADER>();
    if dos.e_magic != MZ {
        return Err("invalid ntdll image".into());
    }
    let headers = ntdll
        .add(dos.e_lfanew as usize)
        .cast::<IMAGE_NT_HEADERS64>();
    if (*headers).Signature != PE
        || (*headers).FileHeader.Machine != AMD64
        || (*headers).OptionalHeader.Magic != OPTIONAL64
        || (*headers).OptionalHeader.NumberOfRvaAndSizes <= EXCEPTION as u32
    {
        return Err("invalid ntdll PE64 headers".into());
    }
    let image_size = (*headers).OptionalHeader.SizeOfImage;
    if !(0x1000..=64 * 1024 * 1024).contains(&image_size)
        || directory < ntdll as usize
        || directory - ntdll as usize >= image_size as usize
    {
        return Err("invalid ntdll export address".into());
    }
    let directory_rva = (directory - ntdll as usize) as u32;
    let exception = (*headers).OptionalHeader.DataDirectory[EXCEPTION];
    if dos.e_lfanew < size_of::<IMAGE_DOS_HEADER>() as i32
        || (dos.e_lfanew as usize)
            .checked_add(size_of::<IMAGE_NT_HEADERS64>())
            .filter(|end| *end <= image_size as usize)
            .is_none()
    {
        return Err("invalid ntdll header range".into());
    }
    let section_count = (*headers).FileHeader.NumberOfSections as usize;
    if section_count == 0 || section_count > 96 {
        return Err("invalid ntdll section count".into());
    }
    let section_table_offset = (dos.e_lfanew as usize)
        .checked_add(4 + 20 + (*headers).FileHeader.SizeOfOptionalHeader as usize)
        .ok_or_else(|| "invalid ntdll section table".to_owned())?;
    let section_table_size = section_count
        .checked_mul(size_of::<IMAGE_SECTION_HEADER>())
        .ok_or_else(|| "invalid ntdll section table size".to_owned())?;
    if section_table_offset
        .checked_add(section_table_size)
        .filter(|end| *end <= image_size as usize)
        .is_none()
    {
        return Err("ntdll section table is outside its image".into());
    }
    let section_table = ntdll
        .add(section_table_offset)
        .cast::<IMAGE_SECTION_HEADER>();
    let mut text_range = None;
    for index in 0..section_count {
        let section = &*section_table.add(index);
        let name_end = section
            .Name
            .iter()
            .position(|byte| *byte == 0)
            .unwrap_or(section.Name.len());
        if &section.Name[..name_end] == b".text" {
            let start = section.VirtualAddress;
            let end = start
                .checked_add(section.Misc.VirtualSize)
                .ok_or_else(|| "invalid ntdll executable section".to_owned())?;
            if start < image_size && end <= image_size {
                text_range = Some((start, end));
            }
            break;
        }
    }
    let (text_start, text_end) =
        text_range.ok_or_else(|| "ntdll has no executable .text section".to_owned())?;
    if exception.Size as usize % size_of::<IMAGE_RUNTIME_FUNCTION_ENTRY>() != 0 {
        return Err("invalid ntdll exception table".into());
    }
    exception
        .VirtualAddress
        .checked_add(exception.Size)
        .filter(|end| *end <= image_size)
        .ok_or_else(|| "invalid ntdll exception table range".to_owned())?;
    let offset = tls_registration_offset(
        slice::from_raw_parts(
            ntdll.add(text_start as usize),
            (text_end - text_start) as usize,
        ),
        text_start,
        slice::from_raw_parts(
            ntdll.add(exception.VirtualAddress as usize),
            exception.Size as usize,
        ),
        directory_rva,
    )?;
    Ok(ntdll.add(offset as usize))
}

/// Register the mapped image's static TLS with the native Windows loader.
/// RtlAddFunctionTable only registers unwind information; it does not create
/// the per-thread blocks that Rust accesses through GS:[0x58].
unsafe fn register_tls(base: *mut u8, image: &Image) -> Result<(), String> {
    let (rva, size) = image.directories[TLS];
    if size == 0 {
        return Ok(());
    }
    if rva == 0 {
        return Err("payload has a null TLS directory address".into());
    }
    if size as usize != size_of::<TlsDirectory>() {
        return Err("payload has an invalid TLS directory".into());
    }
    let tls = &*base.add(rva as usize).cast::<TlsDirectory>();
    for (address, field_size) in [
        (tls.index_address, 4_usize),
        (tls.raw_start, 1),
        (tls.raw_end, 1),
    ] {
        let offset = (address as usize)
            .checked_sub(base as usize)
            .ok_or_else(|| "payload TLS address is outside its image".to_owned())?;
        image_range(image.size, offset, field_size)?;
    }
    let raw_start_offset = (tls.raw_start as usize)
        .checked_sub(base as usize)
        .ok_or_else(|| "payload TLS raw start is outside its image".to_owned())?;
    let raw_size = (tls.raw_end as usize)
        .checked_sub(tls.raw_start as usize)
        .and_then(|size| size.checked_add(tls.zero_fill as usize))
        .ok_or_else(|| "payload TLS raw-data size overflow".to_owned())?;
    if raw_size != 0 {
        image_range(image.size, raw_start_offset, raw_size)?;
    }
    if tls.raw_end < tls.raw_start {
        return Err("payload has invalid TLS raw-data addresses".into());
    }
    if tls.callbacks != 0 {
        let callbacks = (tls.callbacks as usize)
            .checked_sub(base as usize)
            .ok_or_else(|| "payload TLS callbacks are outside its image".to_owned())?;
        image_range(image.size, callbacks, 8)?;
    }

    let ntdll_name: Vec<u16> = "ntdll.dll\0".encode_utf16().collect();
    let ntdll = GetModuleHandleW(ntdll_name.as_ptr());
    if ntdll.is_null() {
        return Err("GetModuleHandleW(ntdll) failed".into());
    }
    let directory = GetProcAddress(ntdll, c"RtlImageDirectoryEntryToData".as_ptr().cast())
        .ok_or_else(|| "RtlImageDirectoryEntryToData is unavailable".to_owned())?;
    // This private routine is located through its exported callee and the
    // runtime-function table. An unknown or ambiguous instruction sequence
    // must still abort rather than turn into an unchecked indirect call.
    let start = find_tls_registration(ntdll.cast(), directory as usize)?;
    type HandleTlsData = unsafe extern "system" fn(*mut c_void) -> i32;
    let register: HandleTlsData = std::mem::transmute(start);
    // Minimal LDR_DATA_TABLE_ENTRY fields consumed by this ntdll routine.
    // It allocates the native TLS index, updates existing threads, and links
    // the module into the loader's list used when new threads are created.
    // The native loader keeps this module pointer in its TLS list. Pin it for
    // the rest of the process: returning from this function must not leave a
    // dangling pointer for threads created after the client has started.
    #[repr(C, align(16))]
    struct SyntheticLdrEntry([u8; 0x200]);
    let mut entry = Box::new(SyntheticLdrEntry([0; 0x200]));
    std::ptr::write_unaligned(entry.0.as_mut_ptr().add(0x30).cast::<*mut u8>(), base);
    std::ptr::write_unaligned(
        entry.0.as_mut_ptr().add(0x40).cast::<u32>(),
        image.size as u32,
    );
    let status = register(entry.0.as_mut_ptr().cast());
    let _entry = Box::into_raw(entry);
    if status < 0 {
        return Err(format!(
            "native static TLS registration failed: 0x{:08X}",
            status as u32
        ));
    }
    if *(tls.index_address as *const u32) == u32::MAX {
        return Err("native static TLS registration returned no TLS index".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payload_trailer_round_trip() {
        let mut loader = vec![0_u8; 0x200];
        loader[0..2].copy_from_slice(&MZ.to_le_bytes());
        loader[0x3c..0x40].copy_from_slice(&0x80_u32.to_le_bytes());
        loader[0x80..0x84].copy_from_slice(&PE.to_le_bytes());
        loader[0x84..0x86].copy_from_slice(&AMD64.to_le_bytes());
        loader[0x86..0x88].copy_from_slice(&1_u16.to_le_bytes());
        loader[0x94..0x96].copy_from_slice(&240_u16.to_le_bytes());
        loader[0x98..0x9a].copy_from_slice(&OPTIONAL64.to_le_bytes());
        loader[0x98 + 108..0x98 + 112].copy_from_slice(&16_u32.to_le_bytes());
        loader[0x178 + 16..0x178 + 20].copy_from_slice(&0_u32.to_le_bytes());
        let client = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "\\target\\release\\godplays.exe"
        ))
        .expect("release client fixture for payload test");
        append_loader_payload(&mut loader, &client).expect("append payload");
        assert_eq!(extract_loader_payload(&loader).unwrap(), client);
        let end = loader.len();
        loader[end - 1] ^= 1;
        assert!(extract_loader_payload(&loader).is_err());
    }

    fn tls_resolution_fixture(start: u32, call: u32, target: u32) -> (Vec<u8>, Vec<u8>) {
        let mut text = vec![0xcc; 0x3400];
        let offset = call.saturating_sub(0x1000) as usize;
        text[offset..offset + TLS_DIRECTORY_CALL_PREFIX.len()]
            .copy_from_slice(&TLS_DIRECTORY_CALL_PREFIX);
        text[offset + 15] = 0xe8;
        let displacement = target as i64 - (call + 20) as i64;
        text[offset + 16..offset + 20].copy_from_slice(&(displacement as i32).to_le_bytes());
        text[offset + 20..offset + 28].copy_from_slice(&TLS_DIRECTORY_CALL_SUFFIX);
        let mut functions = Vec::new();
        functions.extend_from_slice(&start.to_le_bytes());
        functions.extend_from_slice(&(start + 0x150).to_le_bytes());
        functions.extend_from_slice(&0_u32.to_le_bytes());
        (text, functions)
    }

    #[test]
    fn resolves_the_local_ntdll_tls_registration_routine() {
        unsafe {
            let ntdll_name: Vec<u16> = "ntdll.dll\0".encode_utf16().collect();
            let ntdll = GetModuleHandleW(ntdll_name.as_ptr());
            assert!(!ntdll.is_null());
            let directory = GetProcAddress(ntdll, c"RtlImageDirectoryEntryToData".as_ptr().cast())
                .expect("local RtlImageDirectoryEntryToData export");
            let start = find_tls_registration(ntdll.cast(), directory as usize)
                .expect("local ntdll TLS registration resolver")
                .cast_mut();
            let dos = &*ntdll.cast::<IMAGE_DOS_HEADER>();
            let headers = &*ntdll
                .add(dos.e_lfanew as usize)
                .cast::<IMAGE_NT_HEADERS64>();
            let table = ntdll
                .add(headers.OptionalHeader.DataDirectory[EXCEPTION].VirtualAddress as usize)
                .cast::<IMAGE_RUNTIME_FUNCTION_ENTRY>();
            let entry = std::slice::from_raw_parts(
                table,
                headers.OptionalHeader.DataDirectory[EXCEPTION].Size as usize
                    / size_of::<IMAGE_RUNTIME_FUNCTION_ENTRY>(),
            )
            .iter()
            .find(|entry| ntdll.add(entry.BeginAddress as usize) as usize == start as usize)
            .expect("TLS routine must be at a .pdata function start");
            assert_eq!(
                start as usize,
                ntdll.add(entry.BeginAddress as usize) as usize
            );
        }
    }

    #[test]
    fn resolves_tls_routine_from_pdata_and_relative_call() {
        let (text, functions) = tls_resolution_fixture(0x2000, 0x2100, 0x18000);
        assert_eq!(
            tls_registration_offset(&text, 0x1000, &functions, 0x18000),
            Ok(0x2000)
        );
        // The call target is deliberately different from the local ntdll's
        // displacement, so this test cannot pass by restoring that offset.
        let (text, functions) = tls_resolution_fixture(0x2000, 0x2100, 0x15000);
        assert_eq!(
            tls_registration_offset(&text, 0x1000, &functions, 0x15000),
            Ok(0x2000)
        );
    }

    #[test]
    fn rejects_wrong_tls_target_and_ambiguous_routines() {
        let (text, functions) = tls_resolution_fixture(0x2000, 0x2100, 0x18000);
        assert!(tls_registration_offset(&text, 0x1000, &functions, 0x19000).is_err());

        let (text, mut functions) = tls_resolution_fixture(0x2000, 0x2100, 0x18000);
        let second_start = 0x2000_u32 + 0x150;
        // Duplicate the same resolved function range; .pdata records may overlap.
        functions.extend_from_slice(&0x2000_u32.to_le_bytes());
        functions.extend_from_slice(&(second_start + 0x150).to_le_bytes());
        functions.extend_from_slice(&0_u32.to_le_bytes());
        assert_eq!(
            tls_registration_offset(&text, 0x1000, &functions, 0x18000),
            Err("ambiguous ntdll TLS registration routine".into())
        );
    }

    #[test]
    fn rejects_bad_tls_metadata() {
        let (text, functions) = tls_resolution_fixture(0x0800, 0x0900, 0x18000);
        assert!(tls_registration_offset(&text, 0x1000, &functions, 0x18000).is_err());
        let (text, mut functions) = tls_resolution_fixture(0x2000, 0x2100, 0x18000);
        functions.extend_from_slice(&0x1000_u32.to_le_bytes());
        functions.extend_from_slice(&0x5000_u32.to_le_bytes());
        functions[4..8].copy_from_slice(&0x5000_u32.to_le_bytes());
        assert!(tls_registration_offset(&text, 0x1000, &functions, 0x18000).is_err());
        let (text, mut functions) = tls_resolution_fixture(0x2000, 0x2100, 0x18000);
        functions.pop();
        assert!(tls_registration_offset(&text, 0x1000, &functions, 0x18000).is_err());
    }

    #[test]
    fn rejects_short_and_bad_images() {
        assert!(parse(&[]).is_err());
        assert!(parse(&[0; 512]).is_err());
        assert!(extract_loader_payload(&[0; 32]).is_err());
    }
}
