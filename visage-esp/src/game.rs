use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};

use crate::{
    config::Config,
    memory::{is_pointer, read_pages, ReadMemory},
    signatures::RuntimeProfile,
};

pub mod offsets {
    pub const LOCAL_SLOT: u64 = 0x25C_4510;
    pub const CAMERA: u64 = 0x203_0BB0;
    pub const LIST_ROOT: u64 = 0x1F8_83C8;
    pub const REPLAY: u64 = 0x18;
    pub const REPLAY_HEADER: u64 = 0x100;
    pub const TRANSFORM: usize = 0x60;
    pub const POSITION: usize = 0x90;
    pub const VISIBILITY: usize = 0xAC;
    pub const HEALTH: usize = 0x280;
    pub const BONES: usize = 0x410;
    /// No armor or weapon offset has been established for this build.
    pub const FOLLOW: u64 = 0x10A8;
    pub const FOLLOW_RELATION: u64 = 0x240;
    pub const NAME: u64 = 0x10B8;
    pub const ENTITY_READ_SIZE: usize = 0x4B0;
    pub const BONE_COUNT: usize = 9;
    pub const REPLAY_STRIDE: usize = 0x10;
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl Vec3 {
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        if bytes.len() < 12 {
            return None;
        }
        Some(Self {
            x: f32::from_le_bytes(bytes[0..4].try_into().ok()?),
            y: f32::from_le_bytes(bytes[4..8].try_into().ok()?),
            z: f32::from_le_bytes(bytes[8..12].try_into().ok()?),
        })
    }

    pub fn is_finite(self) -> bool {
        self.x.is_finite()
            && self.y.is_finite()
            && self.z.is_finite()
            && self.x.abs() < 100_000.0
            && self.y.abs() < 100_000.0
            && self.z.abs() < 100_000.0
    }

    pub fn distance(self, other: Self) -> f32 {
        let x = self.x - other.x;
        let y = self.y - other.y;
        let z = self.z - other.z;
        (x * x + y * y + z * z).sqrt()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transform {
    pub right: Vec3,
    pub forward: Vec3,
    pub up: Vec3,
}

impl Transform {
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        if bytes.len() < offsets::POSITION + 12 {
            return None;
        }
        let at = |offset: usize| Vec3::from_bytes(&bytes[offset..offset + 12]);
        Some(Self {
            right: at(offsets::TRANSFORM)?,
            forward: at(offsets::TRANSFORM + 0x10)?,
            up: at(offsets::TRANSFORM + 0x20)?,
        })
    }

    /// Recovered at 0x15847D..0x15850B; this is NOT a generic bone matrix multiply.
    pub fn apply(self, position: Vec3, local: Vec3) -> Vec3 {
        Vec3 {
            x: self.right.x * local.x + self.forward.x * local.y + self.up.x * local.z + position.x,
            y: self.right.y * local.x + self.forward.y * local.y + self.up.y * local.z + position.y,
            z: self.right.z * local.x + self.forward.z * local.y + self.up.z * local.z + position.z,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameraMatrix(pub [f32; 16]);

impl CameraMatrix {
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != 64 {
            return None;
        }
        let mut matrix = [0.0; 16];
        for (index, value) in matrix.iter_mut().enumerate() {
            *value = f32::from_le_bytes(bytes[index * 4..index * 4 + 4].try_into().ok()?);
            if !value.is_finite() || value.abs() >= 100_000.0 {
                return None;
            }
        }
        // Same determinant-related rejection as 0x156EFD..0x156F34.
        if matrix[0].abs() + matrix[5].abs() + matrix[9].abs() <= f32::EPSILON {
            return None;
        }
        Some(Self(matrix))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReplayHeader {
    pub entries: u64,
    pub capacity: u32,
    pub current: u32,
}

impl ReplayHeader {
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        if bytes.len() < 20 {
            return None;
        }
        let header = Self {
            entries: u64::from_le_bytes(bytes[0..8].try_into().ok()?),
            capacity: u32::from_le_bytes(bytes[8..12].try_into().ok()?),
            current: u32::from_le_bytes(bytes[16..20].try_into().ok()?),
        };
        (is_pointer(header.entries)
            && (1..=4096).contains(&header.capacity)
            && header.current <= header.capacity)
            .then_some(header)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReplayEntry {
    pub pointer: u64,
    pub id: u32,
    pub index: u32,
}

impl ReplayEntry {
    pub fn parse(bytes: &[u8], valid: &[bool], index: u32) -> Option<Self> {
        let offset = (index as usize).checked_mul(offsets::REPLAY_STRIDE)?;
        if bytes
            .get(offset..offset + 16)?
            .iter()
            .all(|byte| *byte == 0)
            || !valid.get(offset..offset + 16)?.iter().all(|valid| *valid)
        {
            return None;
        }
        let pointer = u64::from_le_bytes(bytes[offset..offset + 8].try_into().ok()?);
        let id = u32::from_le_bytes(bytes[offset + 8..offset + 12].try_into().ok()?);
        is_pointer(pointer).then_some(Self { pointer, id, index })
    }
}

#[cfg(debug_assertions)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BoneDiagnostic {
    pub local: Vec3,
    pub transformed: Vec3,
    pub rejection: Option<&'static str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntityKind {
    Player,
    Npc,
}

#[cfg(debug_assertions)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RelationDiagnostic {
    NullFollow,
    Confirmed { follow: u64, owner: u64 },
    Rejected { follow: u64, owner: u64 },
    InvalidFollow(u64),
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct Entity {
    pub pointer: u64,
    pub id: u32,
    pub position: Vec3,
    pub bones: [Option<Vec3>; offsets::BONE_COUNT],
    #[cfg(debug_assertions)]
    pub bone_diagnostics: [BoneDiagnostic; offsets::BONE_COUNT],
    pub health: f32,
    /// Finite world-space velocity estimated from consecutive read-only frames.
    pub velocity: Vec3,
    pub distance: f32,
    pub visible: bool,
    pub kind: EntityKind,
    #[cfg(debug_assertions)]
    pub relation: RelationDiagnostic,
    pub name: Option<Arc<str>>,
}

impl Entity {
    pub fn parse(
        bytes: &[u8],
        pointer: u64,
        id: u32,
        local_position: Option<Vec3>,
        kind: EntityKind,
        #[cfg(debug_assertions)] relation: RelationDiagnostic,
        name: Option<Arc<str>>,
    ) -> Option<Self> {
        if bytes.len() < offsets::ENTITY_READ_SIZE {
            return None;
        }
        let position = Vec3::from_bytes(&bytes[offsets::POSITION..offsets::POSITION + 12])?;
        let health = f32::from_le_bytes(
            bytes[offsets::HEALTH..offsets::HEALTH + 4]
                .try_into()
                .ok()?,
        );
        if !position.is_finite() || !health.is_finite() || !(0.0..=100_000.0).contains(&health) {
            return None;
        }
        let transform = Transform::parse(bytes)?;
        let mut bones = [None; offsets::BONE_COUNT];
        #[cfg(debug_assertions)]
        let mut bone_diagnostics = [BoneDiagnostic::default(); offsets::BONE_COUNT];
        for (bone_index, bone) in bones.iter_mut().enumerate() {
            let offset = offsets::BONES + bone_index * 0x10;
            let local = Vec3::from_bytes(&bytes[offset..offset + 12])?;
            // 0x1583C5..0x15851E: the original derives each validity flag from
            // the local transform, rather than reading a flag from the game.
            let squared_length = local.x * local.x + local.y * local.y + local.z * local.z;
            let world = transform.apply(position, local);
            let _rejection = if !local.is_finite() {
                Some("non-finite local")
            } else if squared_length < 1.0e-7 {
                Some("near-zero local")
            } else if local.x.abs() >= 5.0 || local.y.abs() >= 5.0 || local.z.abs() >= 5.0 {
                Some("local coordinate")
            } else if !world.is_finite() {
                Some("non-finite world")
            } else if world.distance(position) >= 5.0 {
                Some("world distance")
            } else {
                *bone = Some(world);
                None
            };
            #[cfg(debug_assertions)]
            {
                bone_diagnostics[bone_index] = BoneDiagnostic {
                    local,
                    transformed: world,
                    rejection: _rejection,
                };
            }
        }
        let distance = local_position.map_or(0.0, |origin| origin.distance(position));
        if !distance.is_finite() || distance > 2_000.0 {
            return None;
        }
        Some(Self {
            pointer,
            id,
            position,
            bones,
            #[cfg(debug_assertions)]
            bone_diagnostics,
            health,
            velocity: Vec3::default(),
            distance,
            visible: bytes[offsets::VISIBILITY] != 0,
            kind,
            #[cfg(debug_assertions)]
            relation,
            name,
        })
    }
}

#[derive(Clone, Debug)]
pub struct Frame {
    /// A retained ESP snapshot must never provide coordinates to Aim.
    pub fresh: bool,
    pub read_error: Option<String>,
    #[cfg(debug_assertions)]
    pub number: u64,
    pub camera: CameraMatrix,
    /// None means that the local chain failed; ESP may still use camera/replay,
    /// but distances, radar and Aim must not invent a local origin.
    pub local_position: Option<Vec3>,
    pub local_yaw: f32,
    pub entities: Vec<Entity>,
    #[cfg(debug_assertions)]
    pub active_entries: usize,
    #[cfg(debug_assertions)]
    pub rejected: usize,
    #[cfg(debug_assertions)]
    pub read_calls: usize,
    #[cfg(debug_assertions)]
    pub replay: ReplayHeader,
}

#[derive(Clone, Debug)]
pub enum Snapshot {
    Searching(String),
    Connected { process: String, pid: u32 },
    Frame(Arc<Frame>),
    Error(String),
}

struct CachedName {
    name: Option<Arc<str>>,
    refreshed: Instant,
}

pub struct GameReader<M> {
    memory: M,
    globals: crate::signatures::RuntimeGlobals,
    names: HashMap<(u64, u32), CachedName>,
    positions: HashMap<u64, (Vec3, Vec3, Instant)>,
    last_name_ttl: u64,
    last_local_error: String,
    frame_number: u64,
    read_calls: usize,
}

impl<M: ReadMemory> GameReader<M> {
    pub fn new(memory: M, profile: RuntimeProfile) -> Self {
        Self {
            memory,
            globals: profile.globals,
            names: HashMap::new(),
            positions: HashMap::new(),
            last_name_ttl: 5,
            last_local_error: String::new(),
            frame_number: 0,
            read_calls: 0,
        }
    }

    fn count<T>(&mut self, read: impl FnOnce(&M) -> T) -> T {
        self.read_calls += 1;
        read(&self.memory)
    }

    fn required_pointer(&mut self, stage: &'static str, address: u64) -> Result<u64, String> {
        let value = self
            .count(|memory| memory.read_u64(address))
            .map_err(|error| format!("{stage} @ 0x{address:X}: {error}"))?;
        is_pointer(value)
            .then_some(value)
            .ok_or_else(|| format!("{stage} @ 0x{address:X}: invalid pointer 0x{value:X}"))
    }

    fn read_local(&mut self) -> Result<(u64, Vec3, f32), String> {
        // Keep the original visage local chain and offsets. A transient local
        // failure is optional metadata failure, not proof that camera/replay
        // globals are invalid too.
        let slot = self.required_pointer("local player slot", self.globals.local_slot)?;
        let local = self.required_pointer("local player", slot + 8)?;
        let local_data = self
            .count(|memory| memory.read_array::<12>(local + offsets::POSITION as u64))
            .map_err(|error| {
                format!(
                    "local position @ 0x{:X}: {error}",
                    local + offsets::POSITION as u64
                )
            })?;
        let local_position = Vec3::from_bytes(&local_data)
            .filter(|position| position.is_finite())
            .ok_or("invalid local position")?;
        let local_transform = self
            .count(|memory| memory.read_array::<{ offsets::POSITION + 12 }>(local))
            .ok()
            .and_then(|data| Transform::parse(&data));
        let local_yaw = local_transform.map_or(std::f32::consts::FRAC_PI_2, |transform| {
            transform.forward.y.atan2(transform.forward.x)
        });
        Ok((local, local_position, local_yaw))
    }

    pub fn read_frame(&mut self, config: &Config) -> Result<Frame, String> {
        self.read_frame_at(config, Instant::now())
    }

    fn read_frame_at(&mut self, config: &Config, now: Instant) -> Result<Frame, String> {
        self.read_calls = 0;
        let globals = self.globals;
        let local = match self.read_local() {
            Ok(local) => {
                self.last_local_error.clear();
                Some(local)
            }
            Err(error) => {
                if error != self.last_local_error {
                    crate::diagnostic(
                        crate::diagnostic_path().as_deref(),
                        &format!("optional local read: {error}"),
                    );
                    self.last_local_error = error;
                }
                None
            }
        };
        let local_position = local.map(|(_, position, _)| position);
        let local_yaw = local.map_or(std::f32::consts::FRAC_PI_2, |(_, _, yaw)| yaw);
        let camera = self.required_pointer("camera", globals.camera)?;
        let camera_data = self
            .count(|memory| memory.read_array::<64>(camera + 0x250))
            .map_err(|error| format!("camera matrix @ 0x{:X}: {error}", camera + 0x250))?;
        let camera = CameraMatrix::parse(&camera_data).ok_or("invalid camera matrix")?;

        let list_root = self.required_pointer("entity list root", globals.list_root)?;
        let replay = self.required_pointer("replay interface", list_root + offsets::REPLAY)?;
        let replay_data = self
            .count(|memory| memory.read_array::<24>(replay + offsets::REPLAY_HEADER))
            .map_err(|error| {
                format!(
                    "replay header @ 0x{:X}: {error}",
                    replay + offsets::REPLAY_HEADER
                )
            })?;
        let replay = ReplayHeader::parse(&replay_data).ok_or("invalid replay header")?;
        let bytes_len = replay.capacity as usize * offsets::REPLAY_STRIDE;
        let (pool, valid) = self.count(|memory| read_pages(memory, replay.entries, bytes_len));
        self.read_calls += valid.len() / 0x1000 + usize::from(valid.len() % 0x1000 != 0) - 1;

        self.last_name_ttl = config.name_refresh_secs;
        let ttl = Duration::from_secs(self.last_name_ttl);
        self.names
            .retain(|_, cached| now.saturating_duration_since(cached.refreshed) < ttl * 4);
        // Drop stale position samples so teleport/paused targets never reuse an
        // old velocity and the map cannot grow with every entity ever seen.
        self.positions.retain(|_, (_, _, seen)| {
            now.saturating_duration_since(*seen) < Duration::from_secs(3)
        });
        let mut entities = Vec::new();
        #[cfg(debug_assertions)]
        let mut rejected = 0usize;
        macro_rules! count_rejected {
            () => {{
                #[cfg(debug_assertions)]
                {
                    rejected += 1;
                }
            }};
        }
        let mut _active_entries = 0;
        for index in 0..replay.capacity {
            let Some(entry) = ReplayEntry::parse(&pool, &valid, index) else {
                continue;
            };
            _active_entries += 1;
            if local.is_some_and(|(pointer, _, _)| entry.pointer == pointer) {
                continue;
            }
            if let Some(origin) = local_position {
                // Only a distance gate: this short read is never substituted for
                // the fresh transform/bone/health data used by ESP and Aim.
                let position = match self.count(|memory| {
                    memory.read_array::<12>(entry.pointer + offsets::POSITION as u64)
                }) {
                    Ok(data) => Vec3::from_bytes(&data).filter(|position| position.is_finite()),
                    Err(_) => None,
                };
                let Some(position) = position else {
                    count_rejected!();
                    continue;
                };
                if origin.distance(position) > config.max_distance {
                    continue;
                }
            }
            let entity_data = match self
                .count(|memory| memory.read_array::<{ offsets::ENTITY_READ_SIZE }>(entry.pointer))
            {
                Ok(data) => data,
                Err(_) => {
                    count_rejected!();
                    continue;
                }
            };
            // Original visage player relation: null follow is a player; a
            // non-null follow is a player only when follow+0x240 points back
            // to this entity. Do not collapse invalid/read-failed to null.
            let follow = match self.count(|memory| memory.read_u64(entry.pointer + offsets::FOLLOW))
            {
                Ok(follow) => follow,
                Err(_) => {
                    count_rejected!();
                    continue;
                }
            };
            let (kind, _owner) = if follow == 0 {
                (EntityKind::Player, None)
            } else if is_pointer(follow) {
                match self.count(|memory| memory.read_u64(follow + offsets::FOLLOW_RELATION)) {
                    Ok(owner) => (
                        if owner == entry.pointer {
                            EntityKind::Player
                        } else {
                            EntityKind::Npc
                        },
                        Some(owner),
                    ),
                    Err(_) => {
                        count_rejected!();
                        continue;
                    }
                }
            } else {
                count_rejected!();
                continue;
            };
            let is_player = kind == EntityKind::Player;
            #[cfg(debug_assertions)]
            let relation = match (follow, _owner) {
                (0, _) => RelationDiagnostic::NullFollow,
                (follow, Some(owner)) if owner == entry.pointer => {
                    RelationDiagnostic::Confirmed { follow, owner }
                }
                (follow, Some(owner)) => RelationDiagnostic::Rejected { follow, owner },
                (follow, None) => RelationDiagnostic::InvalidFollow(follow),
            };
            if !is_player && !config.npcs {
                continue;
            }
            match Entity::parse(
                &entity_data,
                entry.pointer,
                entry.id,
                local_position,
                kind,
                #[cfg(debug_assertions)]
                relation,
                None,
            ) {
                Some(mut entity)
                    if local_position.is_none_or(|origin| {
                        origin.distance(entity.position) <= config.max_distance
                    }) =>
                {
                    entity.name = if is_player && config.names {
                        self.read_name(entry.pointer, entry.id, now)
                    } else {
                        None
                    };
                    entity.velocity = self.estimate_velocity(entry.pointer, entity.position, now);
                    entities.push(entity);
                }
                Some(_) => {}
                None => count_rejected!(),
            }
        }
        entities.sort_unstable_by(|left, right| right.distance.total_cmp(&left.distance));
        self.frame_number += 1;
        Ok(Frame {
            fresh: true,
            read_error: None,
            #[cfg(debug_assertions)]
            number: self.frame_number,
            camera,
            local_position,
            local_yaw,
            entities,
            #[cfg(debug_assertions)]
            active_entries: _active_entries,
            #[cfg(debug_assertions)]
            rejected,
            #[cfg(debug_assertions)]
            read_calls: self.read_calls,
            #[cfg(debug_assertions)]
            replay,
        })
    }

    fn estimate_velocity(&mut self, pointer: u64, position: Vec3, now: Instant) -> Vec3 {
        let previous = self
            .positions
            .insert(pointer, (position, Vec3::default(), now));
        let Some((previous_position, previous_velocity, previous_time)) = previous else {
            return Vec3::default();
        };
        let seconds = now.saturating_duration_since(previous_time).as_secs_f32();
        if !(0.005..=2.0).contains(&seconds) {
            self.positions
                .insert(pointer, (position, Vec3::default(), now));
            return Vec3::default();
        }
        let velocity = Vec3 {
            x: (position.x - previous_position.x) / seconds,
            y: (position.y - previous_position.y) / seconds,
            z: (position.z - previous_position.z) / seconds,
        };
        let speed = velocity.x.hypot(velocity.y).hypot(velocity.z);
        let velocity = if velocity.is_finite() && speed <= 60.0 {
            velocity
        } else {
            Vec3::default()
        };
        // Reject teleports and read glitches instead of flinging the aim across the screen.
        self.positions.insert(pointer, (position, velocity, now));
        if speed <= 60.0 {
            velocity
        } else {
            previous_velocity
        }
    }

    fn read_name(&mut self, entity: u64, id: u32, now: Instant) -> Option<Arc<str>> {
        if let Some(cached) = self.names.get(&(entity, id)) {
            if now.saturating_duration_since(cached.refreshed)
                < Duration::from_secs(self.last_name_ttl)
            {
                return cached.name.clone();
            }
        }
        let name = self.read_name_uncached(entity);
        self.names.insert(
            (entity, id),
            CachedName {
                name: name.clone(),
                refreshed: now,
            },
        );
        name
    }

    fn read_name_uncached(&mut self, entity: u64) -> Option<Arc<str>> {
        let player_info = self.count(|memory| memory.pointer(entity + offsets::NAME))?;
        let names = self.count(|memory| memory.pointer(player_info + 0x20))?;
        let address = self.count(|memory| memory.pointer(names + 0x5F0))?;
        let bytes = self.count(|memory| memory.read_array::<64>(address)).ok()?;
        let end = bytes
            .iter()
            .position(|byte| *byte == 0)
            .unwrap_or(bytes.len());
        let bytes = &bytes[..end];
        if bytes.is_empty()
            || !bytes
                .iter()
                .all(|byte| byte.is_ascii_graphic() || *byte == b' ')
        {
            return None;
        }
        Some(Arc::from(std::str::from_utf8(bytes).ok()?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::TestMemory;

    fn vec(x: f32, y: f32, z: f32) -> [u8; 12] {
        let mut bytes = [0; 12];
        bytes[0..4].copy_from_slice(&x.to_le_bytes());
        bytes[4..8].copy_from_slice(&y.to_le_bytes());
        bytes[8..12].copy_from_slice(&z.to_le_bytes());
        bytes
    }

    #[test]
    fn replay_pointer_and_id_are_not_confused() {
        let mut bytes = [0; 16];
        bytes[..8].copy_from_slice(&0x0212_2463_62D0_u64.to_le_bytes());
        bytes[8..12].copy_from_slice(&0x1C0_u32.to_le_bytes());
        assert_eq!(
            ReplayEntry::parse(&bytes, &[true; 16], 0),
            Some(ReplayEntry {
                pointer: 0x0212_2463_62D0,
                id: 0x1C0,
                index: 0,
            })
        );
    }

    #[test]
    fn replay_header_rejects_bad_counts() {
        let mut bytes = [0; 24];
        bytes[..8].copy_from_slice(&0x20000_u64.to_le_bytes());
        bytes[8..12].copy_from_slice(&256_u32.to_le_bytes());
        bytes[16..20].copy_from_slice(&257_u32.to_le_bytes());
        assert_eq!(ReplayHeader::parse(&bytes), None);
        bytes[16..20].copy_from_slice(&33_u32.to_le_bytes());
        assert_eq!(ReplayHeader::parse(&bytes).unwrap().current, 33);
    }

    #[test]
    fn bones_use_entity_transform_and_position() {
        let mut data = [0_u8; offsets::ENTITY_READ_SIZE];
        data[offsets::POSITION..offsets::POSITION + 12].copy_from_slice(&vec(10.0, 20.0, 30.0));
        data[offsets::TRANSFORM..offsets::TRANSFORM + 12].copy_from_slice(&vec(1.0, 0.0, 0.0));
        data[offsets::TRANSFORM + 0x10..offsets::TRANSFORM + 0x1C]
            .copy_from_slice(&vec(0.0, 1.0, 0.0));
        data[offsets::TRANSFORM + 0x20..offsets::TRANSFORM + 0x2C]
            .copy_from_slice(&vec(0.0, 0.0, 1.0));
        data[offsets::HEALTH..offsets::HEALTH + 4].copy_from_slice(&100.0_f32.to_le_bytes());
        data[offsets::BONES..offsets::BONES + 12].copy_from_slice(&vec(1.0, 2.0, 3.0));
        let entity = Entity::parse(
            &data,
            0x20000,
            7,
            Some(Vec3::default()),
            EntityKind::Player,
            #[cfg(debug_assertions)]
            RelationDiagnostic::NullFollow,
            None,
        )
        .unwrap();
        assert_eq!(
            entity.bones[0].unwrap(),
            Vec3 {
                x: 11.0,
                y: 22.0,
                z: 33.0
            }
        );
        assert_eq!(entity.kind, EntityKind::Player);
        assert_eq!(entity.pointer, 0x20000);
        assert_eq!(entity.id, 7);
    }

    #[test]
    fn absent_bone_does_not_collapse_to_entity_position() {
        let mut data = [0_u8; offsets::ENTITY_READ_SIZE];
        data[offsets::HEALTH..offsets::HEALTH + 4].copy_from_slice(&100.0_f32.to_le_bytes());
        let entity = Entity::parse(
            &data,
            0x20000,
            7,
            Some(Vec3::default()),
            EntityKind::Player,
            #[cfg(debug_assertions)]
            RelationDiagnostic::NullFollow,
            None,
        )
        .unwrap();
        assert_eq!(entity.bones, [None; offsets::BONE_COUNT]);
    }

    #[test]
    fn distant_and_near_zero_bones_are_not_valid() {
        let mut data = [0_u8; offsets::ENTITY_READ_SIZE];
        data[offsets::POSITION..offsets::POSITION + 12].copy_from_slice(&vec(10.0, 20.0, 30.0));
        data[offsets::TRANSFORM..offsets::TRANSFORM + 12].copy_from_slice(&vec(1.0, 0.0, 0.0));
        data[offsets::TRANSFORM + 0x10..offsets::TRANSFORM + 0x1C]
            .copy_from_slice(&vec(0.0, 1.0, 0.0));
        data[offsets::TRANSFORM + 0x20..offsets::TRANSFORM + 0x2C]
            .copy_from_slice(&vec(0.0, 0.0, 1.0));
        data[offsets::HEALTH..offsets::HEALTH + 4].copy_from_slice(&100.0_f32.to_le_bytes());
        data[offsets::BONES..offsets::BONES + 12].copy_from_slice(&vec(1.0, 2.0, 3.0));
        data[offsets::BONES + 0x10..offsets::BONES + 0x1C].copy_from_slice(&vec(1.0e-5, 0.0, 0.0));
        data[offsets::BONES + 0x20..offsets::BONES + 0x2C].copy_from_slice(&vec(5.0, 0.0, 0.0));
        data[offsets::BONES + 0x30..offsets::BONES + 0x3C].copy_from_slice(&vec(4.0, 2.0, 1.0));
        data[offsets::BONES + 0x40..offsets::BONES + 0x4C].copy_from_slice(&vec(4.0, 2.0, 2.0));
        data[offsets::BONES + 0x50..offsets::BONES + 0x5C].copy_from_slice(&vec(5.0, 0.0, 0.0));
        let entity = Entity::parse(
            &data,
            0x20000,
            7,
            Some(Vec3::default()),
            EntityKind::Player,
            #[cfg(debug_assertions)]
            RelationDiagnostic::NullFollow,
            None,
        )
        .unwrap();
        assert!(entity.bones[0].is_some());
        assert_eq!(entity.bones[1], None);
        assert_eq!(entity.bones[2], None);
        // Matches the original: local components < 5, length² >= 1e-7,
        // transformed distance < 5; there is no additional squared-length cap.
        assert!(entity.bones[3].is_some());
        assert!(entity.bones[4].is_some());
        assert_eq!(entity.bones[5], None);
    }

    struct FollowReadFailure {
        memory: TestMemory,
        failed_address: u64,
    }

    impl ReadMemory for FollowReadFailure {
        fn read_memory(
            &self,
            address: u64,
            buffer: &mut [u8],
        ) -> Result<usize, crate::memory::MemoryError> {
            if address == self.failed_address {
                return Err(crate::memory::MemoryError::InvalidAddress(address));
            }
            self.memory.read_memory(address, buffer)
        }
    }

    #[test]
    fn integrated_reader_preserves_visage_entity_classification() {
        let base = 0x10000;
        let slot = 0x20000;
        let local = 0x30000;
        let null_player = 0x40000;
        let invalid_player = 0x41000;
        let npc = 0x42000;
        let failed_player = 0x43000;
        let camera = 0x50000;
        let list_root = 0x60000;
        let replay = 0x70000;
        let pool = 0x80000;
        let npc_follow = 0x91000;
        let mut memory = TestMemory::new(base, 0x3000000);
        let follow_owner = |memory: &mut TestMemory, entity, follow, owner| {
            memory.pointer_at((entity - base + offsets::FOLLOW) as usize, follow);
            memory.pointer_at((follow - base + offsets::FOLLOW_RELATION) as usize, owner);
        };
        memory.pointer_at(offsets::LOCAL_SLOT as usize, slot);
        memory.pointer_at((slot - base + 8) as usize, local);
        memory.pointer_at(offsets::CAMERA as usize, camera);
        memory.pointer_at(offsets::LIST_ROOT as usize, list_root);
        memory.pointer_at((list_root - base + offsets::REPLAY) as usize, replay);
        memory.pointer_at((replay - base + offsets::REPLAY_HEADER) as usize, pool);
        memory.put(
            (replay - base + offsets::REPLAY_HEADER + 8) as usize,
            &5_u32.to_le_bytes(),
        );
        memory.put(
            (replay - base + offsets::REPLAY_HEADER + 16) as usize,
            &5_u32.to_le_bytes(),
        );
        for (index, pointer) in [local, null_player, invalid_player, npc, failed_player]
            .iter()
            .enumerate()
        {
            memory.put((pool - base) as usize + index * 16, &pointer.to_le_bytes());
            memory.put(
                (pool - base + 8) as usize + index * 16,
                &(10 + index as u32).to_le_bytes(),
            );
            memory.put(
                (pointer - base + offsets::POSITION as u64) as usize,
                &vec(1.0, 2.0, 3.0),
            );
            memory.put(
                (pointer - base + offsets::HEALTH as u64) as usize,
                &100.0_f32.to_le_bytes(),
            );
        }
        memory.pointer_at((invalid_player - base + offsets::FOLLOW) as usize, 0x1234);
        follow_owner(&mut memory, npc, npc_follow, 0x1234);
        let mut camera_data = [0.0_f32; 16];
        camera_data[0] = 1.0;
        for (index, value) in camera_data.iter().enumerate() {
            memory.put(
                (camera - base + 0x250) as usize + index * 4,
                &value.to_le_bytes(),
            );
        }
        let mut reader = GameReader::new(
            FollowReadFailure {
                memory,
                failed_address: failed_player + offsets::FOLLOW,
            },
            crate::signatures::fixed_profile(base),
        );
        let frame = reader
            .read_frame(&Config {
                names: false,
                ..Config::default()
            })
            .unwrap();
        assert_eq!(frame.entities.len(), 1);
        #[cfg(debug_assertions)]
        {
            let entity = frame
                .entities
                .iter()
                .find(|entity| entity.id == 11)
                .unwrap();
            assert_eq!(entity.kind, EntityKind::Player);
            assert_eq!(entity.relation, RelationDiagnostic::NullFollow);
        }
        #[cfg(debug_assertions)]
        assert_eq!(frame.active_entries, 5);
        let frame = reader
            .read_frame(&Config {
                names: false,
                npcs: true,
                ..Config::default()
            })
            .unwrap();
        assert_eq!(frame.entities.len(), 2);
        let npc = frame
            .entities
            .iter()
            .find(|entity| entity.id == 13)
            .unwrap();
        assert_eq!(npc.kind, EntityKind::Npc);
        #[cfg(debug_assertions)]
        assert_eq!(
            npc.relation,
            RelationDiagnostic::Rejected {
                follow: npc_follow,
                owner: 0x1234,
            }
        );
        follow_owner(
            &mut reader.memory.memory,
            invalid_player,
            0x91010,
            invalid_player,
        );
        let frame = reader
            .read_frame(&Config {
                names: false,
                ..Config::default()
            })
            .unwrap();
        let confirmed = frame
            .entities
            .iter()
            .find(|entity| entity.id == 12)
            .unwrap();
        assert_eq!(confirmed.kind, EntityKind::Player);
        #[cfg(debug_assertions)]
        assert_eq!(
            confirmed.relation,
            RelationDiagnostic::Confirmed {
                follow: 0x91010,
                owner: invalid_player,
            }
        );
    }

    const BASE: u64 = 0x10000;
    const SLOT: u64 = 0x20000;
    const LOCAL: u64 = 0x30000;
    const ENTITY: u64 = 0x40000;
    const FAR_ENTITY: u64 = 0x42000;
    const CAMERA: u64 = 0x50000;
    const LIST_ROOT: u64 = 0x60000;
    const REPLAY: u64 = 0x70000;
    const POOL: u64 = 0x80040;
    const PLAYER_INFO: u64 = 0x90000;
    const NAMES: u64 = 0x91000;
    const NAME: u64 = 0x92000;

    struct Fixture {
        memory: TestMemory,
    }

    impl Fixture {
        fn new(entries: &[(u64, u32, f32)]) -> Self {
            let mut memory = TestMemory::new(BASE, 0x3000000);
            memory.pointer_at(offsets::LOCAL_SLOT as usize, SLOT);
            memory.pointer_at((SLOT - BASE + 8) as usize, LOCAL);
            memory.pointer_at(offsets::CAMERA as usize, CAMERA);
            memory.pointer_at(offsets::LIST_ROOT as usize, LIST_ROOT);
            memory.pointer_at((LIST_ROOT - BASE + offsets::REPLAY) as usize, REPLAY);
            memory.pointer_at((REPLAY - BASE + offsets::REPLAY_HEADER) as usize, POOL);
            memory.put(
                (REPLAY - BASE + offsets::REPLAY_HEADER + 8) as usize,
                &(entries.len() as u32 + 1).to_le_bytes(),
            );
            memory.put(
                (REPLAY - BASE + offsets::REPLAY_HEADER + 16) as usize,
                &0_u32.to_le_bytes(),
            );
            let mut camera = [0.0_f32; 16];
            camera[0] = 1.0;
            for (index, value) in camera.into_iter().enumerate() {
                memory.put(
                    (CAMERA - BASE + 0x250) as usize + index * 4,
                    &value.to_le_bytes(),
                );
            }
            for (index, (pointer, id, distance)) in entries.iter().copied().enumerate() {
                let pool_index = index + 1;
                memory.put(
                    (POOL - BASE) as usize + pool_index * 16,
                    &pointer.to_le_bytes(),
                );
                memory.put(
                    (POOL - BASE + 8) as usize + pool_index * 16,
                    &id.to_le_bytes(),
                );
                Self::pointer(&mut memory, pointer + offsets::FOLLOW, 0);
                Self::put_entity(&mut memory, pointer, distance, 100.0, 0.5, true);
                Self::put_name(&mut memory, pointer, b"Alice");
            }
            Self { memory }
        }

        fn put(memory: &mut TestMemory, address: u64, bytes: &[u8]) {
            memory.put((address - BASE) as usize, bytes);
        }

        fn pointer(memory: &mut TestMemory, address: u64, value: u64) {
            Self::put(memory, address, &value.to_le_bytes());
        }

        fn put_entity(
            memory: &mut TestMemory,
            entity: u64,
            x: f32,
            health: f32,
            bone_x: f32,
            visible: bool,
        ) {
            Self::put(
                memory,
                entity + offsets::TRANSFORM as u64,
                &vec(1.0, 0.0, 0.0),
            );
            Self::put(
                memory,
                entity + offsets::TRANSFORM as u64 + 0x10,
                &vec(0.0, 1.0, 0.0),
            );
            Self::put(
                memory,
                entity + offsets::TRANSFORM as u64 + 0x20,
                &vec(0.0, 0.0, 1.0),
            );
            Self::put(memory, entity + offsets::POSITION as u64, &vec(x, 0.0, 0.0));
            Self::put(
                memory,
                entity + offsets::HEALTH as u64,
                &health.to_le_bytes(),
            );
            Self::put(
                memory,
                entity + offsets::BONES as u64,
                &vec(bone_x, 0.0, 0.0),
            );
            Self::put(
                memory,
                entity + offsets::VISIBILITY as u64,
                &[u8::from(visible)],
            );
        }

        fn put_name(memory: &mut TestMemory, entity: u64, name: &[u8]) {
            let player_info = PLAYER_INFO + (entity - ENTITY) * 2;
            let names = NAMES + (entity - ENTITY) * 2;
            let text = NAME + (entity - ENTITY) * 2;
            Self::pointer(memory, entity + offsets::NAME, player_info);
            Self::pointer(memory, player_info + 0x20, names);
            Self::pointer(memory, names + 0x5F0, text);
            Self::put(memory, text, name);
        }

        fn reader(self) -> GameReader<TestMemory> {
            GameReader::new(self.memory, crate::signatures::fixed_profile(BASE))
        }

        fn config() -> Config {
            Config {
                names: false,
                show_menu: false,
                ..Config::default()
            }
        }

        fn entity_reads(reads: &[(u64, usize)], entity: u64) -> Vec<(u64, usize)> {
            reads
                .iter()
                .copied()
                .filter(|(address, _)| (entity..entity + 0x2000).contains(address))
                .collect()
        }
    }

    #[test]
    fn distant_prefilter_skips_full_relation_and_name_reads() {
        let mut fixture = Fixture::new(&[(FAR_ENTITY, 7, 151.0)]);
        Fixture::put_name(&mut fixture.memory, FAR_ENTITY, b"Alice");
        let mut config = Fixture::config();
        config.names = true;
        let mut reader = fixture.reader();
        let frame = reader.read_frame(&config).unwrap();
        assert!(frame.entities.is_empty());
        let reads = reader.memory.reads();
        assert_eq!(
            Fixture::entity_reads(&reads, FAR_ENTITY),
            [(FAR_ENTITY + offsets::POSITION as u64, 12)]
        );
        #[cfg(debug_assertions)]
        assert_eq!(frame.read_calls, reads.len());
    }

    #[test]
    fn distance_prefilter_accepts_boundary_and_rejects_outside_and_non_finite() {
        for (position, expected) in [
            (150.0, 1),
            (f32::from_bits(0x4316_0001), 0),
            (f32::NAN, 0),
            (f32::INFINITY, 0),
        ] {
            let fixture = Fixture::new(&[(ENTITY, 1, position)]);
            let mut reader = fixture.reader();
            let frame = reader.read_frame(&Fixture::config()).unwrap();
            assert_eq!(frame.entities.len(), expected, "position={position:?}");
        }
    }

    #[test]
    fn failed_local_chain_keeps_esp_without_prefilter() {
        let mut fixture = Fixture::new(&[(ENTITY, 1, 151.0)]);
        Fixture::pointer(&mut fixture.memory, SLOT + 8, 0);
        let mut reader = fixture.reader();
        let frame = reader.read_frame(&Fixture::config()).unwrap();
        assert_eq!(frame.local_position, None);
        assert_eq!(frame.entities.len(), 1);
        assert_eq!(frame.entities[0].distance, 0.0);
        assert!(!reader
            .memory
            .reads()
            .contains(&(ENTITY + offsets::POSITION as u64, 12)));
    }

    #[test]
    fn dynamic_entity_data_is_fresh_on_every_frame() {
        let fixture = Fixture::new(&[(ENTITY, 1, 10.0)]);
        let mut reader = fixture.reader();
        let now = Instant::now();
        let first = reader.read_frame_at(&Fixture::config(), now).unwrap();
        assert_eq!(first.entities[0].velocity, Vec3::default());
        let memory = &mut reader.memory;
        Fixture::put(
            memory,
            ENTITY + offsets::TRANSFORM as u64,
            &vec(0.0, 1.0, 0.0),
        );
        Fixture::put(
            memory,
            ENTITY + offsets::TRANSFORM as u64 + 0x10,
            &vec(1.0, 0.0, 0.0),
        );
        Fixture::put(
            memory,
            ENTITY + offsets::TRANSFORM as u64 + 0x20,
            &vec(0.0, 0.0, 1.0),
        );
        Fixture::put(
            memory,
            ENTITY + offsets::POSITION as u64,
            &vec(11.0, 0.0, 0.0),
        );
        Fixture::put(
            memory,
            ENTITY + offsets::HEALTH as u64,
            &55.0_f32.to_le_bytes(),
        );
        Fixture::put(memory, ENTITY + offsets::BONES as u64, &vec(0.0, 0.5, 0.0));
        Fixture::put(memory, ENTITY + offsets::VISIBILITY as u64, &[0]);
        memory.reset_reads();
        let second = reader
            .read_frame_at(&Fixture::config(), now + Duration::from_secs(1))
            .unwrap();
        let entity = &second.entities[0];
        assert_eq!(entity.position.x, 11.0);
        assert_eq!(entity.health, 55.0);
        assert!(!entity.visible);
        assert_eq!(entity.bones[0].unwrap().x, 11.5);
        assert_eq!(entity.bones[0].unwrap().y, 0.0);
        assert_eq!(entity.velocity.x, 1.0);
        assert!(reader
            .memory
            .reads()
            .contains(&(ENTITY, offsets::ENTITY_READ_SIZE)));
    }

    #[test]
    fn full_read_failure_after_prefilter_drops_entity() {
        let fixture = Fixture::new(&[(ENTITY, 1, 10.0)]);
        let mut reader = GameReader::new(
            FollowReadFailure {
                memory: fixture.memory,
                failed_address: ENTITY,
            },
            crate::signatures::fixed_profile(BASE),
        );
        let frame = reader.read_frame(&Fixture::config()).unwrap();
        assert!(frame.entities.is_empty());
        // The injected full-record failure occurs before TestMemory can record
        // a successful read. The prefilter remains the last recorded access.
        assert_eq!(
            reader.memory.memory.reads().last(),
            Some(&(ENTITY + offsets::POSITION as u64, 12))
        );
    }

    #[test]
    fn name_cache_has_ttl_negative_entries_and_replay_identity() {
        let fixture = Fixture::new(&[(ENTITY, 1, 10.0)]);
        let mut reader = fixture.reader();
        let config = Config {
            names: true,
            ..Fixture::config()
        };
        let now = Instant::now();
        let first = reader.read_frame_at(&config, now).unwrap();
        assert_eq!(first.entities[0].name.as_deref(), Some("Alice"));
        assert!(reader.memory.reads().contains(&(ENTITY + offsets::NAME, 8)));
        reader.memory.reset_reads();
        reader
            .read_frame_at(&config, now + Duration::from_secs(4))
            .unwrap();
        assert!(!reader.memory.reads().contains(&(ENTITY + offsets::NAME, 8)));
        Fixture::put(&mut reader.memory, NAME, b"Other");
        reader.memory.reset_reads();
        reader
            .read_frame_at(&config, now + Duration::from_secs(5))
            .unwrap();
        assert!(reader.memory.reads().contains(&(ENTITY + offsets::NAME, 8)));
        let (pool_entry, _) = reader
            .memory
            .reads()
            .into_iter()
            .find(|(address, len)| *address == POOL && *len == 32)
            .unwrap();
        assert_eq!(pool_entry, POOL);
        // Same pointer with a new replay ID must not inherit the previous name.
        Fixture::pointer(&mut reader.memory, ENTITY + offsets::NAME, 0);
        reader
            .memory
            .put((POOL - BASE + 16 + 8) as usize, &2_u32.to_le_bytes());
        reader.memory.reset_reads();
        let reused = reader
            .read_frame_at(&config, now + Duration::from_secs(6))
            .unwrap();
        assert_eq!(reused.entities[0].name, None);
        reader.memory.reset_reads();
        let negative_hit = reader
            .read_frame_at(&config, now + Duration::from_secs(7))
            .unwrap();
        assert_eq!(negative_hit.entities[0].name, None);
        assert!(!reader.memory.reads().contains(&(ENTITY + offsets::NAME, 8)));
        reader.memory.reset_reads();
        reader
            .read_frame_at(&config, now + Duration::from_secs(11))
            .unwrap();
        assert!(reader.memory.reads().contains(&(ENTITY + offsets::NAME, 8)));
    }

    #[test]
    fn replay_entry_beyond_current_is_still_processed() {
        let mut fixture = Fixture::new(&[(ENTITY, 1, 10.0)]);
        Fixture::put(
            &mut fixture.memory,
            REPLAY + offsets::REPLAY_HEADER + 16,
            &0_u32.to_le_bytes(),
        );
        Fixture::put(
            &mut fixture.memory,
            REPLAY + offsets::REPLAY_HEADER + 8,
            &2_u32.to_le_bytes(),
        );
        let mut reader = fixture.reader();
        let frame = reader.read_frame(&Fixture::config()).unwrap();
        assert_eq!(frame.entities.len(), 1);
        #[cfg(debug_assertions)]
        assert_eq!((frame.replay.current, frame.replay.capacity), (0, 2));
    }

    #[test]
    fn mixed_pool_reduces_entity_reads_and_traverses_capacity() {
        let fixture = Fixture::new(&[(ENTITY, 1, 10.0), (FAR_ENTITY, 2, 200.0)]);
        let mut reader = fixture.reader();
        let frame = reader.read_frame(&Fixture::config()).unwrap();
        assert_eq!(frame.entities.len(), 1);
        #[cfg(debug_assertions)]
        assert_eq!(frame.active_entries, 2);
        let reads = reader.memory.reads();
        assert_eq!(
            Fixture::entity_reads(&reads, FAR_ENTITY),
            [(FAR_ENTITY + offsets::POSITION as u64, 12)]
        );
        assert_eq!(
            Fixture::entity_reads(&reads, ENTITY),
            [
                (ENTITY + offsets::POSITION as u64, 12),
                (ENTITY, offsets::ENTITY_READ_SIZE),
                (ENTITY + offsets::FOLLOW, 8),
            ]
        );
        let optimized_bytes: usize = reads.iter().map(|(_, size)| size).sum();
        assert_eq!(optimized_bytes, 1576);
        // The original full-read path adds 0x4B0 + follow read for the far entity,
        // rather than its 12-byte position prefilter.
        assert_eq!(optimized_bytes - 12 + offsets::ENTITY_READ_SIZE + 8, 2772);
        assert_eq!(reads.len(), 14);
        #[cfg(debug_assertions)]
        assert_eq!(frame.read_calls, reads.len());
    }
}
