use std::sync::{Arc, RwLock};

use crate::{
    aim::Selection,
    canvas::{Canvas, Rgba, ScreenPoint},
    config::Config,
    game::{EntityKind, Frame, Snapshot},
};

const TARGET_COLOR: Rgba = Rgba(255, 211, 107, 255);
const TARGET_TICK_COLOR: Rgba = Rgba(255, 211, 107, 220);
const AIM_MARKER_RADIUS: f32 = 2.0;
const AIM_MARKER_TICK: f32 = 3.5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoticeSeverity {
    Info,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatusNotice {
    pub text: String,
    pub severity: NoticeSeverity,
}

impl StatusNotice {
    pub fn info(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            severity: NoticeSeverity::Info,
        }
    }

    pub fn error(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            severity: NoticeSeverity::Error,
        }
    }
}

impl From<&str> for StatusNotice {
    fn from(text: &str) -> Self {
        Self::info(text)
    }
}

impl From<String> for StatusNotice {
    fn from(text: String) -> Self {
        Self::info(text)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Viewport {
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    None,
    Tab(usize),
    Checkbox(usize),
    Slider(usize),
    BindMenu,
    BindAim,
    BoneCycle,
    BoneMask(usize),
    ColorCycle(usize),
    Drag,
    Close,
    Save,
    Export,
    Exit,
    Wipe,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BindTarget {
    #[default]
    None,
    Menu,
    Aim,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct MenuState {
    pub tab: usize,
    pub binding: BindTarget,
    /// Mouse button that opened binding; it cannot become the new binding.
    pub binding_block: Option<u32>,
    pub menu_offset: [f32; 2],
    pub wipe_armed: bool,
}

pub const MIN_DISTANCE: f32 = 10.0;
pub const MAX_DISTANCE: f32 = 300.0;
pub const EMPTY_RECT: Rect = Rect {
    left: 0.0,
    top: 0.0,
    right: 0.0,
    bottom: 0.0,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl Rect {
    fn contains(self, x: f32, y: f32) -> bool {
        self.right > self.left
            && (self.left..self.right).contains(&x)
            && (self.top..self.bottom).contains(&y)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MenuLayout {
    pub panel: Rect,
    pub sidebar_width: f32,
    pub scale: f32,
    pub tabs: [Rect; 4],
    pub options: [Rect; 14],
    pub sliders: [Rect; 6],
    pub bind_menu: Rect,
    pub bind_aim: Rect,
    pub bones: [Rect; 9],
    pub colors: [Rect; 4],
    pub save: Rect,
    pub export: Rect,
    pub exit: Rect,
    pub wipe: Rect,
    pub titlebar: Rect,
    pub close: Rect,
}

#[cfg(test)]
pub fn menu_layout(viewport: Viewport, tab: usize) -> MenuLayout {
    menu_layout_at(viewport, tab, [0.0, 0.0])
}

pub fn menu_layout_at(viewport: Viewport, tab: usize, offset: [f32; 2]) -> MenuLayout {
    // Keep the menu a compact tool window, rather than scaling it into a
    // full-screen dashboard on large game viewports.
    let margin = 8.0_f32.min(viewport.width / 2.0).min(viewport.height / 2.0);
    let scale = (viewport.width / 720.0)
        .min(viewport.height / 560.0)
        .min(((viewport.width - margin * 2.0) / 720.0).max(0.0))
        .min(((viewport.height - margin * 2.0) / 560.0).max(0.0))
        .clamp(0.65, 1.0);
    let width = 720.0 * scale;
    let height = 560.0 * scale;
    let x = (((viewport.width - width) / 2.0).max(margin) + offset[0])
        .clamp(margin, (viewport.width - width - margin).max(margin));
    let y = (((viewport.height - height) / 2.0).max(margin) + offset[1])
        .clamp(margin, (viewport.height - height - margin).max(margin));
    let side = 136.0 * scale;
    let content_x = x + side + 16.0 * scale;
    let content_width = width - side - 32.0 * scale;
    let column_width = (content_width - 16.0 * scale) / 2.0;
    let right = content_x + column_width + 16.0 * scale;
    let row = |left, top, width, height| Rect {
        left,
        top: y + top * scale,
        right: left + width,
        bottom: y + (top + height) * scale,
    };
    let mut options = [EMPTY_RECT; 14];
    for (index, option) in options.iter_mut().enumerate() {
        // The selector uses the free sidebar area instead of covering the
        // bone-grid heading and sliders in the main content column.
        if tab == 1 && index == 10 {
            *option = row(x + 10.0 * scale, 268.0, side - 20.0 * scale, 28.0);
        } else {
            *option = row(
                if index % 2 == 0 { content_x } else { right },
                120.0 + (index / 2) as f32 * 32.0,
                column_width,
                26.0,
            );
        }
    }
    let mut sliders = [EMPTY_RECT; 6];
    for (index, slider) in sliders.iter_mut().enumerate() {
        *slider = row(
            if index % 2 == 0 { content_x } else { right },
            match tab {
                1 => 404.0 + (index / 2) as f32 * 45.0,
                2 => 133.0 + (index / 2) as f32 * 74.0,
                _ => 404.0 + (index / 2) as f32 * 42.0,
            },
            column_width,
            22.0,
        );
    }
    let action_width = side - 20.0 * scale;
    let bone_width = (content_width - 8.0 * scale) / 3.0;
    let mut bones = [EMPTY_RECT; 9];
    for (index, bone) in bones.iter_mut().enumerate() {
        *bone = row(
            content_x + (index % 3) as f32 * (bone_width + 4.0 * scale),
            302.0 + (index / 3) as f32 * 26.0,
            bone_width,
            24.0,
        );
    }
    let colors = std::array::from_fn(|index| {
        row(
            if index % 2 == 0 { content_x } else { right },
            338.0 + (index / 2) as f32 * 36.0,
            column_width,
            30.0,
        )
    });
    MenuLayout {
        panel: Rect {
            left: x,
            top: y,
            right: x + width,
            bottom: y + height,
        },
        sidebar_width: side,
        scale,
        tabs: std::array::from_fn(|index| {
            row(
                x + 10.0 * scale,
                70.0 + index as f32 * 42.0,
                side - 20.0 * scale,
                36.0,
            )
        }),
        options,
        sliders,
        bind_menu: row(content_x, 496.0, column_width, 26.0),
        bind_aim: row(right, 496.0, column_width, 26.0),
        bones,
        colors,
        save: row(x + 10.0 * scale, 302.0, action_width, 30.0),
        export: row(x + 10.0 * scale, 340.0, action_width, 30.0),
        exit: row(x + 10.0 * scale, 378.0, action_width, 30.0),
        wipe: row(x + 10.0 * scale, 416.0, action_width, 30.0),
        titlebar: row(x, 0.0, width - 42.0 * scale, 42.0),
        close: row(x + width - 32.0 * scale, 10.0, 24.0, 24.0),
    }
}

pub fn slider_distance(x: f32, slider: Rect) -> f32 {
    slider_value(x, slider, MIN_DISTANCE, MAX_DISTANCE, 10.0)
}

fn slider_value(x: f32, slider: Rect, min: f32, max: f32, step: f32) -> f32 {
    let fraction = ((x - slider.left) / (slider.right - slider.left)).clamp(0.0, 1.0);
    ((min + fraction * (max - min)) / step).round() * step
}

pub fn slider_thickness(x: f32, slider: Rect) -> u32 {
    slider_value(x, slider, 1.0, 5.0, 1.0) as u32
}

pub fn apply_slider(config: &mut Config, tab: usize, index: usize, x: f32, rect: Rect) {
    let value = |min, max, step| slider_value(x, rect, min, max, step);
    match (tab, index) {
        (0, 0) => config.max_distance = slider_distance(x, rect),
        (0, 1) => config.skeleton_thickness = slider_thickness(x, rect),
        (1, 0) => config.aim_radius = value(10.0, 600.0, 5.0),
        (1, 1) => config.aim_release_radius = value(10.0, 800.0, 5.0),
        (1, 2) => config.aim_strength_h = value(0.0, 100.0, 1.0),
        (1, 3) => config.aim_strength_v = value(0.0, 100.0, 1.0),
        (2, 0) => config.aim_distance = value(10.0, 2000.0, 10.0),
        (2, 1) => config.aim_prediction_ms = value(0.0, 300.0, 5.0),
        (2, 2) => config.aim_smooth_ms = value(0.0, 1000.0, 10.0),
        (2, 3) => config.aim_max_speed = value(0.0, 2000.0, 10.0),
        (2, 4) => config.aim_switch_ms = value(0.0, 1000.0, 10.0),
        (2, 5) => config.aim_lost_ms = value(0.0, 1000.0, 10.0),
        _ => {}
    }
    config.validate();
}

const MAX_PLAYER_HEALTH: f32 = 200.0;
/// Indices from the original renderer's edge table at 0x26A6D0.
pub const SKELETON_EDGES: [(usize, usize); 5] = [(0, 7), (7, 8), (8, 3), (3, 1), (8, 4)];
/// Display-only hypothesis for live testing; the recovered data does not name these points.
pub const BONE_LABELS: [&str; 9] = [
    "Голова",
    "Кисть Л",
    "Стопа Л",
    "Локоть Л",
    "Кисть П",
    "Стопа П",
    "Таз",
    "Шея",
    "Грудь",
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EntityBounds {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    pub center_x: f32,
}

pub fn entity_bounds(
    frame: &Frame,
    entity: &crate::game::Entity,
    viewport: Viewport,
) -> Option<EntityBounds> {
    let mut points = entity
        .bones
        .iter()
        .flatten()
        .filter_map(|bone| crate::projection::project(&frame.camera, *bone, viewport));
    let first = points.next()?;
    let (mut left, mut top, mut right, mut bottom) = (first.x, first.y, first.x, first.y);
    let mut sum_x = first.x;
    let mut count = 1.0;
    for point in points {
        left = left.min(point.x);
        right = right.max(point.x);
        top = top.min(point.y);
        bottom = bottom.max(point.y);
        sum_x += point.x;
        count += 1.0;
    }
    let width = (right - left)
        .max((bottom - top) * 0.42)
        .clamp(8.0, viewport.width / 3.0);
    let center_x = (sum_x / count).clamp(left, right);
    Some(EntityBounds {
        left: center_x - width / 2.0,
        top,
        right: center_x + width / 2.0,
        bottom,
        center_x,
    })
}

pub struct HealthBar {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

pub fn health_bar(bounds: EntityBounds, bottom: bool) -> HealthBar {
    if bottom {
        HealthBar {
            left: bounds.left,
            top: bounds.bottom + 5.0,
            right: bounds.right,
            bottom: bounds.bottom + 7.0,
        }
    } else {
        HealthBar {
            left: bounds.left - 7.0,
            top: bounds.top,
            right: bounds.left - 4.0,
            bottom: bounds.bottom,
        }
    }
}

pub fn health_text(health: f32, raw: bool) -> String {
    if raw {
        format!("{health:.1}")
    } else {
        format!("{health:.0} HP")
    }
}

fn centered_text_x(bounds: EntityBounds, text_width: f32) -> f32 {
    bounds.center_x - text_width / 2.0
}

pub fn health_text_y(bounds: EntityBounds, bar: HealthBar, bottom: bool) -> f32 {
    if bottom {
        bar.top - 10.0
    } else {
        bounds.bottom + 7.0
    }
}

pub fn distance_text_y(bounds: EntityBounds, health_bar: bool, health_text: bool) -> f32 {
    bounds.bottom
        + if health_bar && health_text {
            11.0
        } else if health_text {
            19.0
        } else {
            7.0
        }
}

fn health_text_enabled(config: &Config) -> bool {
    config.health_text && (!config.health_bar_bottom || config.health)
}

pub fn health_text_for_layout(
    bounds: EntityBounds,
    config: &Config,
    health: f32,
) -> Option<(String, f32)> {
    health_text_enabled(config)
        .then(|| health_text(health, config.raw_health))
        .map(|text| {
            let bar = health_bar(bounds, config.health_bar_bottom);
            (text, health_text_y(bounds, bar, config.health_bar_bottom))
        })
}

pub fn target_box_enabled(config: &Config, pointer: u64, target: Option<Selection>) -> bool {
    config.boxes && target.is_some_and(|target| target.pointer == pointer)
}

pub fn marker_geometry(point: ScreenPoint) -> (f32, f32, ScreenPoint, ScreenPoint) {
    (
        AIM_MARKER_RADIUS,
        1.0,
        ScreenPoint {
            x: point.x - AIM_MARKER_TICK,
            y: point.y,
        },
        ScreenPoint {
            x: point.x + AIM_MARKER_TICK,
            y: point.y,
        },
    )
}

pub fn draw_health_bar(
    canvas: &mut Canvas,
    bounds: EntityBounds,
    config: &Config,
    health: f32,
    player: bool,
) {
    let bar = health_bar(bounds, config.health_bar_bottom);
    let max_health = if player { MAX_PLAYER_HEALTH } else { 100.0 };
    let ratio = (health / max_health).clamp(0.0, 1.0);
    canvas.fill_rect(
        bar.left,
        bar.top,
        bar.right,
        bar.bottom,
        Rgba(8, 13, 18, 220),
    );
    let color = if ratio > 0.5 {
        Rgba(87, 222, 132, 255)
    } else {
        Rgba(255, 99, 85, 255)
    };
    if config.health_bar_bottom {
        canvas.fill_rect(
            bar.left,
            bar.top,
            bar.left + (bar.right - bar.left) * ratio,
            bar.bottom,
            color,
        );
    } else {
        canvas.fill_rect(
            bar.left,
            bar.bottom - (bar.bottom - bar.top) * ratio,
            bar.right,
            bar.bottom,
            color,
        );
    }
    if config.health_bar_bottom && config.health_text {
        let text = health_text(health, config.raw_health);
        let x = centered_text_x(bounds, canvas.tiny_text_width(&text));
        canvas.tiny_text(
            x,
            health_text_y(bounds, bar, true),
            &text,
            Rgba::WHITE,
            true,
        );
    }
}

pub fn key_name(key: u32) -> String {
    match key {
        0x01 => "ЛКМ".into(),
        0x02 => "ПКМ".into(),
        0x04 => "СКМ".into(),
        0x05 => "Mouse X1".into(),
        0x06 => "Mouse X2".into(),
        0x08 => "Backspace".into(),
        0x09 => "Tab".into(),
        0x0D => "Enter".into(),
        0x10 => "Shift".into(),
        0x11 => "Ctrl".into(),
        0x12 => "Alt".into(),
        0x13 => "Pause".into(),
        0x14 => "Caps Lock".into(),
        0x1B => "Esc".into(),
        0x20 => "Space".into(),
        0x21 => "Page Up".into(),
        0x22 => "Page Down".into(),
        0x23 => "End".into(),
        0x24 => "Home".into(),
        0x25 => "Left".into(),
        0x26 => "Up".into(),
        0x27 => "Right".into(),
        0x28 => "Down".into(),
        0x2C => "Print Screen".into(),
        0x2D => "Insert".into(),
        0x2E => "Delete".into(),
        0x30..=0x39 | 0x41..=0x5A => char::from_u32(key).unwrap().to_string(),
        0x5B => "Left Win".into(),
        0x5C => "Right Win".into(),
        0x5D => "Apps".into(),
        0x60..=0x69 => format!("Num {}", key - 0x60),
        0x6A => "Num *".into(),
        0x6B => "Num +".into(),
        0x6D => "Num -".into(),
        0x6E => "Num .".into(),
        0x6F => "Num /".into(),
        0x70..=0x87 => format!("F{}", key - 0x6F),
        0x90 => "Num Lock".into(),
        0x91 => "Scroll Lock".into(),
        0xA0 => "Left Shift".into(),
        0xA1 => "Right Shift".into(),
        0xA2 => "Left Ctrl".into(),
        0xA3 => "Right Ctrl".into(),
        0xA4 => "Left Alt".into(),
        0xA5 => "Right Alt".into(),
        0xBA => ";".into(),
        0xBB => "=".into(),
        0xBC => ",".into(),
        0xBD => "-".into(),
        0xBE => ".".into(),
        0xBF => "/".into(),
        0xC0 => "`".into(),
        0xDB => "[".into(),
        0xDC => "\\".into(),
        0xDD => "]".into(),
        0xDE => "'".into(),
        _ => format!("VK {key:02X}"),
    }
}

#[cfg(test)]
pub fn hit_test(x: f32, y: f32, viewport: Viewport, tab: usize) -> Hit {
    hit_test_at(x, y, viewport, tab, [0.0, 0.0])
}

pub fn hit_test_at(x: f32, y: f32, viewport: Viewport, tab: usize, offset: [f32; 2]) -> Hit {
    let layout = menu_layout_at(viewport, tab, offset);
    if !layout.panel.contains(x, y) {
        return Hit::None;
    }
    if layout.close.contains(x, y) {
        return Hit::Close;
    }
    for (index, rect) in layout.tabs.iter().enumerate() {
        if rect.contains(x, y) {
            return Hit::Tab(index);
        }
    }
    if layout.wipe.contains(x, y) {
        return Hit::Wipe;
    }
    if layout.exit.contains(x, y) {
        return Hit::Exit;
    }
    if layout.save.contains(x, y) {
        return Hit::Save;
    }
    if layout.export.contains(x, y) {
        return Hit::Export;
    }
    if layout.bind_menu.contains(x, y) {
        return Hit::BindMenu;
    }
    if layout.bind_aim.contains(x, y) {
        return Hit::BindAim;
    }
    if tab == 1 {
        for (index, rect) in layout.bones.iter().enumerate() {
            if rect.contains(x, y) {
                return Hit::BoneMask(index);
            }
        }
    }
    if tab == 3 {
        for (index, rect) in layout.colors.iter().enumerate() {
            if rect.contains(x, y) {
                return Hit::ColorCycle(index);
            }
        }
    }
    let slider_count = match tab {
        0 => 2,
        1 => 4,
        2 => 6,
        _ => 0,
    };
    for (index, rect) in layout.sliders.iter().take(slider_count).enumerate() {
        if rect.contains(x, y) {
            return Hit::Slider(index);
        }
    }
    let option_count = match tab {
        0 => 14,
        1 => 11,
        3 => 11,
        _ => 0,
    };
    for (index, row) in layout.options.iter().take(option_count).enumerate() {
        if row.contains(x, y) {
            return if tab == 1 && index == 10 {
                Hit::BoneCycle
            } else {
                Hit::Checkbox(index)
            };
        }
    }
    if layout.titlebar.contains(x, y) {
        return Hit::Drag;
    }
    Hit::None
}

pub fn toggle(config: &mut Config, tab: usize, index: usize) {
    if tab == 1 && index == 10 {
        cycle_bone(config);
        return;
    }
    match (tab, index) {
        (0, 0) => config.enabled = !config.enabled,
        (0, 1) => config.players = !config.players,
        (0, 2) => config.npcs = !config.npcs,
        (0, 3) => config.boxes = !config.boxes,
        (0, 4) => config.skeletons = !config.skeletons,
        (0, 5) => config.health = !config.health,
        (0, 6) => config.names = !config.names,
        (0, 7) => config.distance = !config.distance,
        (0, 8) => config.health_bar_bottom = !config.health_bar_bottom,
        (0, 9) => config.health_text = !config.health_text,
        (0, 10) => config.box_fill = !config.box_fill,
        (0, 11) => config.head_marker = !config.head_marker,
        (0, 12) => config.clean_view = !config.clean_view,
        (0, 13) => config.show_dead = !config.show_dead,
        (1, 0) => config.aim_enabled = !config.aim_enabled,
        (1, 1) => config.aim_players = !config.aim_players,
        (1, 2) => config.aim_npcs = !config.aim_npcs,
        (1, 3) => config.aim_circle = !config.aim_circle,
        (1, 4) => config.aim_sticky = !config.aim_sticky,
        (1, 5) => config.aim_maximum_lock = !config.aim_maximum_lock,
        (1, 6) => config.aim_nearest_bone = !config.aim_nearest_bone,
        (1, 7) => config.aim_bone_transition = !config.aim_bone_transition,
        (1, 8) => config.aim_line_of_sight = !config.aim_line_of_sight,
        (1, 9) => config.aim_toggle = !config.aim_toggle,
        (3, 0) => config.ids = !config.ids,
        (3, 1) => config.snaplines = !config.snaplines,
        (3, 2) => config.crosshair = !config.crosshair,
        (3, 3) => config.object_counter = !config.object_counter,
        (3, 4) => config.distance_fade = !config.distance_fade,
        (3, 5) => config.show_dead = !config.show_dead,
        (3, 6) => config.raw_health = !config.raw_health,
        (3, 7) => config.radar = !config.radar,
        (3, 8) => config.radar_rotate = !config.radar_rotate,
        (3, 9) => config.exclude_from_capture = !config.exclude_from_capture,
        (3, 10) => config.secondary_display = !config.secondary_display,
        _ => {}
    }
}

pub fn cycle_bone(config: &mut Config) {
    for offset in 1..=9 {
        let bone = (config.aim_bone as usize + offset) % 9;
        if config.aim_bones_mask & (1 << bone) != 0 {
            config.aim_bone = bone as u32;
            break;
        }
    }
}

pub fn cycle_color(config: &mut Config, index: usize) {
    const PALETTE: [[f32; 4]; 8] = [
        [0.25, 0.85, 1.0, 1.0],
        [1.0, 0.68, 0.24, 1.0],
        [0.65, 0.40, 1.0, 1.0],
        [0.98, 0.32, 0.58, 1.0],
        [0.34, 0.90, 0.56, 1.0],
        [1.0, 0.85, 0.30, 1.0],
        [0.95, 0.95, 0.98, 1.0],
        [1.0, 0.30, 0.30, 1.0],
    ];
    let color = match index {
        0 => &mut config.player_color,
        1 => &mut config.npc_color,
        2 => &mut config.player_skeleton_color,
        3 => &mut config.npc_skeleton_color,
        _ => return,
    };
    let nearest = PALETTE
        .iter()
        .enumerate()
        .min_by(|(_, left), (_, right)| {
            let distance = |candidate: &[f32; 4]| {
                candidate
                    .iter()
                    .zip(color.0)
                    .map(|(a, b)| (a - b).powi(2))
                    .sum::<f32>()
            };
            distance(left).total_cmp(&distance(right))
        })
        .map_or(0, |(index, _)| index);
    *color = crate::config::Color(PALETTE[(nearest + 1) % PALETTE.len()]);
}

pub fn entity_enabled(entity: &crate::game::Entity, config: &Config) -> bool {
    (config.show_dead || entity.health > 0.0)
        && match entity.kind {
            EntityKind::Player => config.players,
            EntityKind::Npc => config.npcs,
        }
}

pub fn counter_enabled(config: &Config) -> bool {
    config.object_counter && !config.show_menu
}

pub fn draw(
    canvas: &mut Canvas,
    snapshot: &Snapshot,
    config: &Config,
    menu: MenuState,
    aim_target: Option<Selection>,
    notice: Option<StatusNotice>,
    viewport: Viewport,
) {
    let visible = if let Snapshot::Frame(frame) = snapshot {
        let visible = if config.enabled {
            let count = draw_frame(canvas, frame, config, viewport, aim_target);
            counter_enabled(config).then_some(count)
        } else if counter_enabled(config) {
            Some(visible_entity_count(frame, config, viewport))
        } else {
            None
        };
        if config.radar && frame.local_position.is_some() {
            draw_radar(canvas, frame, config, viewport, aim_target);
        }
        visible
    } else {
        None
    };
    if config.aim_circle && config.aim_enabled {
        canvas.circle(
            ScreenPoint {
                x: viewport.width * 0.5,
                y: viewport.height * 0.5,
            },
            config.aim_radius,
            Rgba(175, 121, 255, 150),
            1.0,
        );
    }
    if config.crosshair {
        let center = ScreenPoint {
            x: viewport.width * 0.5,
            y: viewport.height * 0.5,
        };
        for (dx, dy) in [(-1.0, 0.0), (1.0, 0.0), (0.0, -1.0), (0.0, 1.0)] {
            let start = ScreenPoint {
                x: center.x + dx * 4.0,
                y: center.y + dy * 4.0,
            };
            let end = ScreenPoint {
                x: center.x + dx * 11.0,
                y: center.y + dy * 11.0,
            };
            canvas.line(start, end, Rgba(0, 0, 0, 210), 3.0);
            canvas.line(start, end, Rgba::WHITE, 1.0);
        }
    }
    if let Some(target) = aim_target {
        let (radius, thickness, tick_start, tick_end) = marker_geometry(target.point);
        canvas.circle(target.point, radius, TARGET_COLOR, thickness);
        canvas.line(tick_start, tick_end, TARGET_TICK_COLOR, thickness);
    }
    if config.show_menu {
        crate::menu::draw(canvas, snapshot, config, menu, notice.as_ref(), viewport);
    } else if let Some(visible) = visible {
        canvas.text(
            22.0,
            22.0,
            &format!("{visible} на экране"),
            Rgba::MUTED,
            false,
            true,
        );
    }
}

fn draw_frame(
    canvas: &mut Canvas,
    frame: &Frame,
    config: &Config,
    viewport: Viewport,
    aim_target: Option<Selection>,
) -> usize {
    let mut visible = 0;
    for entity in &frame.entities {
        if !entity_enabled(entity, config) {
            continue;
        }
        let points = entity.bones.map(|bone| {
            bone.and_then(|bone| crate::projection::project(&frame.camera, bone, viewport))
        });
        let bounds = entity_bounds(frame, entity, viewport);
        let mut color = Rgba::from_floats(
            match entity.kind {
                EntityKind::Player => config.player_color,
                EntityKind::Npc => config.npc_color,
            }
            .0,
        );
        if config.distance_fade {
            color.3 = (color.3 as f32
                * (1.0 - entity.distance / config.max_distance).clamp(0.2, 1.0))
                as u8;
        }
        if entity.health <= 0.0 {
            color = Rgba(132, 137, 150, 170);
        }
        let Some(bounds) = bounds.filter(|bounds| visible_height(*bounds, viewport)) else {
            continue;
        };
        visible += 1;
        {
            if config.snaplines {
                canvas.line(
                    ScreenPoint {
                        x: viewport.width * 0.5,
                        y: viewport.height,
                    },
                    ScreenPoint {
                        x: bounds.center_x,
                        y: bounds.bottom,
                    },
                    Rgba(color.0, color.1, color.2, 140),
                    1.0,
                );
            }
            if config.box_fill {
                canvas.fill_rect(
                    bounds.left,
                    bounds.top,
                    bounds.right,
                    bounds.bottom,
                    Rgba(color.0, color.1, color.2, 32),
                );
            }
            if config.boxes {
                canvas.outlined_rect(bounds.left, bounds.top, bounds.right, bounds.bottom, color);
            }
            if config.head_marker {
                if let Some(head) = points[0] {
                    let radius = ((bounds.right - bounds.left) * 0.14).clamp(3.0, 12.0);
                    canvas.rect(
                        head.x - radius,
                        head.y - radius,
                        head.x + radius,
                        head.y + radius,
                        color,
                        1.5,
                    );
                }
            }
            if !config.health_bar_bottom {
                if let Some((text, y)) = health_text_for_layout(bounds, config, entity.health) {
                    let x = centered_text_x(bounds, canvas.tiny_text_width(&text));
                    canvas.tiny_text(x, y, &text, Rgba::WHITE, true);
                }
            }
            if config.health {
                draw_health_bar(
                    canvas,
                    bounds,
                    config,
                    entity.health,
                    entity.kind == EntityKind::Player,
                );
            }
            if config.names || config.ids {
                let mut labels = Vec::new();
                if config.names {
                    let name = entity.name.as_deref().unwrap_or(match entity.kind {
                        EntityKind::Player => "PLAYER",
                        EntityKind::Npc => "NPC",
                    });
                    labels.push(if entity.visible {
                        name.to_owned()
                    } else {
                        format!("{name} [скрыт]")
                    });
                }
                if config.ids {
                    labels.push(format!("ID {}", entity.id));
                }
                let label = labels.join(" · ");
                let x = bounds.center_x - canvas.text_width(&label, false) / 2.0;
                canvas.text(x, bounds.top - 20.0, &label, color, false, true);
            }
            if config.distance && entity.distance > 0.0 {
                let label_y = distance_text_y(
                    bounds,
                    config.health && config.health_bar_bottom,
                    health_text_enabled(config),
                );
                let label = format!("{:.0} м", entity.distance);
                let x = bounds.center_x - canvas.small_text_width(&label) / 2.0;
                canvas.small_text(x, label_y, &label, Rgba(180, 185, 198, 255), true);
            }
            if target_box_enabled(config, entity.pointer, aim_target) {
                canvas.rect(
                    bounds.left - 3.0,
                    bounds.top - 3.0,
                    bounds.right + 3.0,
                    bounds.bottom + 3.0,
                    Rgba(255, 211, 107, 220),
                    1.0,
                );
            }
        }
        if config.skeletons {
            let color = Rgba::from_floats(
                match entity.kind {
                    EntityKind::Player => config.player_skeleton_color,
                    EntityKind::Npc => config.npc_skeleton_color,
                }
                .0,
            );
            for (left, right) in SKELETON_EDGES {
                if let (Some(left), Some(right)) = (points[left], points[right]) {
                    canvas.line(
                        left,
                        right,
                        Rgba(0, 0, 0, 190),
                        config.skeleton_thickness as f32 + 2.0,
                    );
                    canvas.line(left, right, color, config.skeleton_thickness as f32);
                }
            }
        }
    }
    visible
}

pub fn visible_height(bounds: EntityBounds, viewport: Viewport) -> bool {
    (3.0..=viewport.height * 2.0).contains(&(bounds.bottom - bounds.top))
}

pub fn visible_bounds(
    frame: &Frame,
    entity: &crate::game::Entity,
    config: &Config,
    viewport: Viewport,
) -> Option<EntityBounds> {
    if !entity_enabled(entity, config) {
        return None;
    }
    entity_bounds(frame, entity, viewport).filter(|bounds| visible_height(*bounds, viewport))
}

pub fn visible_entity_count(frame: &Frame, config: &Config, viewport: Viewport) -> usize {
    frame
        .entities
        .iter()
        .filter(|entity| visible_bounds(frame, entity, config, viewport).is_some())
        .count()
}

fn draw_radar(
    canvas: &mut Canvas,
    frame: &Frame,
    config: &Config,
    viewport: Viewport,
    aim_target: Option<Selection>,
) {
    let size = viewport.height.clamp(150.0, 230.0);
    let center = ScreenPoint {
        x: viewport.width - size * 0.5 - 22.0,
        y: size * 0.5 + 22.0,
    };
    let radius = size * 0.5 - 10.0;
    canvas.fill_rect(
        center.x - size * 0.5,
        center.y - size * 0.5,
        center.x + size * 0.5,
        center.y + size * 0.5,
        Rgba(8, 11, 18, 190),
    );
    canvas.circle(center, radius, Rgba(72, 64, 96, 230), 1.0);
    canvas.circle(center, radius * 0.5, Rgba(54, 48, 70, 180), 1.0);
    canvas.line(
        ScreenPoint {
            x: center.x - radius,
            y: center.y,
        },
        ScreenPoint {
            x: center.x + radius,
            y: center.y,
        },
        Rgba(54, 48, 70, 180),
        1.0,
    );
    canvas.line(
        ScreenPoint {
            x: center.x,
            y: center.y - radius,
        },
        ScreenPoint {
            x: center.x,
            y: center.y + radius,
        },
        Rgba(54, 48, 70, 180),
        1.0,
    );
    let yaw = if config.radar_rotate {
        frame.local_yaw
    } else {
        std::f32::consts::FRAC_PI_2
    };
    let Some(local_position) = frame.local_position else {
        return;
    };
    let (sin, cos) = yaw.sin_cos();
    for entity in &frame.entities {
        if !entity_enabled(entity, config) {
            continue;
        }
        let dx = entity.position.x - local_position.x;
        let dy = entity.position.y - local_position.y;
        let local_x = dx * sin - dy * cos;
        let local_y = -(dx * cos + dy * sin);
        let distance = local_x.hypot(local_y);
        let scale = radius / config.max_distance;
        let point = if distance > config.max_distance && distance > 0.0 {
            ScreenPoint {
                x: center.x + local_x / distance * radius,
                y: center.y + local_y / distance * radius,
            }
        } else {
            ScreenPoint {
                x: center.x + local_x * scale,
                y: center.y + local_y * scale,
            }
        };
        let color = match entity.kind {
            EntityKind::Player => Rgba::from_floats(config.player_color.0),
            EntityKind::Npc => Rgba::from_floats(config.npc_color.0),
        };
        let size = if aim_target.is_some_and(|target| target.pointer == entity.pointer) {
            4.0
        } else {
            2.5
        };
        canvas.fill_rect(
            point.x - size,
            point.y - size,
            point.x + size,
            point.y + size,
            color,
        );
    }
    canvas.fill_rect(
        center.x - 3.0,
        center.y - 3.0,
        center.x + 3.0,
        center.y + 3.0,
        Rgba::WHITE,
    );
    canvas.text(
        center.x - 4.0,
        center.y - radius - 18.0,
        "N",
        Rgba::MUTED,
        true,
        true,
    );
}

#[cfg(any())]
const PANEL: Rgba = Rgba(11, 12, 18, 250);
#[cfg(any())]
const CARD: Rgba = Rgba(22, 23, 32, 255);
const BORDER: Rgba = Rgba(50, 48, 65, 255);

#[cfg(any())]
fn draw_menu(
    canvas: &mut Canvas,
    snapshot: &Snapshot,
    config: &Config,
    menu: MenuState,
    notice: Option<&str>,
    viewport: Viewport,
) {
    let tab = menu.tab.min(3);
    let layout = menu_layout(viewport, tab);
    let panel = layout.panel;
    let s = layout.scale;
    let x = panel.left;
    let y = panel.top;
    let content_x = x + layout.sidebar_width + 24.0 * s;
    let content_right = panel.right - 24.0 * s;
    canvas.fill_rect(panel.left, panel.top, panel.right, panel.bottom, PANEL);
    canvas.rect(
        panel.left,
        panel.top,
        panel.right,
        panel.bottom,
        BORDER,
        1.0,
    );
    canvas.fill_rect(
        x,
        y,
        x + layout.sidebar_width,
        panel.bottom,
        Rgba(15, 15, 23, 255),
    );
    canvas.fill_rect(
        x + 20.0 * s,
        y + 24.0 * s,
        x + 26.0 * s,
        y + 43.0 * s,
        ACCENT,
    );
    canvas.text(
        x + 38.0 * s,
        y + 22.0 * s,
        "VISAGE",
        Rgba::WHITE,
        true,
        false,
    );
    canvas.text(
        x + 20.0 * s,
        y + 65.0 * s,
        "CONTROL PANEL",
        Rgba::MUTED,
        false,
        false,
    );
    for (index, rect) in layout.tabs.iter().enumerate() {
        if index == tab {
            canvas.fill_rect(
                rect.left,
                rect.top,
                rect.right,
                rect.bottom,
                Rgba(45, 33, 68, 255),
            );
            canvas.fill_rect(
                rect.left,
                rect.top,
                rect.left + 3.0 * s,
                rect.bottom,
                ACCENT,
            );
        }
        canvas.text(
            rect.left + 15.0 * s,
            rect.top + 10.0 * s,
            ["Визуал", "Aim", "Настройка aim", "Дополнительно"][index],
            if index == tab { ACCENT } else { Rgba::MUTED },
            index == tab,
            false,
        );
    }
    canvas.text(
        x + 20.0 * s,
        y + 359.0 * s,
        "F2  ESP",
        Rgba::MUTED,
        false,
        false,
    );
    canvas.text(
        x + 20.0 * s,
        y + 389.0 * s,
        "F3  Чистый вид",
        Rgba::MUTED,
        false,
        false,
    );
    canvas.text(
        x + 20.0 * s,
        y + 419.0 * s,
        "End  Выход",
        Rgba::MUTED,
        false,
        false,
    );
    canvas.text(
        x + 20.0 * s,
        panel.bottom - 70.0 * s,
        "READ ONLY",
        Rgba::MUTED,
        false,
        false,
    );
    canvas.fill_rect(
        x + 20.0 * s,
        panel.bottom - 39.0 * s,
        x + 26.0 * s,
        panel.bottom - 33.0 * s,
        Rgba(98, 220, 159, 255),
    );
    canvas.text(
        x + 36.0 * s,
        panel.bottom - 46.0 * s,
        "Локально",
        Rgba(98, 220, 159, 255),
        false,
        false,
    );
    canvas.text(
        content_x,
        y + 26.0 * s,
        [
            "Персонажи",
            "Наведение",
            "Поведение наведения",
            "Дополнительный ESP",
        ][tab],
        Rgba::WHITE,
        true,
        false,
    );
    let status = match snapshot {
        Snapshot::Searching(message) => message.clone(),
        Snapshot::Connected { process, pid } => format!("{process} · PID {pid}"),
        Snapshot::Frame(_) => "GTA V ПОДКЛЮЧЕНА".into(),
        Snapshot::Error(error) => error.clone(),
    };
    canvas.text(
        content_right - 250.0 * s,
        y + 29.0 * s,
        &status,
        ACCENT,
        false,
        false,
    );
    canvas.line(
        ScreenPoint {
            x: content_x,
            y: y + 68.0 * s,
        },
        ScreenPoint {
            x: content_right,
            y: y + 68.0 * s,
        },
        BORDER,
        1.0,
    );
    canvas.text(
        content_x,
        y + 91.0 * s,
        "ПАРАМЕТРЫ",
        Rgba::MUTED,
        true,
        false,
    );
    let items = option_items(config, tab);
    for (index, row) in layout.options.iter().enumerate() {
        let Some((label, enabled)) = items.get(index).copied().flatten() else {
            continue;
        };
        canvas.fill_rect(row.left, row.top, row.right, row.bottom, CARD);
        canvas.rect(row.left, row.top, row.right, row.bottom, BORDER, 1.0);
        canvas.text(
            row.left + 10.0 * s,
            row.top + 6.0 * s,
            label,
            Rgba::WHITE,
            false,
            false,
        );
        if tab == 1 && index == 9 {
            let value = format!("{}  ›", BONE_LABELS[config.aim_bone as usize]);
            canvas.text(
                row.right - 77.0 * s,
                row.top + 6.0 * s,
                &value,
                ACCENT,
                true,
                false,
            );
        } else {
            draw_toggle(canvas, *row, enabled, s);
        }
    }
    for (index, label, value, fraction) in slider_items(config, tab) {
        draw_slider(canvas, layout.sliders[index], label, &value, fraction, s);
    }
    if tab == 1 {
        canvas.text(
            content_x,
            y + 348.0 * s,
            "Разрешённые кости · названия предварительные",
            Rgba::MUTED,
            false,
            false,
        );
        for (index, rect) in layout.bones.iter().enumerate() {
            let enabled = config.aim_bones_mask & (1 << index) != 0;
            let selected = config.aim_bone as usize == index;
            canvas.fill_rect(
                rect.left,
                rect.top,
                rect.right,
                rect.bottom,
                if enabled { Rgba(53, 39, 77, 255) } else { CARD },
            );
            canvas.rect(
                rect.left,
                rect.top,
                rect.right,
                rect.bottom,
                if selected {
                    Rgba::WHITE
                } else if enabled {
                    ACCENT
                } else {
                    BORDER
                },
                1.0,
            );
            let label = BONE_LABELS[index];
            let text_x =
                rect.left + ((rect.right - rect.left) - canvas.text_width(label, true)) * 0.5;
            canvas.text(
                text_x,
                rect.top + 6.0 * s,
                label,
                if enabled { ACCENT } else { Rgba::MUTED },
                true,
                false,
            );
        }
    }
    draw_key_button(
        canvas,
        layout.bind_menu,
        &format!("Меню: {}", key_name(config.menu_key)),
        menu.binding == BindTarget::Menu,
        s,
    );
    draw_key_button(
        canvas,
        layout.bind_aim,
        &format!("Aim: {}", key_name(config.aim_hold_key)),
        menu.binding == BindTarget::Aim,
        s,
    );
    draw_button(canvas, layout.save, "СОХРАНИТЬ · F10", ACCENT, s);
    draw_button(
        canvas,
        layout.exit,
        "ВЫХОД · END",
        Rgba(238, 119, 134, 255),
        s,
    );
    draw_button(
        canvas,
        layout.wipe,
        if menu.wipe_armed {
            "ПОДТВЕРДИТЬ"
        } else {
            "УДАЛИТЬ"
        },
        Rgba(255, 91, 105, 255),
        s,
    );
    // Wrap the cleanup notice by whole words inside the narrow sidebar.
    let notice_text = notice.unwrap_or("Только файлы клиента");
    let max_notice_width = layout.sidebar_width - 24.0 * s;
    let mut lines = Vec::new();
    let mut current = String::new();
    for word in notice_text.split_whitespace() {
        let candidate = if current.is_empty() {
            word.to_owned()
        } else {
            format!("{current} {word}")
        };
        if canvas.text_width(&candidate, false) <= max_notice_width || current.is_empty() {
            current = candidate;
        } else {
            lines.push(std::mem::replace(&mut current, word.to_owned()));
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    let base_y = panel.bottom - 130.0 * s;
    for (index, line) in lines.iter().enumerate() {
        let width = canvas.text_width(line, false);
        canvas.text(
            x + (layout.sidebar_width - width) / 2.0,
            base_y + index as f32 * 20.0 * s,
            line,
            if notice.is_some() {
                ACCENT
            } else {
                Rgba::MUTED
            },
            false,
            false,
        );
    }
    if menu.binding != BindTarget::None {
        let modal = Rect {
            left: content_x + 20.0 * s,
            top: y + 260.0 * s,
            right: content_right - 20.0 * s,
            bottom: y + 340.0 * s,
        };
        canvas.fill_rect(
            modal.left,
            modal.top,
            modal.right,
            modal.bottom,
            Rgba(31, 23, 47, 255),
        );
        canvas.rect(
            modal.left,
            modal.top,
            modal.right,
            modal.bottom,
            ACCENT,
            1.0,
        );
        canvas.text(
            modal.left + 22.0 * s,
            modal.top + 25.0 * s,
            "Нажмите новую клавишу · Esc — отмена",
            Rgba::WHITE,
            true,
            false,
        );
    }
}

#[cfg(any())]
fn option_items(config: &Config, tab: usize) -> [Option<(&'static str, bool)>; 14] {
    let mut items = [None; 14];
    let values: &[(&str, bool)] = match tab {
        0 => &[
            ("ESP", config.enabled),
            ("Игроки", config.players),
            ("NPC", config.npcs),
            ("Рамка", config.boxes),
            ("Скелет", config.skeletons),
            ("Полоса HP", config.health),
            ("Имена", config.names),
            ("Дистанция", config.distance),
            (
                if config.health_bar_bottom {
                    "HP снизу"
                } else {
                    "HP слева"
                },
                true,
            ),
            ("HP текстом", config.health_text),
            ("Заливка рамки", config.box_fill),
            ("Маркер головы", config.head_marker),
            ("Чистый вид · F3", config.clean_view),
            ("Показывать мёртвых", config.show_dead),
        ],
        1 => &[
            ("Aim", config.aim_enabled),
            ("Игроки", config.aim_players),
            ("NPC", config.aim_npcs),
            ("FOV круг", config.aim_circle),
            ("Удерживать цель", config.aim_sticky),
            ("Максимальный lock", config.aim_maximum_lock),
            ("Ближайшая кость", config.aim_nearest_bone),
            ("Только видимые", config.aim_line_of_sight),
            (
                if config.aim_toggle {
                    "Режим: toggle"
                } else {
                    "Режим: hold"
                },
                config.aim_toggle,
            ),
            ("Выбор кости", true),
        ],
        3 => &[
            ("ID игрока", config.ids),
            ("Snaplines", config.snaplines),
            ("Прицел", config.crosshair),
            ("Счётчик объектов", config.object_counter),
            ("Затухание с дистанцией", config.distance_fade),
            ("Показывать мёртвых", config.show_dead),
            ("Точное HP", config.raw_health),
            ("Радар", config.radar),
            ("Вращать радар", config.radar_rotate),
            ("Скрывать в записи", config.exclude_from_capture),
            ("Второй экран", config.secondary_display),
        ],
        _ => &[],
    };
    for (item, value) in items.iter_mut().zip(values) {
        *item = Some(*value);
    }
    items
}

#[cfg(test)]
fn slider_items(config: &Config, tab: usize) -> Vec<(usize, &'static str, String, f32)> {
    let specs: &[(usize, &str, f32, f32, f32)] = match tab {
        0 => &[
            (0, "Дальность", config.max_distance, 10.0, 300.0),
            (
                1,
                "Толщина скелета",
                config.skeleton_thickness as f32,
                1.0,
                5.0,
            ),
        ],
        1 => &[
            (0, "Радиус захвата", config.aim_radius, 10.0, 600.0),
            (
                1,
                "Радиус отпускания",
                config.aim_release_radius,
                10.0,
                800.0,
            ),
            (2, "Сила по горизонтали", config.aim_strength_h, 0.0, 100.0),
            (3, "Сила по вертикали", config.aim_strength_v, 0.0, 100.0),
        ],
        2 => &[
            (0, "Дистанция aim, м", config.aim_distance, 10.0, 2000.0),
            (1, "Предикция, мс", config.aim_prediction_ms, 0.0, 300.0),
            (2, "Плавность, мс", config.aim_smooth_ms, 0.0, 1000.0),
            (3, "Макс. скорость, px/s", config.aim_max_speed, 0.0, 2000.0),
            (4, "Задержка смены, мс", config.aim_switch_ms, 0.0, 1000.0),
            (5, "Потеря цели, мс", config.aim_lost_ms, 0.0, 1000.0),
        ],
        _ => &[],
    };
    specs
        .iter()
        .map(|(index, label, value, min, max)| {
            (
                *index,
                *label,
                format!("{value:.0}"),
                ((*value - min) / (max - min)).clamp(0.0, 1.0),
            )
        })
        .collect()
}

#[cfg(any())]
fn draw_slider(
    canvas: &mut Canvas,
    rect: Rect,
    label: &str,
    value_label: &str,
    fraction: f32,
    scale: f32,
) {
    canvas.text(
        rect.left,
        rect.top - 18.0 * scale,
        label,
        Rgba::MUTED,
        false,
        false,
    );
    let value_x = rect.right - canvas.text_width(value_label, true) - 2.0;
    canvas.text(
        value_x,
        rect.top - 18.0 * scale,
        value_label,
        ACCENT,
        true,
        false,
    );
    let track_y = rect.top + 12.0 * scale;
    canvas.fill_rect(
        rect.left,
        track_y,
        rect.right,
        track_y + 4.0 * scale,
        BORDER,
    );
    let thumb = rect.left + (rect.right - rect.left) * fraction;
    canvas.fill_rect(rect.left, track_y, thumb, track_y + 4.0 * scale, ACCENT);
    canvas.fill_rect(
        thumb - 3.0 * scale,
        track_y - 4.0 * scale,
        thumb + 3.0 * scale,
        track_y + 8.0 * scale,
        Rgba::WHITE,
    );
}

#[cfg(any())]
fn draw_toggle(canvas: &mut Canvas, row: Rect, enabled: bool, scale: f32) {
    let left = row.right - 37.0 * scale;
    canvas.fill_rect(
        left,
        row.top + 9.0 * scale,
        left + 25.0 * scale,
        row.top + 21.0 * scale,
        if enabled {
            ACCENT
        } else {
            Rgba(58, 54, 69, 255)
        },
    );
    let knob = if enabled {
        left + 14.0 * scale
    } else {
        left + 2.0 * scale
    };
    canvas.fill_rect(
        knob,
        row.top + 11.0 * scale,
        knob + 9.0 * scale,
        row.top + 19.0 * scale,
        Rgba::WHITE,
    );
}

pub(crate) fn draw_key_button(
    canvas: &mut Canvas,
    rect: Rect,
    label: &str,
    active: bool,
    scale: f32,
) {
    canvas.fill_rounded_rect(
        rect.left,
        rect.top,
        rect.right,
        rect.bottom,
        6.0 * scale,
        Rgba(20, 20, 24, 255),
    );
    canvas.rounded_rect(
        rect.left,
        rect.top,
        rect.right,
        rect.bottom,
        6.0 * scale,
        if active {
            Rgba(174, 178, 190, 255)
        } else {
            BORDER
        },
        1.0,
    );
    canvas.small_text(
        rect.left + 10.0 * scale,
        rect.top + 6.0 * scale,
        label,
        Rgba::WHITE,
        false,
    );
}

pub(crate) fn draw_button(canvas: &mut Canvas, rect: Rect, label: &str, color: Rgba, scale: f32) {
    canvas.fill_rounded_rect(
        rect.left,
        rect.top,
        rect.right,
        rect.bottom,
        6.0 * scale,
        Rgba(20, 20, 24, 255),
    );
    canvas.rounded_rect(
        rect.left,
        rect.top,
        rect.right,
        rect.bottom,
        6.0 * scale,
        BORDER,
        1.0,
    );
    let x = rect.left + ((rect.right - rect.left) - canvas.text_width(label, false)) * 0.5;
    canvas.text(x, rect.top + 6.0 * scale, label, color, false, false);
}

pub struct Latest<T>(RwLock<Option<Arc<T>>>);

impl<T> Default for Latest<T> {
    fn default() -> Self {
        Self(RwLock::new(None))
    }
}

impl<T> Latest<T> {
    pub fn set(&self, value: T) {
        *self
            .0
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(Arc::new(value));
    }

    pub fn get(&self) -> Option<Arc<T>> {
        self.0
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::Vec3;

    #[test]
    fn every_visible_option_changes_its_setting() {
        for tab in [0, 1, 3] {
            let count = match tab {
                1 => 11,
                3 => 11,
                _ => 14,
            };
            for index in 0..count {
                let before = Config {
                    aim_bones_mask: 0b101,
                    ..Config::default()
                };
                let mut after = before.clone();
                toggle(&mut after, tab, index);
                assert_ne!(before, after, "tab {tab}, option {index}");
            }
        }
        let mut config = Config::default();
        cycle_bone(&mut config);
        assert_eq!(config.aim_bone, 0);
        config.aim_bones_mask = 0b101;
        cycle_bone(&mut config);
        assert_eq!(config.aim_bone, 2);
    }

    #[test]
    fn named_bone_grid_does_not_overlap_aim_sliders() {
        let layout = menu_layout(
            Viewport {
                width: 1920.0,
                height: 1080.0,
            },
            1,
        );
        assert_eq!(BONE_LABELS.len(), 9);
        assert!(BONE_LABELS.iter().all(|label| !label.is_empty()));
        for (index, bone) in layout.bones.iter().enumerate() {
            assert!(bone.left >= layout.panel.left && bone.right <= layout.panel.right);
            assert!(bone.bottom < layout.sliders[0].top);
            if index % 3 < 2 {
                assert!(bone.right < layout.bones[index + 1].left);
            }
        }
        for slider in slider_items(&Config::default(), 1)
            .iter()
            .map(|item| layout.sliders[item.0])
        {
            assert!(slider.top - 18.0 * layout.scale >= layout.bones[8].bottom);
            assert!(slider.bottom + 18.0 * layout.scale <= layout.bind_menu.top);
        }
        let active = slider_items(&Config::default(), 1);
        for (row, item) in active
            .iter()
            .map(|item| layout.sliders[item.0])
            .enumerate()
            .step_by(2)
        {
            // Both columns in the next row place their labels 17 px above the
            // track, so both tracks in the preceding row must end beforehand.
            if let Some(next) = active.get(row * 2 + 2).map(|item| layout.sliders[item.0]) {
                assert!(
                    next.top - 18.0 * layout.scale >= item.bottom,
                    "slider label overlaps previous slider: {item:?} / {next:?}"
                );
            }
        }
    }

    #[test]
    fn menu_panel_contains_active_controls() {
        for viewport in [
            Viewport {
                width: 1920.0,
                height: 1080.0,
            },
            Viewport {
                width: 900.0,
                height: 680.0,
            },
        ] {
            for tab in 0..4 {
                let layout = menu_layout(viewport, tab);
                let active = match tab {
                    0 => 2,
                    1 => 4,
                    2 => 6,
                    _ => 0,
                };
                for rect in [
                    layout.bind_menu,
                    layout.bind_aim,
                    layout.save,
                    layout.export,
                    layout.exit,
                    layout.wipe,
                ]
                .into_iter()
                .chain(layout.sliders.into_iter().take(active))
                {
                    assert!(rect.top >= layout.panel.top);
                    assert!(rect.bottom <= layout.panel.bottom - 32.0 * layout.scale);
                }
            }
        }
    }
    #[test]
    fn health_bar_placement_keeps_bounds_and_changes_axis() {
        let bounds = EntityBounds {
            left: 20.0,
            top: 30.0,
            right: 80.0,
            bottom: 100.0,
            center_x: 50.0,
        };
        let bottom = health_bar(bounds, true);
        assert_eq!((bottom.left, bottom.right), (20.0, 80.0));
        assert_eq!((bottom.top, bottom.bottom), (105.0, 107.0));
        let left = health_bar(bounds, false);
        assert_eq!((left.top, left.bottom), (30.0, 100.0));
        assert_eq!((left.left, left.right), (13.0, 16.0));
    }

    #[test]
    fn menu_hit_test_matches_all_active_controls() {
        for viewport in [
            Viewport {
                width: 1920.0,
                height: 1080.0,
            },
            Viewport {
                width: 900.0,
                height: 680.0,
            },
        ] {
            let tab = menu_layout(viewport, 0).tabs[1];
            assert_eq!(
                hit_test(
                    (tab.left + tab.right) / 2.0,
                    (tab.top + tab.bottom) / 2.0,
                    viewport,
                    0
                ),
                Hit::Tab(1)
            );
            for tab in 0..4 {
                let layout = menu_layout(viewport, tab);
                for (index, row) in layout.tabs.iter().enumerate() {
                    assert_eq!(
                        hit_test(
                            (row.left + row.right) / 2.0,
                            (row.top + row.bottom) / 2.0,
                            viewport,
                            tab
                        ),
                        Hit::Tab(index)
                    );
                }
                let options = match tab {
                    0 => 14,
                    1 => 11,
                    3 => 11,
                    _ => 0,
                };
                for (index, row) in layout.options.iter().take(options).enumerate() {
                    let expected = if tab == 1 && index == 10 {
                        Hit::BoneCycle
                    } else {
                        Hit::Checkbox(index)
                    };
                    assert_eq!(
                        hit_test(
                            (row.left + row.right) / 2.0,
                            (row.top + row.bottom) / 2.0,
                            viewport,
                            tab
                        ),
                        expected
                    );
                }
                let sliders = match tab {
                    0 => 2,
                    1 => 4,
                    2 => 6,
                    _ => 0,
                };
                for (index, rect) in layout.sliders.iter().take(sliders).enumerate() {
                    assert_eq!(
                        hit_test(
                            (rect.left + rect.right) / 2.0,
                            (rect.top + rect.bottom) / 2.0,
                            viewport,
                            tab
                        ),
                        Hit::Slider(index)
                    );
                }
                if tab == 1 {
                    for (index, rect) in layout.bones.iter().enumerate() {
                        assert_eq!(
                            hit_test(
                                (rect.left + rect.right) / 2.0,
                                (rect.top + rect.bottom) / 2.0,
                                viewport,
                                tab
                            ),
                            Hit::BoneMask(index)
                        );
                    }
                }
            }
            let layout = menu_layout(viewport, 0);
            for (rect, expected) in [
                (layout.bind_menu, Hit::BindMenu),
                (layout.bind_aim, Hit::BindAim),
                (layout.save, Hit::Save),
                (layout.export, Hit::Export),
                (layout.exit, Hit::Exit),
                (layout.wipe, Hit::Wipe),
            ] {
                assert_eq!(
                    hit_test(
                        (rect.left + rect.right) / 2.0,
                        (rect.top + rect.bottom) / 2.0,
                        viewport,
                        0
                    ),
                    expected
                );
            }
            assert_eq!(hit_test(1.0, 1.0, viewport, 0), Hit::None);
            assert_eq!(
                slider_distance(layout.sliders[0].left, layout.sliders[0]),
                10.0
            );
            assert_eq!(
                slider_distance(layout.sliders[0].right, layout.sliders[0]),
                300.0
            );
            assert_eq!(
                slider_thickness(layout.sliders[1].left, layout.sliders[1]),
                1
            );
            assert_eq!(
                slider_thickness(layout.sliders[1].right, layout.sliders[1]),
                5
            );
        }
        assert_eq!(key_name(0x2D), "Insert");
        assert_eq!(key_name(0x71), "F2");
    }

    #[test]
    fn aim_marker_is_small_and_target_box_respects_boxes() {
        let (radius, thickness, start, end) = marker_geometry(ScreenPoint { x: 50.0, y: 60.0 });
        assert_eq!((radius, thickness), (2.0, 1.0));
        assert_eq!(start, ScreenPoint { x: 46.5, y: 60.0 });
        assert_eq!(end, ScreenPoint { x: 53.5, y: 60.0 });
        assert_eq!(TARGET_TICK_COLOR, Rgba(255, 211, 107, 220));
        let target = Selection {
            pointer: 0x20000,
            bone: 0,
            point: ScreenPoint { x: 50.0, y: 60.0 },
            distance: 10.0,
            visible: true,
        };
        let mut config = Config::default();
        assert!(target_box_enabled(&config, 0x20000, Some(target)));
        config.boxes = false;
        assert!(!target_box_enabled(&config, 0x20000, Some(target)));
        config.boxes = true;
        assert!(!target_box_enabled(&config, 0x20001, Some(target)));
        assert!(!target_box_enabled(&config, 0x20000, None));
    }

    #[test]
    fn counter_counts_projected_enabled_entities_independently_of_master_esp() {
        let mut matrix = [0.0; 16];
        matrix[0] = 1.0;
        matrix[5] = 1.0;
        matrix[11] = 1.0;
        let mut entity = crate::game::Entity {
            pointer: 0x20000,
            id: 1,
            position: Vec3::default(),
            bones: [None; crate::game::offsets::BONE_COUNT],
            #[cfg(debug_assertions)]
            bone_diagnostics: [crate::game::BoneDiagnostic::default();
                crate::game::offsets::BONE_COUNT],
            health: 100.0,
            velocity: Vec3::default(),
            distance: 20.0,
            visible: true,
            kind: EntityKind::Player,
            #[cfg(debug_assertions)]
            relation: crate::game::RelationDiagnostic::NullFollow,
            name: None,
        };
        entity.bones[0] = Some(Vec3 {
            x: 0.0,
            y: 0.2,
            z: 1.0,
        });
        entity.bones[8] = Some(Vec3 {
            x: 0.0,
            y: -0.2,
            z: 1.0,
        });
        let mut npc = entity.clone();
        npc.pointer = 0x30000;
        npc.kind = EntityKind::Npc;
        let mut dead = entity.clone();
        dead.pointer = 0x40000;
        dead.health = 0.0;
        let mut unprojectable = entity.clone();
        unprojectable.pointer = 0x50000;
        unprojectable.bones = [None; crate::game::offsets::BONE_COUNT];
        let mut too_small = entity.clone();
        too_small.pointer = 0x60000;
        too_small.bones[8] = Some(Vec3 {
            x: 0.0,
            y: 0.199,
            z: 1.0,
        });
        let mut too_large = entity.clone();
        too_large.pointer = 0x70000;
        too_large.bones[0] = Some(Vec3 {
            x: 0.0,
            y: 4.2,
            z: 1.0,
        });
        let frame = Frame {
            fresh: true,
            read_error: None,
            #[cfg(debug_assertions)]
            number: 1,
            camera: crate::game::CameraMatrix(matrix),
            local_position: Some(Vec3::default()),
            local_yaw: 0.0,
            entities: vec![entity, npc, dead, unprojectable, too_small, too_large],
            #[cfg(debug_assertions)]
            active_entries: 6,
            #[cfg(debug_assertions)]
            rejected: 0,
            #[cfg(debug_assertions)]
            read_calls: 0,
            #[cfg(debug_assertions)]
            replay: crate::game::ReplayHeader {
                entries: 0x10000,
                capacity: 6,
                current: 1,
            },
        };
        let viewport = Viewport {
            width: 200.0,
            height: 200.0,
        };
        assert!(visible_height(
            entity_bounds(&frame, &frame.entities[0], viewport).unwrap(),
            viewport
        ));
        assert!(!visible_height(
            entity_bounds(&frame, &frame.entities[4], viewport).unwrap(),
            viewport
        ));
        assert!(!visible_height(
            entity_bounds(&frame, &frame.entities[5], viewport).unwrap(),
            viewport
        ));
        let mut config = Config {
            enabled: false,
            show_menu: false,
            ..Config::default()
        };
        assert_eq!(visible_entity_count(&frame, &config, viewport), 1);
        assert!(config.object_counter && !config.enabled && !config.show_menu);
        config.npcs = true;
        config.players = true;
        assert_eq!(visible_entity_count(&frame, &config, viewport), 2);
        config.show_dead = true;
        assert_eq!(visible_entity_count(&frame, &config, viewport), 3);
        config.players = false;
        assert_eq!(visible_entity_count(&frame, &config, viewport), 1);
        assert!(counter_enabled(&config));
        config.enabled = true;
        assert!(counter_enabled(&config));
        config.show_menu = true;
        assert!(!counter_enabled(&config));
        config.show_menu = false;
        toggle(&mut config, 3, 3);
        assert!(!counter_enabled(&config));
    }

    #[test]
    fn health_layouts_share_text_centering_and_avoid_distance() {
        let bounds = EntityBounds {
            left: 20.0,
            top: 30.0,
            right: 80.0,
            bottom: 100.0,
            center_x: 50.0,
        };
        assert_eq!(centered_text_x(bounds, 10.0), 45.0);
        assert_eq!(centered_text_x(bounds, 11.0), 44.5);
        assert_eq!(health_text(83.25, false), "83 HP");
        assert_eq!(health_text(83.26, true), "83.3");
        let mut bottom = Config {
            health_text: true,
            ..Config::default()
        };
        let side = Config {
            health_bar_bottom: false,
            ..bottom.clone()
        };
        let bottom_text = health_text_for_layout(bounds, &bottom, 83.25).unwrap();
        let side_text = health_text_for_layout(bounds, &side, 83.25).unwrap();
        assert_eq!(bottom_text.0, side_text.0);
        assert_eq!(bottom_text.1, 95.0);
        assert_eq!(side_text.1, 107.0);
        assert_eq!(distance_text_y(bounds, true, true), 111.0);
        assert_eq!(distance_text_y(bounds, false, true), 119.0);
        assert_eq!(distance_text_y(bounds, false, false), 107.0);
        bottom.health = false;
        assert!(!health_text_enabled(&bottom));
        assert!(health_text_for_layout(bounds, &bottom, 83.25).is_none());
        assert_eq!(distance_text_y(bounds, false, false), 107.0);
        assert_eq!(MAX_PLAYER_HEALTH, 200.0);
    }

    #[test]
    fn layout_survives_minimum_scale_and_dragged_offsets() {
        for (viewport, offset) in [
            (
                Viewport {
                    width: 600.0,
                    height: 450.0,
                },
                [500.0, -500.0],
            ),
            (
                Viewport {
                    width: 900.0,
                    height: 680.0,
                },
                [37.0, -24.0],
            ),
            (
                Viewport {
                    width: 1920.0,
                    height: 1080.0,
                },
                [-90.0, 55.0],
            ),
        ] {
            for tab in 0..4 {
                let layout = menu_layout_at(viewport, tab, offset);
                let margin = 8.0_f32.min(viewport.width / 2.0).min(viewport.height / 2.0);
                let expected_scale = (viewport.width / 720.0)
                    .min(viewport.height / 560.0)
                    .min(((viewport.width - margin * 2.0) / 720.0).max(0.0))
                    .min(((viewport.height - margin * 2.0) / 560.0).max(0.0))
                    .clamp(0.65, 1.0);
                assert_eq!(layout.scale, expected_scale);
                let s = layout.scale;
                assert!(layout.panel.left >= margin && layout.panel.top >= margin);
                assert!(layout.panel.right <= viewport.width - margin);
                assert!(layout.panel.bottom <= viewport.height - 8.0);
                assert!(layout.bind_menu.bottom <= layout.panel.bottom - 32.0 * s);
                assert!(layout.bind_menu.right < layout.bind_aim.left);
                let sliders = slider_items(&Config::default(), tab);
                let label_y = |rect: Rect| rect.top - 17.0 * s;
                for (index, item) in sliders.iter().enumerate() {
                    let rect = layout.sliders[item.0];
                    assert!(rect.bottom < layout.bind_menu.top);
                    if index >= 2 {
                        let previous = layout.sliders[sliders[index - 2].0];
                        assert!(label_y(rect) >= previous.bottom);
                    }
                }
                if let Some(first) = sliders.first().map(|item| layout.sliders[item.0]) {
                    assert!(label_y(first) >= layout.panel.top + 116.0 * s);
                    if tab == 0 || tab == 1 {
                        let last_option = layout.options[13];
                        assert!(label_y(first) >= last_option.bottom);
                    }
                }
                if tab == 1 {
                    assert!(layout.bones[8].bottom <= label_y(layout.sliders[0]));
                }
                if tab == 3 {
                    assert!(layout.colors[3].bottom + 17.0 * s <= layout.bind_menu.top);
                }
            }
        }
    }

    #[test]
    fn status_severity_is_explicit() {
        assert_eq!(StatusNotice::info("error").severity, NoticeSeverity::Info);
        assert_eq!(StatusNotice::error("saved").severity, NoticeSeverity::Error);
        assert_eq!(StatusNotice::from("ready").severity, NoticeSeverity::Info);
        assert_eq!(
            StatusNotice::from(String::from("ready")).severity,
            NoticeSeverity::Info
        );
    }
}
