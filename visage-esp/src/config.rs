use std::{
    fmt, fs,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};
use windows_sys::Win32::{
    Foundation::MAX_PATH,
    System::Com::CoTaskMemFree,
    UI::Shell::{FOLDERID_Documents, SHGetKnownFolderPath, KF_FLAG_DEFAULT},
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color(pub [f32; 4]);

impl Color {
    pub const WHITE: Self = Self([0.86, 0.95, 1.0, 0.95]);
    pub const PLAYER: Self = Self([0.25, 0.85, 1.0, 1.0]);
    pub const NPC: Self = Self([1.0, 0.68, 0.24, 0.9]);
}

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub enabled: bool,
    pub players: bool,
    pub boxes: bool,
    pub skeletons: bool,
    pub health: bool,
    /// Bottom by default so the distance label remains clear of a side bar.
    pub health_bar_bottom: bool,
    pub health_text: bool,
    pub box_fill: bool,
    pub head_marker: bool,
    pub skeleton_thickness: u32,
    pub distance: bool,
    pub names: bool,
    pub npcs: bool,
    pub show_menu: bool,
    /// Windows virtual-key code. Insert is the default for old configurations.
    pub menu_key: u32,
    pub max_distance: f32,
    pub target_hz: u32,
    pub name_refresh_secs: u64,
    pub exclude_from_capture: bool,
    pub secondary_display: bool,
    /// Clean-view mode hides the whole overlay locally as well as in capture.
    pub clean_view: bool,
    pub ids: bool,
    pub snaplines: bool,
    pub crosshair: bool,
    pub object_counter: bool,
    pub distance_fade: bool,
    pub show_dead: bool,
    pub raw_health: bool,
    pub radar: bool,
    pub radar_rotate: bool,
    pub aim_enabled: bool,
    pub aim_players: bool,
    pub aim_npcs: bool,
    pub aim_circle: bool,
    pub aim_sticky: bool,
    pub aim_maximum_lock: bool,
    pub aim_nearest_bone: bool,
    pub aim_bone_transition: bool,
    pub aim_hold_key: u32,
    pub aim_toggle: bool,
    pub aim_radius: f32,
    pub aim_release_radius: f32,
    pub aim_deadzone: f32,
    pub aim_distance: f32,
    pub aim_strength_h: f32,
    pub aim_strength_v: f32,
    pub aim_prediction_ms: f32,
    pub aim_smooth_ms: f32,
    pub aim_max_speed: f32,
    pub aim_switch_ms: f32,
    pub aim_lost_ms: f32,
    pub aim_bones_mask: u32,
    pub aim_bone: u32,
    pub aim_line_of_sight: bool,
    pub player_color: Color,
    pub npc_color: Color,
    pub player_skeleton_color: Color,
    pub npc_skeleton_color: Color,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            enabled: true,
            players: true,
            boxes: true,
            skeletons: true,
            health: true,
            health_bar_bottom: true,
            health_text: false,
            box_fill: false,
            head_marker: false,
            skeleton_thickness: 1,
            distance: true,
            names: true,
            npcs: false,
            show_menu: true,
            menu_key: 0x2D,
            max_distance: 150.0,
            target_hz: 70,
            name_refresh_secs: 5,
            exclude_from_capture: true,
            secondary_display: false,
            clean_view: false,
            ids: false,
            snaplines: false,
            crosshair: false,
            object_counter: true,
            distance_fade: false,
            show_dead: false,
            raw_health: false,
            radar: false,
            radar_rotate: true,
            aim_enabled: false,
            aim_players: true,
            aim_npcs: true,
            aim_circle: true,
            aim_sticky: true,
            aim_maximum_lock: false,
            aim_nearest_bone: false,
            aim_bone_transition: true,
            aim_hold_key: 66,
            aim_toggle: false,
            aim_radius: 140.0,
            aim_release_radius: 220.0,
            aim_deadzone: 0.0,
            aim_distance: 200.0,
            aim_strength_h: 60.0,
            aim_strength_v: 60.0,
            aim_prediction_ms: 80.0,
            aim_smooth_ms: 100.0,
            aim_max_speed: 180.0,
            aim_switch_ms: 180.0,
            aim_lost_ms: 100.0,
            aim_bones_mask: 1,
            aim_bone: 0,
            aim_line_of_sight: true,
            player_color: Color::PLAYER,
            npc_color: Color::NPC,
            player_skeleton_color: Color::WHITE,
            npc_skeleton_color: Color::WHITE,
        }
    }
}

pub fn valid_aim_key(key: u32, menu_key: u32) -> bool {
    matches!(key, 0x01..=0xFE)
        && !matches!(
            key,
            0 | 0x23 | 0x70..=0x72 | 0x79 | 0x10..=0x11 | 0x5B | 0x5C | 0xA0..=0xA3
        )
        && key != menu_key
}

pub fn valid_menu_key(key: u32) -> bool {
    matches!(key, 0x03..=0xFE)
        && !matches!(key, 0x23 | 0x70..=0x72 | 0x79 | 0x10..=0x12 | 0x5B | 0x5C | 0xA0..=0xA5)
}

fn validate_key(key: u32, default: u32) -> u32 {
    if valid_menu_key(key) {
        key
    } else {
        default
    }
}

fn validate_aim_key(key: u32, menu_key: u32) -> u32 {
    if valid_aim_key(key, menu_key) {
        key
    } else {
        66
    }
}

fn finite_clamp(value: f32, min: f32, max: f32) -> f32 {
    if value.is_finite() {
        value.clamp(min, max)
    } else {
        min
    }
}

pub fn storage_directory() -> Result<PathBuf, String> {
    let mut buffer = std::ptr::null_mut();
    let result = unsafe {
        SHGetKnownFolderPath(
            &FOLDERID_Documents,
            KF_FLAG_DEFAULT as u32,
            std::ptr::null_mut(),
            &mut buffer,
        )
    };
    if result < 0 || buffer.is_null() {
        return Err(format!(
            "Documents folder unavailable: HRESULT 0x{:08X}",
            result as u32
        ));
    }
    let length = (0..MAX_PATH as usize)
        .position(|index| unsafe { *buffer.add(index) } == 0)
        .ok_or_else(|| "Documents path is too long".to_owned());
    let path = length.map(|length| {
        PathBuf::from(String::from_utf16_lossy(unsafe {
            std::slice::from_raw_parts(buffer, length)
        }))
    });
    unsafe { CoTaskMemFree(buffer.cast()) };
    Ok(path?.join("godplays"))
}

pub fn remember_export(path: &Path) {
    let mut exports = session_exports()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if !exports.iter().any(|export| export == path) {
        exports.push(path.to_path_buf());
    }
}

pub fn is_session_export(path: &Path) -> bool {
    session_exports()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .iter()
        .any(|export| export == path)
}

pub fn take_session_exports() -> Vec<PathBuf> {
    std::mem::take(
        &mut *session_exports()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()),
    )
}

fn session_exports() -> &'static Mutex<Vec<PathBuf>> {
    static EXPORTS: OnceLock<Mutex<Vec<PathBuf>>> = OnceLock::new();
    EXPORTS.get_or_init(|| Mutex::new(Vec::new()))
}

impl Config {
    pub fn validate(&mut self) {
        self.max_distance = finite_clamp(self.max_distance, 10.0, 300.0);
        self.name_refresh_secs = self.name_refresh_secs.clamp(1, 60);
        // Capture exclusion is a supported per-window setting, not a forced mode.
        // Keep the saved choice so recording compatibility can be restored in the UI.
        // Migrate the previous fixed 60 Hz setting once; other explicit user choices survive.
        if self.target_hz == 60 {
            self.target_hz = 70;
        }
        self.target_hz = self.target_hz.clamp(15, 144);
        self.skeleton_thickness = self.skeleton_thickness.clamp(1, 5);
        self.menu_key = validate_key(self.menu_key, 0x2D);
        self.aim_hold_key = validate_aim_key(self.aim_hold_key, self.menu_key);
        self.aim_radius = finite_clamp(self.aim_radius, 10.0, 1000.0);
        self.aim_release_radius =
            finite_clamp(self.aim_release_radius, 10.0, 1200.0).max(self.aim_radius);
        self.aim_deadzone = finite_clamp(self.aim_deadzone, 0.0, 200.0);
        self.aim_distance = finite_clamp(self.aim_distance, 1.0, 2000.0);
        self.aim_strength_h = finite_clamp(self.aim_strength_h, 0.0, 100.0);
        self.aim_strength_v = finite_clamp(self.aim_strength_v, 0.0, 100.0);
        self.aim_prediction_ms = finite_clamp(self.aim_prediction_ms, 0.0, 300.0);
        self.aim_smooth_ms = finite_clamp(self.aim_smooth_ms, 0.0, 1000.0);
        self.aim_max_speed = finite_clamp(self.aim_max_speed, 0.0, 4000.0);
        self.aim_switch_ms = finite_clamp(self.aim_switch_ms, 0.0, 2000.0);
        self.aim_lost_ms = finite_clamp(self.aim_lost_ms, 0.0, 2000.0);
        self.aim_bones_mask &= 0x1FF;
        if self.aim_bones_mask == 0 {
            self.aim_bones_mask = 1;
        }
        self.aim_bone = self.aim_bone.min(8);
        if self.aim_bones_mask & (1 << self.aim_bone) == 0 {
            self.aim_bone = self.aim_bones_mask.trailing_zeros();
        }
        for color in [
            &mut self.player_color,
            &mut self.npc_color,
            &mut self.player_skeleton_color,
            &mut self.npc_skeleton_color,
        ] {
            for channel in color.0 {
                if !channel.is_finite() {
                    *color = Color::WHITE;
                    break;
                }
            }
            for channel in &mut color.0 {
                *channel = channel.clamp(0.0, 1.0);
            }
        }
    }

    pub fn load() -> Self {
        let directory = storage_directory().ok();
        let mut current = directory
            .as_deref()
            .map_or_else(Self::default, Self::load_from_directory);
        current.validate();
        if directory
            .as_ref()
            .is_some_and(|directory| directory.join("godplays.json").is_file())
        {
            return current;
        }
        let legacy = std::env::current_exe()
            .ok()
            .and_then(|path| path.parent().map(PathBuf::from))
            .filter(|legacy| {
                Some(legacy.as_path()) != directory.as_deref()
                    && (legacy.join("godplays.json").is_file()
                        || legacy.join("visage.json").is_file())
            });
        legacy.as_deref().map_or(current, Self::load_from_directory)
    }

    fn load_from_directory(directory: &std::path::Path) -> Self {
        let primary = directory.join("godplays.json");
        let legacy = directory.join("visage.json");
        let loaded = fs::read_to_string(&primary)
            .ok()
            .and_then(|text| Self::from_json(&text))
            .or_else(|| {
                fs::read_to_string(&legacy)
                    .ok()
                    .and_then(|text| Self::from_json(&text))
            });
        let mut config = loaded.unwrap_or_default();
        config.validate();
        config
    }

    pub fn save(&self) -> Result<(), String> {
        let directory = storage_directory()?;
        fs::create_dir_all(&directory)
            .map_err(|error| format!("create config directory {}: {error}", directory.display()))?;
        self.save_to(&directory.join("godplays.json"))
    }

    pub fn export_to(&self, path: &Path) -> Result<(), String> {
        self.save_to(path)?;
        remember_export(path);
        Ok(())
    }

    fn save_to(&self, path: &std::path::Path) -> Result<(), String> {
        let temp = path.with_extension("json.tmp");
        fs::write(&temp, self.to_json()).map_err(|error| error.to_string())?;
        if let Err(error) = fs::rename(&temp, path) {
            // std::fs::rename cannot replace an existing file on Windows.
            if path.exists() {
                fs::remove_file(path).map_err(|remove_error| {
                    format!("save {path:?}: {error}; replace: {remove_error}")
                })?;
                fs::rename(&temp, path).map_err(|error| error.to_string())?;
            } else {
                return Err(error.to_string());
            }
        }
        Ok(())
    }

    fn to_json(&self) -> String {
        let mut output = String::from("{\n");
        for (key, value) in [
            ("enabled", self.enabled),
            ("players", self.players),
            ("boxes", self.boxes),
            ("skeletons", self.skeletons),
            ("health", self.health),
            ("health_bar_bottom", self.health_bar_bottom),
            ("health_text", self.health_text),
            ("box_fill", self.box_fill),
            ("head_marker", self.head_marker),
            ("distance", self.distance),
            ("names", self.names),
            ("npcs", self.npcs),
            ("show_menu", self.show_menu),
            ("exclude_from_capture", self.exclude_from_capture),
            ("secondary_display", self.secondary_display),
            ("clean_view", self.clean_view),
            ("ids", self.ids),
            ("snaplines", self.snaplines),
            ("crosshair", self.crosshair),
            ("object_counter", self.object_counter),
            ("distance_fade", self.distance_fade),
            ("show_dead", self.show_dead),
            ("raw_health", self.raw_health),
            ("radar", self.radar),
            ("radar_rotate", self.radar_rotate),
            ("aim_enabled", self.aim_enabled),
            ("aim_players", self.aim_players),
            ("aim_npcs", self.aim_npcs),
            ("aim_circle", self.aim_circle),
            ("aim_sticky", self.aim_sticky),
            ("aim_maximum_lock", self.aim_maximum_lock),
            ("aim_nearest_bone", self.aim_nearest_bone),
            ("aim_bone_transition", self.aim_bone_transition),
            ("aim_toggle", self.aim_toggle),
            ("aim_line_of_sight", self.aim_line_of_sight),
        ] {
            output.push_str(&format!("  \"{key}\": {value},\n"));
        }
        output.push_str(&format!(
            "  \"max_distance\": {},\n  \"target_hz\": {},\n  \"skeleton_thickness\": {},\n  \"name_refresh_secs\": {},\n  \"menu_key\": {},\n  \"aim_hold_key\": {},\n  \"aim_radius\": {},\n  \"aim_release_radius\": {},\n  \"aim_deadzone\": {},\n  \"aim_distance\": {},\n  \"aim_strength_h\": {},\n  \"aim_strength_v\": {},\n  \"aim_prediction_ms\": {},\n  \"aim_smooth_ms\": {},\n  \"aim_max_speed\": {},\n  \"aim_switch_ms\": {},\n  \"aim_lost_ms\": {},\n  \"aim_bones_mask\": {},\n  \"aim_bone\": {},\n",
            self.max_distance,
            self.target_hz,
            self.skeleton_thickness,
            self.name_refresh_secs,
            self.menu_key,
            self.aim_hold_key,
            self.aim_radius,
            self.aim_release_radius,
            self.aim_deadzone,
            self.aim_distance,
            self.aim_strength_h,
            self.aim_strength_v,
            self.aim_prediction_ms,
            self.aim_smooth_ms,
            self.aim_max_speed,
            self.aim_switch_ms,
            self.aim_lost_ms,
            self.aim_bones_mask,
            self.aim_bone
        ));
        for (key, color) in [
            ("player_color", self.player_color),
            ("npc_color", self.npc_color),
            ("player_skeleton_color", self.player_skeleton_color),
            ("npc_skeleton_color", self.npc_skeleton_color),
        ] {
            output.push_str(&format!(
                "  \"{key}\": [{}, {}, {}, {}],\n",
                color.0[0], color.0[1], color.0[2], color.0[3]
            ));
        }
        output.push_str("  \"version\": 1\n}\n");
        output
    }

    // Small, allocation-free JSON tokenizer; the file is local and entirely optional.
    fn from_json(text: &str) -> Option<Self> {
        let tokens = Json::tokenize(text).ok()?;
        let mut parser = Json {
            tokens: &tokens,
            cursor: 0,
        };
        let mut config = Self::default();
        parser.object(|key, parser| match key {
            "enabled" => parser.boolean(|value| config.enabled = value),
            "players" => parser.boolean(|value| config.players = value),
            "boxes" => parser.boolean(|value| config.boxes = value),
            "skeletons" => parser.boolean(|value| config.skeletons = value),
            "health" => parser.boolean(|value| config.health = value),
            "health_bar_bottom" => parser.boolean(|value| config.health_bar_bottom = value),
            "health_text" => parser.boolean(|value| config.health_text = value),
            "box_fill" => parser.boolean(|value| config.box_fill = value),
            "head_marker" => parser.boolean(|value| config.head_marker = value),
            "distance" => parser.boolean(|value| config.distance = value),
            "names" => parser.boolean(|value| config.names = value),
            "npcs" => parser.boolean(|value| config.npcs = value),
            "show_menu" => parser.boolean(|value| config.show_menu = value),
            "exclude_from_capture" => parser.boolean(|value| config.exclude_from_capture = value),
            "secondary_display" => parser.boolean(|value| config.secondary_display = value),
            "clean_view" => parser.boolean(|value| config.clean_view = value),
            "ids" => parser.boolean(|value| config.ids = value),
            "snaplines" => parser.boolean(|value| config.snaplines = value),
            "crosshair" => parser.boolean(|value| config.crosshair = value),
            "object_counter" => parser.boolean(|value| config.object_counter = value),
            "distance_fade" => parser.boolean(|value| config.distance_fade = value),
            "show_dead" => parser.boolean(|value| config.show_dead = value),
            "raw_health" => parser.boolean(|value| config.raw_health = value),
            "radar" => parser.boolean(|value| config.radar = value),
            "radar_rotate" => parser.boolean(|value| config.radar_rotate = value),
            "aim_enabled" => parser.boolean(|value| config.aim_enabled = value),
            "aim_players" => parser.boolean(|value| config.aim_players = value),
            "aim_npcs" => parser.boolean(|value| config.aim_npcs = value),
            "aim_circle" => parser.boolean(|value| config.aim_circle = value),
            "aim_sticky" => parser.boolean(|value| config.aim_sticky = value),
            "aim_maximum_lock" => parser.boolean(|value| config.aim_maximum_lock = value),
            "aim_nearest_bone" => parser.boolean(|value| config.aim_nearest_bone = value),
            "aim_bone_transition" => parser.boolean(|value| config.aim_bone_transition = value),
            "aim_toggle" => parser.boolean(|value| config.aim_toggle = value),
            "aim_line_of_sight" => parser.boolean(|value| config.aim_line_of_sight = value),
            "max_distance" => parser.number(|value| config.max_distance = value as f32),
            "target_hz" => parser.number(|value| config.target_hz = value as u32),
            "skeleton_thickness" => parser.number(|value| config.skeleton_thickness = value as u32),
            "name_refresh_secs" => parser.number(|value| config.name_refresh_secs = value as u64),
            "menu_key" => parser.number(|value| {
                if (0.0..=255.0).contains(&value) && value.fract() == 0.0 {
                    config.menu_key = value as u32;
                }
            }),
            "aim_hold_key" => parser.number(|value| {
                if (0.0..=255.0).contains(&value) && value.fract() == 0.0 {
                    config.aim_hold_key = value as u32;
                }
            }),
            "aim_radius" => parser.number(|value| config.aim_radius = value as f32),
            "aim_release_radius" => parser.number(|value| config.aim_release_radius = value as f32),
            "aim_deadzone" => parser.number(|value| config.aim_deadzone = value as f32),
            "aim_distance" => parser.number(|value| config.aim_distance = value as f32),
            "aim_strength_h" => parser.number(|value| config.aim_strength_h = value as f32),
            "aim_strength_v" => parser.number(|value| config.aim_strength_v = value as f32),
            "aim_prediction_ms" => parser.number(|value| config.aim_prediction_ms = value as f32),
            "aim_smooth_ms" => parser.number(|value| config.aim_smooth_ms = value as f32),
            "aim_max_speed" => parser.number(|value| config.aim_max_speed = value as f32),
            "aim_switch_ms" => parser.number(|value| config.aim_switch_ms = value as f32),
            "aim_lost_ms" => parser.number(|value| config.aim_lost_ms = value as f32),
            "aim_bones_mask" => parser.number(|value| config.aim_bones_mask = value as u32),
            "aim_bone" => parser.number(|value| config.aim_bone = value as u32),
            "player_color" => parser.color(|value| config.player_color = Color(value)),
            "npc_color" => parser.color(|value| config.npc_color = Color(value)),
            "player_skeleton_color" => {
                parser.color(|value| config.player_skeleton_color = Color(value))
            }
            "npc_skeleton_color" => parser.color(|value| config.npc_skeleton_color = Color(value)),
            _ => parser.skip_value(),
        })?;
        (parser.cursor == tokens.len()).then_some(config)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Token<'a> {
    ObjectStart,
    ObjectEnd,
    ArrayStart,
    ArrayEnd,
    Colon,
    Comma,
    String(&'a str),
    Number(f64),
    Bool(bool),
    Null,
}

struct Json<'a> {
    tokens: &'a [Token<'a>],
    cursor: usize,
}

impl<'a> Json<'a> {
    fn tokenize(text: &'a str) -> Result<Vec<Token<'a>>, String> {
        let mut tokens = Vec::new();
        let mut cursor = 0;
        while cursor < text.len() {
            let rest = &text[cursor..];
            let byte = rest.as_bytes()[0];
            let token = match byte {
                b'{' => Some(Token::ObjectStart),
                b'}' => Some(Token::ObjectEnd),
                b'[' => Some(Token::ArrayStart),
                b']' => Some(Token::ArrayEnd),
                b':' => Some(Token::Colon),
                b',' => Some(Token::Comma),
                b'"' => {
                    let end = rest[1..]
                        .find('"')
                        .map(|offset| offset + 1)
                        .ok_or("unterminated string")?;
                    let value = &rest[1..end];
                    if value.contains('\\') {
                        return Err("escaped strings are not supported".into());
                    }
                    tokens.push(Token::String(value));
                    cursor += end + 1;
                    continue;
                }
                _ if byte.is_ascii_whitespace() => {
                    cursor += 1;
                    continue;
                }
                _ => {
                    let end = rest
                        .find(|character: char| {
                            character.is_ascii_whitespace()
                                || matches!(character, ',' | '}' | ']' | ':' | '{' | '[')
                        })
                        .unwrap_or(rest.len());
                    let value = &rest[..end];
                    let token = match value {
                        "true" => Token::Bool(true),
                        "false" => Token::Bool(false),
                        "null" => Token::Null,
                        _ => Token::Number(value.parse().map_err(|_| "invalid JSON value")?),
                    };
                    tokens.push(token);
                    cursor += end;
                    continue;
                }
            };
            if let Some(token) = token {
                tokens.push(token);
            }
            cursor += 1;
        }
        Ok(tokens)
    }

    fn take(&mut self) -> Option<Token<'a>> {
        let token = self.tokens.get(self.cursor).copied()?;
        self.cursor += 1;
        Some(token)
    }

    fn expect(&mut self, expected: Token<'_>) -> Option<()> {
        let token = self.take()?;
        (std::mem::discriminant(&token) == std::mem::discriminant(&expected)).then_some(())
    }

    fn object(&mut self, mut field: impl FnMut(&str, &mut Self) -> Option<()>) -> Option<Self> {
        self.expect(Token::ObjectStart)?;
        if self.take_if(Token::ObjectEnd) {
            return Some(Self {
                tokens: &[],
                cursor: 0,
            });
        }
        loop {
            let Token::String(key) = self.take()? else {
                return None;
            };
            self.expect(Token::Colon)?;
            field(key, self)?;
            if self.take_if(Token::ObjectEnd) {
                return Some(Self {
                    tokens: &[],
                    cursor: 0,
                });
            }
            self.expect(Token::Comma)?;
        }
    }

    fn boolean(&mut self, set: impl FnOnce(bool)) -> Option<()> {
        let Token::Bool(value) = self.take()? else {
            return None;
        };
        set(value);
        Some(())
    }

    fn number(&mut self, set: impl FnOnce(f64)) -> Option<()> {
        let Token::Number(value) = self.take()? else {
            return None;
        };
        if value.is_finite() {
            set(value);
        }
        Some(())
    }

    fn color(&mut self, set: impl FnOnce([f32; 4])) -> Option<()> {
        self.expect(Token::ArrayStart)?;
        let mut color = [0.0; 4];
        for (index, channel) in color.iter_mut().enumerate() {
            if index != 0 {
                self.expect(Token::Comma)?;
            }
            let Token::Number(value) = self.take()? else {
                return None;
            };
            *channel = value as f32;
        }
        self.expect(Token::ArrayEnd)?;
        set(color);
        Some(())
    }

    fn take_if(&mut self, expected: Token<'_>) -> bool {
        let matches = self.tokens.get(self.cursor).is_some_and(|token| {
            std::mem::discriminant(token) == std::mem::discriminant(&expected)
        });
        if matches {
            self.cursor += 1;
        }
        matches
    }

    fn skip_value(&mut self) -> Option<()> {
        match self.take()? {
            Token::ArrayStart => {
                while !self.take_if(Token::ArrayEnd) {
                    self.skip_value()?;
                    self.take_if(Token::Comma);
                }
            }
            Token::ObjectStart => {
                while !self.take_if(Token::ObjectEnd) {
                    self.take()?;
                    self.expect(Token::Colon)?;
                    self.skip_value()?;
                    self.take_if(Token::Comma);
                }
            }
            Token::Number(_) | Token::Bool(_) | Token::String(_) | Token::Null => {}
            _ => return None,
        }
        Some(())
    }
}

impl fmt::Display for Config {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} Hz, {} m", self.target_hz, self.max_distance)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_round_trip_without_dependencies() {
        let config = Config {
            health_bar_bottom: false,
            health_text: true,
            box_fill: true,
            head_marker: true,
            skeleton_thickness: 4,
            npcs: true,
            players: false,
            target_hz: 85,
            menu_key: 0x71,
            ..Config::default()
        };
        assert_eq!(Config::from_json(&config.to_json()), Some(config));
        let mut migrated = Config::from_json(r#"{"target_hz": 60}"#).unwrap();
        migrated.validate();
        assert_eq!(migrated.target_hz, 70);
        let mut selected = Config::from_json(r#"{"target_hz": 75}"#).unwrap();
        selected.validate();
        assert_eq!(selected.target_hz, 75);

        let mut legacy = Config::from_json(r#"{"menu_key": 0}"#).unwrap();
        legacy.validate();
        assert_eq!(legacy.menu_key, 0x2D);
        assert_eq!(
            Config::from_json(r#"{"menu_key": 113}"#).unwrap().menu_key,
            0x71
        );
    }

    #[test]
    fn partial_and_invalid_config_is_bounded() {
        let mut config = Config::from_json(r#"{"max_distance": 5000, "target_hz": 1000}"#).unwrap();
        config.validate();
        assert_eq!(config.max_distance, 300.0);
        assert_eq!(config.target_hz, 144);
        assert!(config.boxes);
        assert!(config.exclude_from_capture);
        assert!(config.health_bar_bottom);
        assert!(!config.health_text);
        assert!(!config.box_fill);
        assert!(!config.head_marker);
        assert_eq!(config.skeleton_thickness, 1);
        for requested in [false, true] {
            let text = format!(r#"{{"exclude_from_capture": {requested}}}"#);
            let mut config = Config::from_json(&text).unwrap();
            config.validate();
            assert_eq!(config.exclude_from_capture, requested);
        }
    }

    #[test]
    fn alt_keys_are_valid_for_aim_and_survive_config() {
        for key in [0x12, 0xA4, 0xA5] {
            assert!(valid_aim_key(key, 0x2D));
            let mut config = Config::from_json(&format!(r#"{{"aim_hold_key": {key}}}"#)).unwrap();
            config.validate();
            assert_eq!(config.aim_hold_key, key);
            assert_eq!(Config::from_json(&config.to_json()), Some(config));
        }
        assert!(!valid_aim_key(0x10, 0x2D));
        assert!(!valid_aim_key(0x11, 0x2D));
        assert!(!valid_aim_key(0x2D, 0x2D));
    }

    #[test]
    fn saving_twice_replaces_existing_file() {
        let path = std::env::temp_dir().join(format!("godplays-test-{}.json", std::process::id()));
        let config = Config {
            skeleton_thickness: 3,
            health_text: true,
            box_fill: true,
            head_marker: true,
            ..Config::default()
        };
        config.save_to(&path).unwrap();
        let mut config = Config::from_json(&fs::read_to_string(&path).unwrap()).unwrap();
        config.max_distance = 250.0;
        config.skeleton_thickness = 4;
        config.save_to(&path).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        fs::remove_file(&path).unwrap();
        let restored = Config::from_json(&text).unwrap();
        assert_eq!(restored.max_distance, 250.0);
        assert_eq!(restored.skeleton_thickness, 4);
        assert!(restored.health_text && restored.box_fill && restored.head_marker);
    }

    #[test]
    fn legacy_visage_is_read_without_deleting_it() {
        let root = std::env::temp_dir().join(format!("godplays-migration-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let legacy = root.join("visage.json");
        let config = Config {
            max_distance: 225.0,
            ..Config::default()
        };
        fs::write(&legacy, config.to_json()).unwrap();
        let loaded = Config::load_from_directory(&root);
        assert_eq!(loaded.max_distance, 225.0);
        assert!(legacy.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn export_does_not_write_the_primary_config() {
        let root = std::env::temp_dir().join(format!("godplays-export-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let primary = root.join("godplays.json");
        let exported = root.join("selected").join("settings.json");
        fs::create_dir_all(exported.parent().unwrap()).unwrap();
        Config::default().export_to(&exported).unwrap();
        assert!(!primary.exists());
        assert_eq!(
            Config::from_json(&fs::read_to_string(&exported).unwrap()),
            Some(Config::default())
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unknown_nested_fields_and_trailing_garbage() {
        assert!(Config::from_json(r#"{"future": {"nested": [1, true, null]}}"#).is_some());
        assert!(Config::from_json(r#"{"boxes": true} trailing"#).is_none());
    }
}
