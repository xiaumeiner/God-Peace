use std::{
    mem,
    time::{Duration, Instant},
};

use windows_sys::Win32::{
    Foundation::GetLastError,
    UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_MOVE, MOUSEINPUT,
    },
};

use crate::{
    canvas::ScreenPoint,
    config::Config,
    game::{EntityKind, Frame},
    ui::Viewport,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Candidate {
    pub pointer: u64,
    pub bone: usize,
    pub point: ScreenPoint,
    pub distance: f32,
    pub visible: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Selection {
    pub pointer: u64,
    pub bone: usize,
    pub point: ScreenPoint,
    pub distance: f32,
    pub visible: bool,
}

impl Selection {
    pub fn same_target(self, other: Self) -> bool {
        self.pointer == other.pointer && self.bone == other.bone
    }
}

impl From<Candidate> for Selection {
    fn from(candidate: Candidate) -> Self {
        Self {
            pointer: candidate.pointer,
            bone: candidate.bone,
            point: candidate.point,
            distance: candidate.distance,
            visible: candidate.visible,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AimStep {
    pub target: Option<Selection>,
    /// A new entity suppresses motion until the first following update.
    pub suppress_motion_once: bool,
    pub delta: ScreenPoint,
}

#[derive(Default)]
pub struct AimEngine {
    target: Option<Selection>,
    challenger: Option<(u64, usize, Instant)>,
    missing_since: Option<Instant>,
    last_update: Option<Instant>,
}

impl AimEngine {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn update(
        &mut self,
        config: &Config,
        candidates: &[Candidate],
        viewport: Viewport,
        active: bool,
        now: Instant,
    ) -> AimStep {
        let dt = self
            .last_update
            .replace(now)
            .map_or(1.0 / 70.0, |previous| {
                let elapsed = now.saturating_duration_since(previous).as_secs_f32();
                if elapsed > 0.0 {
                    elapsed.clamp(0.001, 0.1)
                } else {
                    1.0 / 70.0
                }
            });
        if !active || !config.aim_enabled {
            self.reset();
            self.last_update = Some(now);
            return AimStep::default();
        }
        let center = ScreenPoint {
            x: viewport.width * 0.5,
            y: viewport.height * 0.5,
        };
        if self.target.is_some_and(|target| {
            candidates
                .iter()
                .any(|candidate| candidate.pointer == target.pointer)
                && !candidates
                    .iter()
                    .any(|candidate| candidate.pointer == target.pointer && candidate.visible)
        }) {
            // Visibility is a fresh per-frame property, not a reason to keep
            // moving toward the last known pixels during the missing-target grace.
            self.target = None;
            self.challenger = None;
            self.missing_since = None;
            return AimStep::default();
        }
        let current = self.target.and_then(|target| {
            candidates
                .iter()
                .filter(|candidate| candidate.pointer == target.pointer && candidate.visible)
                .filter(|candidate| config.aim_bone_transition || candidate.bone == target.bone)
                .min_by(|left, right| {
                    squared_distance(left.point, center)
                        .total_cmp(&squared_distance(right.point, center))
                })
                .copied()
                .map(Selection::from)
        });
        let previous_entity = self.target.map(|target| target.pointer);
        let mut suppress_motion_once = false;
        if let Some(target) = current {
            if self
                .challenger
                .is_some_and(|(pointer, _, _)| pointer == target.pointer)
            {
                self.challenger = None;
            }
            self.missing_since = None;
            self.target = Some(target);
        } else if self.target.is_some() {
            let missing = *self.missing_since.get_or_insert(now);
            if now.saturating_duration_since(missing)
                >= Duration::from_secs_f32(config.aim_lost_ms / 1000.0)
            {
                self.target = None;
                self.missing_since = None;
                self.challenger = None;
            } else {
                // During the grace period keep a visible, last-known selection
                // for the ESP highlight, but never move toward stale pixels.
                return AimStep {
                    target: self.target,
                    suppress_motion_once: false,
                    delta: ScreenPoint::default(),
                };
            }
        }
        if self.target.is_some_and(|target| {
            !config.aim_maximum_lock
                && squared_distance(target.point, center)
                    > config.aim_release_radius * config.aim_release_radius
        }) {
            self.target = None;
            self.challenger = None;
        }
        let nearest = candidates
            .iter()
            .filter_map(|candidate| {
                let radius = squared_distance(candidate.point, center);
                (radius <= config.aim_radius * config.aim_radius).then_some((radius, candidate))
            })
            .min_by(|left, right| left.0.total_cmp(&right.0));
        let proposed = nearest.and_then(|(_, candidate)| {
            let replace = match self.target {
                None => true,
                Some(target)
                    if target.same_target(Selection::from(*candidate))
                        || config.aim_sticky
                        || config.aim_maximum_lock =>
                {
                    false
                }
                Some(_) => true,
            };
            replace.then_some(candidate)
        });
        if let Some(candidate) = proposed {
            let challenger =
                self.challenger
                    .get_or_insert((candidate.pointer, candidate.bone, now));
            if challenger.0 != candidate.pointer || challenger.1 != candidate.bone {
                *challenger = (candidate.pointer, candidate.bone, now);
            }
            if now.saturating_duration_since(challenger.2)
                >= Duration::from_secs_f32(config.aim_switch_ms / 1000.0)
            {
                self.target = Some(Selection::from(*candidate));
                suppress_motion_once = previous_entity != Some(candidate.pointer);
                self.challenger = None;
                self.missing_since = None;
            }
        } else {
            self.challenger = None;
        }
        let Some(target) = self.target else {
            return AimStep::default();
        };
        let dx = target.point.x - center.x;
        let dy = target.point.y - center.y;
        if dx.hypot(dy) <= config.aim_deadzone || suppress_motion_once {
            return AimStep {
                target: Some(target),
                suppress_motion_once,
                delta: ScreenPoint::default(),
            };
        }
        let smoothing = if config.aim_smooth_ms > 0.0 {
            1.0 - (-dt * 1000.0 / config.aim_smooth_ms).exp()
        } else {
            1.0
        };
        let mut delta = ScreenPoint {
            x: dx * (config.aim_strength_h / 100.0) * smoothing,
            y: dy * (config.aim_strength_v / 100.0) * smoothing,
        };
        let speed = delta.x.hypot(delta.y);
        let maximum = config.aim_max_speed * dt;
        if speed > maximum && speed > 0.0 {
            let scale = maximum / speed;
            delta.x *= scale;
            delta.y *= scale;
        }
        AimStep {
            target: Some(target),
            suppress_motion_once,
            delta,
        }
    }
}

pub fn candidates(frame: &Frame, config: &Config, viewport: Viewport) -> Vec<Candidate> {
    if !frame.fresh || frame.local_position.is_none() {
        return Vec::new();
    }
    let prediction = config.aim_prediction_ms / 1000.0;
    frame
        .entities
        .iter()
        .filter(|entity| match entity.kind {
            EntityKind::Player => config.aim_players,
            EntityKind::Npc => config.aim_npcs,
        })
        .filter(|entity| {
            entity.distance <= config.aim_distance
                && (!config.aim_line_of_sight || entity.visible)
                && (config.show_dead || entity.health > 0.0)
        })
        .flat_map(|entity| {
            entity
                .bones
                .iter()
                .enumerate()
                .filter(|(index, _)| {
                    config.aim_bones_mask & (1 << index) != 0
                        && (config.aim_nearest_bone || *index == config.aim_bone as usize)
                })
                .filter_map(move |(index, bone)| {
                    let mut point = (*bone)?;
                    point.x += entity.velocity.x * prediction;
                    point.y += entity.velocity.y * prediction;
                    point.z += entity.velocity.z * prediction;
                    crate::projection::project(&frame.camera, point, viewport).map(|point| {
                        Candidate {
                            pointer: entity.pointer,
                            bone: index,
                            point,
                            distance: entity.distance,
                            visible: entity.visible,
                        }
                    })
                })
        })
        .collect()
}

fn squared_distance(left: ScreenPoint, right: ScreenPoint) -> f32 {
    (left.x - right.x).powi(2) + (left.y - right.y).powi(2)
}

/// Integer mouse deltas retain sub-pixel motion between updates.
#[derive(Default)]
pub struct CursorMotion {
    remainder: ScreenPoint,
}

impl CursorMotion {
    pub fn reset(&mut self) {
        self.remainder = ScreenPoint::default();
    }

    /// Send relative motion, not an absolute cursor warp. Without
    /// MOUSEEVENTF_ABSOLUTE these are mouse deltas for the active game.
    pub fn apply(&mut self, delta: ScreenPoint) -> Result<(), u32> {
        let (x, y) = self.integer_step(delta);
        if x == 0 && y == 0 {
            return Ok(());
        }
        let input = relative_mouse_input(x, y);
        if unsafe { SendInput(1, &input, mem::size_of::<INPUT>() as i32) } == 1 {
            Ok(())
        } else {
            Err(unsafe { GetLastError() })
        }
    }

    fn integer_step(&mut self, delta: ScreenPoint) -> (i32, i32) {
        if !delta.x.is_finite() || !delta.y.is_finite() {
            self.reset();
            return (0, 0);
        }
        self.remainder.x = (self.remainder.x + delta.x).clamp(-4096.0, 4096.0);
        self.remainder.y = (self.remainder.y + delta.y).clamp(-4096.0, 4096.0);
        let x = self.remainder.x.trunc() as i32;
        let y = self.remainder.y.trunc() as i32;
        self.remainder.x -= x as f32;
        self.remainder.y -= y as f32;
        (x, y)
    }
}

fn relative_mouse_input(x: i32, y: i32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: x,
                dy: y,
                mouseData: 0,
                dwFlags: MOUSEEVENTF_MOVE,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> Config {
        Config {
            aim_enabled: true,
            aim_switch_ms: 0.0,
            aim_lost_ms: 0.0,
            aim_smooth_ms: 0.0,
            aim_max_speed: 4000.0,
            ..Config::default()
        }
    }

    fn candidate(pointer: u64, x: f32) -> Candidate {
        Candidate {
            pointer,
            bone: 0,
            point: ScreenPoint { x, y: 100.0 },
            distance: 20.0,
            visible: true,
        }
    }

    #[test]
    fn held_target_stops_when_it_becomes_invisible() {
        let viewport = Viewport {
            width: 200.0,
            height: 200.0,
        };
        let mut engine = AimEngine::default();
        let now = Instant::now();
        engine.update(&config(), &[candidate(7, 140.0)], viewport, true, now);
        let mut invisible = candidate(7, 140.0);
        invisible.visible = false;
        let step = engine.update(
            &config(),
            &[invisible],
            viewport,
            true,
            now + Duration::from_millis(10),
        );
        assert_eq!(step.target, None);
        assert_eq!(step.delta, ScreenPoint::default());
    }

    #[test]
    fn hold_activation_hysteresis_and_per_axis_strength() {
        let viewport = Viewport {
            width: 200.0,
            height: 200.0,
        };
        let mut engine = AimEngine::default();
        let now = Instant::now();
        assert_eq!(
            engine.update(&config(), &[candidate(7, 140.0)], viewport, false, now),
            AimStep::default()
        );
        let step = engine.update(&config(), &[candidate(7, 140.0)], viewport, true, now);
        assert_eq!(step.target.unwrap().pointer, 7);
        assert!(step.suppress_motion_once);
        assert_eq!(step.delta, ScreenPoint::default());
        let outside_acquire = candidate(8, 300.0);
        let step = engine.update(
            &config(),
            &[candidate(7, 190.0), outside_acquire],
            viewport,
            true,
            now + Duration::from_millis(20),
        );
        assert_eq!(step.target.unwrap().pointer, 7);
        let mut non_sticky = config();
        non_sticky.aim_sticky = false;
        let step = engine.update(
            &non_sticky,
            &[candidate(7, 140.0), candidate(8, 110.0)],
            viewport,
            true,
            now + Duration::from_millis(40),
        );
        assert_eq!(step.target.unwrap().pointer, 8);
    }

    #[test]
    fn speed_limit_and_deadzone_are_bounded() {
        let viewport = Viewport {
            width: 200.0,
            height: 200.0,
        };
        let mut config = config();
        config.aim_max_speed = 10.0;
        config.aim_smooth_ms = 100.0;
        let mut engine = AimEngine::default();
        let step = engine.update(
            &config,
            &[candidate(7, 140.0)],
            viewport,
            true,
            Instant::now(),
        );
        assert!(step.delta.x.hypot(step.delta.y) <= 0.71);
        config.aim_deadzone = 50.0;
        engine.reset();
        assert_eq!(
            engine
                .update(
                    &config,
                    &[candidate(7, 140.0)],
                    viewport,
                    true,
                    Instant::now()
                )
                .delta,
            ScreenPoint::default()
        );
    }

    #[test]
    fn missing_target_is_released_after_timeout() {
        let viewport = Viewport {
            width: 200.0,
            height: 200.0,
        };
        let mut config = config();
        config.aim_lost_ms = 50.0;
        let mut engine = AimEngine::default();
        let now = Instant::now();
        let acquire = now + Duration::from_millis(20);
        let missing = now + Duration::from_millis(40);
        let timeout = now + Duration::from_millis(91);
        let retry = now + Duration::from_millis(92);
        let reacquired = now + Duration::from_millis(112);
        let missing_again = now + Duration::from_millis(113);
        config.aim_switch_ms = 20.0;
        assert!(engine
            .update(&config, &[candidate(7, 140.0)], viewport, true, now)
            .target
            .is_none());
        assert!(engine
            .update(&config, &[candidate(7, 140.0)], viewport, true, acquire)
            .target
            .is_some());
        assert!(engine
            .update(&config, &[], viewport, true, missing)
            .target
            .is_some());
        assert!(engine
            .update(&config, &[], viewport, true, timeout)
            .target
            .is_none());
        assert!(engine
            .update(&config, &[candidate(7, 140.0)], viewport, true, retry)
            .target
            .is_none());
        assert!(engine
            .update(&config, &[candidate(7, 140.0)], viewport, true, reacquired)
            .target
            .is_some());
        assert!(engine
            .update(&config, &[], viewport, true, missing_again)
            .target
            .is_some());
    }

    #[test]
    fn relative_mouse_packets_preserve_fractional_motion() {
        let mut cursor = CursorMotion::default();
        assert_eq!(cursor.integer_step(ScreenPoint { x: 0.6, y: -0.4 }), (0, 0));
        assert_eq!(cursor.integer_step(ScreenPoint { x: 0.6, y: -0.4 }), (1, 0));
        assert_eq!(
            cursor.integer_step(ScreenPoint { x: -0.2, y: -0.4 }),
            (0, -1)
        );
        assert_eq!(cursor.integer_step(ScreenPoint { x: 0.2, y: 0.2 }), (0, 0));
        assert_eq!(
            cursor.integer_step(ScreenPoint {
                x: f32::NAN,
                y: 1.0
            }),
            (0, 0)
        );
        assert_eq!(
            cursor.integer_step(ScreenPoint { x: 3.5, y: -2.5 }),
            (3, -2)
        );
    }

    #[test]
    fn mouse_packets_are_relative_and_have_no_button_flags() {
        let input = relative_mouse_input(7, -9);
        assert_eq!(input.r#type, INPUT_MOUSE);
        let mouse = unsafe { input.Anonymous.mi };
        assert_eq!((mouse.dx, mouse.dy), (7, -9));
        assert_eq!(mouse.dwFlags, MOUSEEVENTF_MOVE);
        assert_eq!(mouse.mouseData, 0);
        assert_eq!(mouse.time, 0);
        assert_eq!(mouse.dwExtraInfo, 0);
    }
}
