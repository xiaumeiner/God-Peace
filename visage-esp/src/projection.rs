use crate::canvas::ScreenPoint;
use crate::{
    game::{CameraMatrix, Vec3},
    ui::Viewport,
};

/// Recovered from 0x140153CC0 and the inlined renderer at 0x1400D1208.
/// The frame's 16 floats are an unchanged copy of camera+0x250.
pub fn project(camera: &CameraMatrix, position: Vec3, viewport: Viewport) -> Option<ScreenPoint> {
    let m = &camera.0;
    // Instruction-proven coefficients; no matrix transpose or depth calculation.
    let x = m[0] * position.x + m[4] * position.y + m[8] * position.z + m[12];
    let y = m[1] * position.x + m[5] * position.y + m[9] * position.z + m[13];
    let w = m[3] * position.x + m[7] * position.y + m[11] * position.z + m[15];
    if !x.is_finite() || !y.is_finite() || !w.is_finite() || w <= 0.05 {
        return None;
    }
    let x = x / w;
    let y = y / w;
    if !(-4.0..=4.0).contains(&x) || !(-4.0..=4.0).contains(&y) {
        return None;
    }
    Some(ScreenPoint {
        x: (x + 1.0) * viewport.width * 0.5,
        y: (1.0 - y) * viewport.height * 0.5,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_projection_is_centered_and_clips_behind_camera() {
        let mut matrix = [0.0; 16];
        matrix[0] = 1.0;
        matrix[5] = 1.0;
        matrix[10] = 1.0;
        matrix[11] = 1.0;
        let viewport = Viewport {
            width: 1920.0,
            height: 1080.0,
        };
        assert_eq!(
            project(
                &CameraMatrix(matrix),
                Vec3 {
                    x: 0.0,
                    y: 0.0,
                    z: 1.0
                },
                viewport
            ),
            Some(ScreenPoint { x: 960.0, y: 540.0 })
        );
        assert_eq!(
            project(
                &CameraMatrix(matrix),
                Vec3 {
                    x: 0.0,
                    y: 0.0,
                    z: -1.0
                },
                viewport
            ),
            None
        );
        assert_eq!(
            project(
                &CameraMatrix(matrix),
                Vec3 {
                    x: 0.0,
                    y: 0.0,
                    z: 0.05
                },
                viewport
            ),
            None
        );
        let mut extended = matrix;
        extended[0] = 4.0;
        assert!(project(
            &CameraMatrix(extended),
            Vec3 {
                x: 1.0,
                y: 0.0,
                z: 1.0
            },
            viewport
        )
        .is_some());
        extended[0] = 4.01;
        assert_eq!(
            project(
                &CameraMatrix(extended),
                Vec3 {
                    x: 1.0,
                    y: 0.0,
                    z: 1.0
                },
                viewport
            ),
            None
        );
    }
}
