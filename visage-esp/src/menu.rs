use crate::{
    canvas::{Canvas, Rgba, ScreenPoint},
    config::Config,
    game::Snapshot,
    ui::{
        self, key_name, BindTarget, MenuState, NoticeSeverity, Rect, StatusNotice, Viewport,
        BONE_LABELS,
    },
};

const BACKGROUND: Rgba = Rgba(7, 7, 9, 250);
const SIDEBAR: Rgba = Rgba(10, 10, 13, 255);
const CONTROL: Rgba = Rgba(20, 20, 24, 255);
const ACTIVE: Rgba = Rgba(35, 35, 42, 255);
const BORDER: Rgba = Rgba(43, 43, 50, 255);
const BLUE: Rgba = Rgba(174, 178, 190, 255);
const TEXT: Rgba = Rgba(231, 231, 235, 255);
const MUTED: Rgba = Rgba(143, 143, 155, 255);
const DANGER: Rgba = Rgba(213, 111, 124, 255);

pub fn draw(
    canvas: &mut Canvas,
    snapshot: &Snapshot,
    config: &Config,
    state: MenuState,
    notice: Option<&StatusNotice>,
    viewport: Viewport,
) {
    let tab = state.tab.min(3);
    let layout = ui::menu_layout_at(viewport, tab, state.menu_offset);
    let panel = layout.panel;
    let scale = layout.scale;
    let x = panel.left;
    let y = panel.top;
    let content_x = x + layout.sidebar_width + 16.0 * scale;
    let content_right = panel.right - 16.0 * scale;
    let mid = (content_x + content_right) / 2.0;

    canvas.fill_rounded_rect(
        panel.left,
        panel.top,
        panel.right,
        panel.bottom,
        12.0 * scale,
        BACKGROUND,
    );
    canvas.fill_rounded_rect(
        x,
        y,
        x + layout.sidebar_width,
        panel.bottom,
        12.0 * scale,
        SIDEBAR,
    );
    canvas.fill_rect(
        x + layout.sidebar_width - 12.0 * scale,
        y + 12.0 * scale,
        x + layout.sidebar_width,
        panel.bottom - 12.0 * scale,
        SIDEBAR,
    );
    canvas.rounded_rect(
        panel.left,
        panel.top,
        panel.right,
        panel.bottom,
        12.0 * scale,
        BORDER,
        1.0,
    );
    separator(canvas, x, y + 42.0 * scale, panel.right);
    separator(canvas, x, panel.bottom - 32.0 * scale, panel.right);

    canvas.small_text(x + 14.0 * scale, y + 16.0 * scale, "godplays", TEXT, true);
    canvas.small_text(
        x + 80.0 * scale,
        y + 16.0 * scale,
        "настройки",
        MUTED,
        false,
    );
    canvas.fill_rounded_rect(
        layout.close.left,
        layout.close.top,
        layout.close.right,
        layout.close.bottom,
        6.0 * scale,
        CONTROL,
    );
    let cx = (layout.close.left + layout.close.right) / 2.0;
    let cy = (layout.close.top + layout.close.bottom) / 2.0;
    for (start, end) in [
        (
            ScreenPoint {
                x: cx - 4.0 * scale,
                y: cy - 4.0 * scale,
            },
            ScreenPoint {
                x: cx + 4.0 * scale,
                y: cy + 4.0 * scale,
            },
        ),
        (
            ScreenPoint {
                x: cx + 4.0 * scale,
                y: cy - 4.0 * scale,
            },
            ScreenPoint {
                x: cx - 4.0 * scale,
                y: cy + 4.0 * scale,
            },
        ),
    ] {
        canvas.line(start, end, TEXT, 1.0);
    }

    let tabs = ["ESP", "Аим", "Поведение", "Настройки"];
    for (index, rect) in layout.tabs.iter().enumerate() {
        let selected = index == tab;
        canvas.fill_rounded_rect(
            rect.left,
            rect.top,
            rect.right,
            rect.bottom,
            6.0 * scale,
            if selected { ACTIVE } else { SIDEBAR },
        );
        let label = fit_small_text(canvas, tabs[index], rect.right - rect.left - 12.0 * scale);
        center_text(
            canvas,
            *rect,
            &label,
            if selected { TEXT } else { MUTED },
            true,
        );
    }

    let (status, entities) = snapshot_status(snapshot);
    ui::draw_button(canvas, layout.save, "Сохранить", BLUE, scale);
    ui::draw_button(canvas, layout.export, "Экспорт", TEXT, scale);
    ui::draw_button(canvas, layout.exit, "Выход", TEXT, scale);
    ui::draw_button(
        canvas,
        layout.wipe,
        if state.wipe_armed {
            "Подтвердить"
        } else {
            "Удалить"
        },
        DANGER,
        scale,
    );

    let titles = ["ESP", "Аим", "Поведение", "Настройки"];
    canvas.text(content_x, y + 59.0 * scale, titles[tab], TEXT, true, false);
    let section = match tab {
        0 => "Отображение",
        1 => "Наведение",
        2 => "Поведение",
        _ => "Дополнительно",
    };
    canvas.small_text(content_x, y + 92.0 * scale, section, MUTED, false);
    canvas.small_text(
        mid + 8.0 * scale,
        y + 92.0 * scale,
        if tab == 0 {
            "Оформление"
        } else {
            "Параметры"
        },
        MUTED,
        false,
    );
    separator(canvas, content_x, y + 112.0 * scale, mid - 8.0 * scale);
    separator(canvas, mid + 8.0 * scale, y + 112.0 * scale, content_right);

    let items = option_items(config, tab);
    for (index, row) in layout.options.iter().enumerate() {
        let Some((label, enabled)) = items.get(index).copied().flatten() else {
            continue;
        };
        if tab == 1 && index == 10 {
            ui::draw_key_button(
                canvas,
                *row,
                &format!("Выбор: {}", BONE_LABELS[config.aim_bone as usize]),
                false,
                scale,
            );
            continue;
        }
        let square = 17.0 * scale;
        canvas.fill_rounded_rect(
            row.left,
            row.top + 5.0 * scale,
            row.left + square,
            row.top + 5.0 * scale + square,
            4.0 * scale,
            if enabled { BLUE } else { CONTROL },
        );
        if enabled {
            check(
                canvas,
                row.left + 4.0 * scale,
                row.top + 10.0 * scale,
                scale,
                TEXT,
            );
        }
        canvas.small_text(
            row.left + 25.0 * scale,
            row.top + 7.0 * scale,
            label,
            TEXT,
            false,
        );
    }

    for (index, label, value, fraction) in slider_items(config, tab) {
        slider(
            canvas,
            layout.sliders[index],
            label,
            &value,
            fraction,
            scale,
        );
    }

    if tab == 1 {
        canvas.small_text(
            content_x,
            y + 284.0 * scale,
            "Части тела · названия предварительные",
            MUTED,
            false,
        );
        for (index, rect) in layout.bones.iter().enumerate() {
            let enabled = config.aim_bones_mask & (1 << index) != 0;
            canvas.fill_rounded_rect(
                rect.left,
                rect.top,
                rect.right,
                rect.bottom,
                5.0 * scale,
                if enabled { ACTIVE } else { CONTROL },
            );
            if config.aim_bone as usize == index {
                canvas.rounded_rect(
                    rect.left,
                    rect.top,
                    rect.right,
                    rect.bottom,
                    5.0 * scale,
                    BLUE,
                    1.0,
                );
            }
            center_text(
                canvas,
                *rect,
                BONE_LABELS[index],
                if enabled { TEXT } else { MUTED },
                true,
            );
        }
    } else if tab == 2 {
        canvas.small_text(
            content_x,
            y + 380.0 * scale,
            "Поведение параметров",
            TEXT,
            false,
        );
        for (column, lines) in [
            [
                "Сила X/Y — вкладка «Аим»",
                "Плавность сглаживает движение",
                "Скорость 0 — без ограничения",
            ],
            [
                "Предикция учитывает скорость",
                "Задержка смены удерживает выбор",
                "Потеря 0 — сброс сразу",
            ],
        ]
        .iter()
        .enumerate()
        {
            for (row, line) in lines.iter().enumerate() {
                canvas.small_text(
                    if column == 0 {
                        content_x
                    } else {
                        mid + 8.0 * scale
                    },
                    y + (405.0 + row as f32 * 18.0) * scale,
                    line,
                    MUTED,
                    false,
                );
            }
        }
    } else if tab == 3 {
        canvas.small_text(
            content_x,
            y + 319.0 * scale,
            "Цвета ESP · клик меняет оттенок",
            MUTED,
            false,
        );
        for (index, rect) in layout.colors.iter().enumerate() {
            let (label, color) = match index {
                0 => ("Рамки игроков", config.player_color),
                1 => ("Рамки NPC", config.npc_color),
                2 => ("Скелет игроков", config.player_skeleton_color),
                _ => ("Скелет NPC", config.npc_skeleton_color),
            };
            canvas.fill_rounded_rect(
                rect.left,
                rect.top,
                rect.right,
                rect.bottom,
                6.0 * scale,
                CONTROL,
            );
            canvas.small_text(
                rect.left + 10.0 * scale,
                rect.top + 7.0 * scale,
                label,
                TEXT,
                false,
            );
            canvas.fill_rounded_rect(
                rect.right - 32.0 * scale,
                rect.top + 5.0 * scale,
                rect.right - 8.0 * scale,
                rect.bottom - 5.0 * scale,
                4.0 * scale,
                Rgba::from_floats(color.0),
            );
        }
    }

    separator(canvas, content_x, y + 478.0 * scale, content_right);

    ui::draw_key_button(
        canvas,
        layout.bind_menu,
        &format!("Меню: {}", key_name(config.menu_key)),
        state.binding == BindTarget::Menu,
        scale,
    );
    ui::draw_key_button(
        canvas,
        layout.bind_aim,
        &format!("Аим: {}", key_name(config.aim_hold_key)),
        state.binding == BindTarget::Aim,
        scale,
    );
    let right_footer = format!("{} сущностей · {} FPS", entities, config.target_hz);
    let right_footer_width = canvas.small_text_width(&right_footer);
    let footer = notice.unwrap_or(&status);
    let footer_color = match footer.severity {
        NoticeSeverity::Info => MUTED,
        NoticeSeverity::Error => DANGER,
    };
    let footer_width = panel.right - right_footer_width - 44.0 * scale - x;
    let footer = fit_small_text(canvas, &footer.text, footer_width);
    canvas.small_text(
        x + 16.0 * scale,
        panel.bottom - 23.0 * scale,
        &footer,
        footer_color,
        false,
    );
    canvas.small_text(
        panel.right - 16.0 * scale - right_footer_width,
        panel.bottom - 23.0 * scale,
        &right_footer,
        MUTED,
        false,
    );

    if state.binding != BindTarget::None {
        let modal = Rect {
            left: content_x + 36.0 * scale,
            top: y + 218.0 * scale,
            right: content_right - 36.0 * scale,
            bottom: y + 283.0 * scale,
        };
        canvas.fill_rounded_rect(
            modal.left,
            modal.top,
            modal.right,
            modal.bottom,
            10.0 * scale,
            ACTIVE,
        );
        canvas.rounded_rect(
            modal.left,
            modal.top,
            modal.right,
            modal.bottom,
            10.0 * scale,
            BLUE,
            1.0,
        );
        canvas.text(
            modal.left + 16.0 * scale,
            modal.top + 10.0 * scale,
            "Назначение клавиши",
            TEXT,
            true,
            false,
        );
        canvas.small_text(
            modal.left + 16.0 * scale,
            modal.top + 39.0 * scale,
            "Клавиша или кнопка мыши · Esc — отмена",
            TEXT,
            false,
        );
    }
}

fn snapshot_status(snapshot: &Snapshot) -> (StatusNotice, usize) {
    let notice = match snapshot {
        Snapshot::Frame(frame) if !frame.fresh => StatusNotice::error(
            frame
                .read_error
                .clone()
                .unwrap_or_else(|| "ESP: кадр устарел".to_owned()),
        ),
        Snapshot::Frame(frame) if frame.local_position.is_none() => {
            StatusNotice::error("ESP · local player недоступен")
        }
        Snapshot::Frame(_) => StatusNotice::info("GTA V подключена"),
        Snapshot::Searching(message) => StatusNotice::info(message.clone()),
        Snapshot::Error(error) => StatusNotice::error(error.clone()),
        Snapshot::Connected { process, pid } => {
            StatusNotice::info(format!("{process} · PID {pid}"))
        }
    };
    let entities = match snapshot {
        Snapshot::Frame(frame) => frame.entities.len(),
        _ => 0,
    };
    (notice, entities)
}

fn separator(canvas: &mut Canvas, left: f32, y: f32, right: f32) {
    canvas.line(
        ScreenPoint { x: left, y },
        ScreenPoint { x: right, y },
        BORDER,
        1.0,
    );
}

fn fit_small_text(canvas: &mut Canvas, text: &str, max_width: f32) -> String {
    if canvas.small_text_width(text) <= max_width {
        return text.to_owned();
    }
    let mut fitted = String::new();
    for character in text.chars() {
        if canvas.small_text_width(&format!("{fitted}{character}…")) > max_width {
            break;
        }
        fitted.push(character);
    }
    fitted.push('…');
    fitted
}

fn center_text(canvas: &mut Canvas, rect: Rect, text: &str, color: Rgba, small: bool) {
    let width = if small {
        canvas.small_text_width(text)
    } else {
        canvas.text_width(text, false)
    };
    let x = rect.left + ((rect.right - rect.left) - width).max(0.0) / 2.0;
    let y = rect.top + (rect.bottom - rect.top - if small { 12.0 } else { 14.0 }) / 2.0 - 1.0;
    if small {
        canvas.small_text(x, y, text, color, false);
    } else {
        canvas.text(x, y, text, color, false, false);
    }
}

fn check(canvas: &mut Canvas, x: f32, y: f32, scale: f32, color: Rgba) {
    canvas.line(
        ScreenPoint {
            x,
            y: y + 3.0 * scale,
        },
        ScreenPoint {
            x: x + 3.0 * scale,
            y: y + 6.0 * scale,
        },
        color,
        2.0,
    );
    canvas.line(
        ScreenPoint {
            x: x + 3.0 * scale,
            y: y + 6.0 * scale,
        },
        ScreenPoint {
            x: x + 9.0 * scale,
            y: y - 3.0 * scale,
        },
        color,
        2.0,
    );
}

fn slider(canvas: &mut Canvas, rect: Rect, label: &str, value: &str, fraction: f32, scale: f32) {
    canvas.small_text(rect.left, rect.top - 17.0 * scale, label, MUTED, false);
    canvas.fill_rounded_rect(
        rect.left,
        rect.top,
        rect.right,
        rect.bottom,
        6.0 * scale,
        CONTROL,
    );
    let thumb = rect.left + (rect.right - rect.left) * fraction;
    canvas.fill_rounded_rect(
        (thumb - 4.0 * scale).max(rect.left),
        rect.top,
        (thumb + 4.0 * scale).min(rect.right),
        rect.bottom,
        6.0 * scale,
        BLUE,
    );
    let text_x = rect.left + (rect.right - rect.left - canvas.small_text_width(value)) / 2.0;
    canvas.small_text(text_x, rect.top + 4.0 * scale, value, TEXT, false);
}

fn option_items(config: &Config, tab: usize) -> [Option<(&'static str, bool)>; 14] {
    let mut items = [None; 14];
    let values: &[(&str, bool)] = match tab {
        0 => &[
            ("Включить ESP", config.enabled),
            ("Игроки", config.players),
            ("NPC", config.npcs),
            ("Рамки", config.boxes),
            ("Скелет", config.skeletons),
            ("Здоровье", config.health),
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
            ("Включить наведение", config.aim_enabled),
            ("Игроки", config.aim_players),
            ("NPC", config.aim_npcs),
            ("Показывать круг", config.aim_circle),
            ("Удерживать цель", config.aim_sticky),
            ("Максимальный lock", config.aim_maximum_lock),
            ("Ближайшая кость", config.aim_nearest_bone),
            ("Переход между костями", config.aim_bone_transition),
            ("Общий visibility-фильтр", config.aim_line_of_sight),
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

fn slider_items(config: &Config, tab: usize) -> Vec<(usize, &'static str, String, f32)> {
    let specs: &[(usize, &str, f32, f32, f32, &str)] = match tab {
        0 => &[
            (0, "Дальность", config.max_distance, 10.0, 300.0, "м"),
            (
                1,
                "Толщина скелета",
                config.skeleton_thickness as f32,
                1.0,
                5.0,
                "px",
            ),
        ],
        1 => &[
            (0, "Радиус FOV", config.aim_radius, 10.0, 600.0, "px"),
            (
                1,
                "Радиус отпускания",
                config.aim_release_radius,
                10.0,
                800.0,
                "px",
            ),
            (
                2,
                "Сила по горизонтали",
                config.aim_strength_h,
                0.0,
                100.0,
                "%",
            ),
            (
                3,
                "Сила по вертикали",
                config.aim_strength_v,
                0.0,
                100.0,
                "%",
            ),
        ],
        2 => &[
            (0, "Дистанция aim", config.aim_distance, 10.0, 2000.0, "м"),
            (1, "Предикция", config.aim_prediction_ms, 0.0, 300.0, "мс"),
            (2, "Плавность", config.aim_smooth_ms, 0.0, 1000.0, "мс"),
            (
                3,
                "Макс. скорость",
                config.aim_max_speed,
                0.0,
                2000.0,
                "px/s",
            ),
            (4, "Задержка смены", config.aim_switch_ms, 0.0, 1000.0, "мс"),
            (5, "Потеря цели", config.aim_lost_ms, 0.0, 1000.0, "мс"),
        ],
        _ => &[],
    };
    specs
        .iter()
        .map(|(index, label, value, min, max, unit)| {
            (
                *index,
                *label,
                format!("{value:.0} {unit}"),
                ((*value - min) / (max - min)).clamp(0.0, 1.0),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        canvas::Canvas,
        game::{CameraMatrix, Frame, Vec3},
    };
    use std::sync::Arc;

    fn frame(fresh: bool, local_position: Option<Vec3>, read_error: Option<&str>) -> Frame {
        Frame {
            fresh,
            read_error: read_error.map(str::to_owned),
            #[cfg(debug_assertions)]
            number: 1,
            camera: CameraMatrix([0.0; 16]),
            local_position,
            local_yaw: 0.0,
            entities: Vec::new(),
            #[cfg(debug_assertions)]
            active_entries: 0,
            #[cfg(debug_assertions)]
            rejected: 0,
            #[cfg(debug_assertions)]
            read_calls: 0,
            #[cfg(debug_assertions)]
            replay: crate::game::ReplayHeader {
                entries: 0x10000,
                capacity: 1,
                current: 1,
            },
        }
    }

    #[test]
    fn status_uses_snapshot_state_not_message_text() {
        for (snapshot, expected) in [
            (Snapshot::Searching("error".into()), NoticeSeverity::Info),
            (Snapshot::Error("saved".into()), NoticeSeverity::Error),
            (
                Snapshot::Frame(Arc::new(frame(false, Some(Vec3::default()), None))),
                NoticeSeverity::Error,
            ),
            (
                Snapshot::Frame(Arc::new(frame(
                    false,
                    Some(Vec3::default()),
                    Some("failure"),
                ))),
                NoticeSeverity::Error,
            ),
            (
                Snapshot::Frame(Arc::new(frame(true, None, None))),
                NoticeSeverity::Error,
            ),
            (
                Snapshot::Frame(Arc::new(frame(true, Some(Vec3::default()), None))),
                NoticeSeverity::Info,
            ),
        ] {
            assert_eq!(snapshot_status(&snapshot).0.severity, expected);
        }
        let connected = Snapshot::Connected {
            process: "GTA5.exe".into(),
            pid: 123,
        };
        let (status, entities) = snapshot_status(&connected);
        assert_eq!(status.severity, NoticeSeverity::Info);
        assert_eq!(status.text, "GTA5.exe · PID 123");
        assert_eq!(entities, 0);
    }

    #[test]
    fn counter_option_keeps_index_and_sliders_have_units() {
        let config = Config::default();
        assert_eq!(option_items(&config, 3)[3].unwrap().0, "Счётчик объектов");
        assert_eq!(
            option_items(&config, 3)[3].unwrap().1,
            config.object_counter
        );
        let values: Vec<_> = (0..3)
            .flat_map(|tab| slider_items(&config, tab))
            .map(|item| item.2)
            .collect();
        for suffix in [" м", " px", " %", " мс", " px/s"] {
            assert!(values.iter().any(|value| value.ends_with(suffix)));
        }
        for (tab, expected) in [(0, 2), (1, 4), (2, 6)] {
            let actual: Vec<_> = slider_items(&config, tab)
                .into_iter()
                .map(|item| item.0)
                .collect();
            assert_eq!(actual, (0..expected).collect::<Vec<_>>());
        }
    }

    #[test]
    fn tiny_font_measures_and_draws_without_changing_small_font() {
        let mut canvas = Canvas::new(160, 48).unwrap();
        let text = "83 HP";
        assert!(canvas.tiny_text_width(text) < canvas.small_text_width(text));
        canvas.tiny_text(2.0, 2.0, text, Rgba::WHITE, true);
        assert!(canvas.pixels().iter().any(|pixel| *pixel != 0));
    }
}
