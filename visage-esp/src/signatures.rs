use crate::{
    game::offsets,
    memory::{MemoryError, ReadMemory},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PeIdentity {
    pub timestamp: u32,
    pub image_size: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RuntimeGlobals {
    pub local_slot: u64,
    pub camera: u64,
    pub list_root: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RuntimeProfile {
    pub name: &'static str,
    pub identity: PeIdentity,
    pub globals: RuntimeGlobals,
}

pub const GTA_LEGACY_FIXED: PeIdentity = PeIdentity {
    timestamp: 0x66F2_B4C5,
    image_size: 0x484_0400,
};

pub fn fixed_profile(base: u64) -> RuntimeProfile {
    RuntimeProfile {
        name: "GTA5.exe · fixed · 66F2B4C5",
        identity: GTA_LEGACY_FIXED,
        globals: RuntimeGlobals {
            local_slot: base + offsets::LOCAL_SLOT,
            camera: base + offsets::CAMERA,
            list_root: base + offsets::LIST_ROOT,
        },
    }
}

pub fn resolve_profile(memory: &impl ReadMemory, base: u64) -> Result<RuntimeProfile, String> {
    let identity = pe_identity(memory, base).map_err(|error| error.to_string())?;
    // Original visage accepts only the build verified for this exact entity
    // layout. The offsets must not be applied to a different executable.
    if identity != GTA_LEGACY_FIXED {
        return Err(format!(
            "unsupported GTA build: timestamp=0x{:08X}, image=0x{:X}; expected 0x{:08X}, image=0x{:X}",
            identity.timestamp,
            identity.image_size,
            GTA_LEGACY_FIXED.timestamp,
            GTA_LEGACY_FIXED.image_size
        ));
    }
    Ok(fixed_profile(base))
}

pub fn pe_identity(memory: &impl ReadMemory, base: u64) -> Result<PeIdentity, MemoryError> {
    let dos = memory.read_array::<64>(base)?;
    if u16::from_le_bytes([dos[0], dos[1]]) != 0x5A4D {
        return Err(MemoryError::InvalidAddress(base));
    }
    let nt = u32::from_le_bytes(dos[0x3C..0x40].try_into().unwrap());
    if nt > 0x1000 {
        return Err(MemoryError::InvalidAddress(base + u64::from(nt)));
    }
    let header = memory.read_array::<264>(base + u64::from(nt))?;
    // Match the original visage build check: it verifies the PE signature,
    // timestamp and image size, without adding a separate optional-header
    // magic rejection. The fixed profile still supplies the actual layout.
    if u32::from_le_bytes(header[0..4].try_into().unwrap()) != 0x4550 {
        return Err(MemoryError::InvalidAddress(base + u64::from(nt)));
    }
    Ok(PeIdentity {
        timestamp: u32::from_le_bytes(header[8..12].try_into().unwrap()),
        image_size: u32::from_le_bytes(header[80..84].try_into().unwrap()),
    })
}

/// Reserved read-only mechanics for a future, explicitly verified signature profile.
/// No caller enables this against the recovered/incompatible entity layout.
#[allow(dead_code)]
mod recovered {
    use super::RuntimeGlobals;
    use crate::memory::{is_pointer, ReadMemory};

    pub const RECOVERED_REPLAY: &str = "E8 ? ? ? ? 40 02 FB 40 0A F0 40 3A FB 72 E1 40 84 F6 75 72 81 7D ? ? ? ? ? 75 69 81 7D ? ? ? ? ? 75 60 8B 05 ? ? ? ? 39 45 BC";
    pub const RECOVERED_FACTORY: &str = "75 17 48 8B 0D ? ? ? ? 8B C3";
    pub const RECOVERED_VIEWPORT: &str = "48 8B 15 ? ? ? ? 48 8D 2D ? ? ? ? 48 8B CD";

    pub fn parse_pattern(text: &str) -> Option<Vec<Option<u8>>> {
        let pattern: Vec<_> = text
            .split_whitespace()
            .map(|part| match part {
                "?" | "??" => Some(None),
                _ => u8::from_str_radix(part, 16).ok().map(Some),
            })
            .collect::<Option<_>>()?;
        (!pattern.is_empty()).then_some(pattern)
    }

    pub fn scan_unique(image: &[u8], base: u64, pattern: &[Option<u8>]) -> Option<u64> {
        if pattern.is_empty() || image.len() < pattern.len() {
            return None;
        }
        let mut matches = image.windows(pattern.len()).filter(|window| {
            window
                .iter()
                .zip(pattern)
                .all(|(byte, mask)| mask.is_none_or(|mask| mask == *byte))
        });
        let first = matches.next()?;
        if matches.next().is_some() {
            return None;
        }
        Some(base + (first.as_ptr() as usize - image.as_ptr() as usize) as u64)
    }

    /// Resolve an x64 RIP-relative operand from its displacement's address.
    pub fn resolve_rip(
        memory: &impl ReadMemory,
        instruction: u64,
        displacement: u64,
    ) -> Option<u64> {
        let displacement = i32::from_le_bytes(memory.read_array(displacement).ok()?);
        instruction
            .checked_add_signed(i64::from(displacement))
            .filter(|address| is_pointer(*address))
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct SignatureMatches {
        pub replay: u64,
        pub factory: u64,
        pub viewport: u64,
    }

    pub fn resolve_recovered_globals(
        memory: &impl ReadMemory,
        image: &[u8],
        base: u64,
    ) -> Result<(RuntimeGlobals, SignatureMatches), String> {
        let replay = scan_unique(image, base, &parse_pattern(RECOVERED_REPLAY).unwrap())
            .ok_or("Replay signature: zero or multiple matches")?;
        let intermediate =
            resolve_rip(memory, replay + 5, replay + 1).ok_or("Replay intermediate RIP address")?;
        let local_slot = resolve_rip(memory, intermediate + 0x8B, intermediate + 0x87)
            .ok_or("Replay local-slot RIP address")?;
        let factory = scan_unique(image, base, &parse_pattern(RECOVERED_FACTORY).unwrap())
            .ok_or("Factory signature: zero or multiple matches")?;
        let list_root =
            resolve_rip(memory, factory + 9, factory + 5).ok_or("Factory RIP address")?;
        let viewport = scan_unique(image, base, &parse_pattern(RECOVERED_VIEWPORT).unwrap())
            .ok_or("Viewport signature: zero or multiple matches")?;
        let camera =
            resolve_rip(memory, viewport + 7, viewport + 3).ok_or("Viewport RIP address")?;
        Ok((
            RuntimeGlobals {
                local_slot,
                camera,
                list_root,
            },
            SignatureMatches {
                replay,
                factory,
                viewport,
            },
        ))
    }
}
