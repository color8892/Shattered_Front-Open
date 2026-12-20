//! One-way, bounded transfer from fixed simulation ticks to the local listener.
use crate::{
    audio::{Audio, Cue},
    viewport::View,
};
use voxel_sim::battle::{Snapshot, roster::Role};

#[derive(Default)]
pub struct Queue(Vec<(Cue, [f64; 3])>);

fn spatial(point: [f64; 3], focus: [f32; 2], yaw: f32) -> (f32, f32) {
    let x = point[0] as f32 - focus[0];
    let z = point[2] as f32 - focus[1];
    let (sin, cos) = yaw.sin_cos();
    let distance = x.hypot(z);
    (
        distance / 8.,
        ((x * cos - z * sin) / distance.max(32.)).clamp(-1., 1.),
    )
}

impl Queue {
    fn push(&mut self, cue: Cue, point: [f64; 3]) {
        if self.0.len() < 48 {
            self.0.push((cue, point));
        }
    }

    pub fn record(
        &mut self,
        s: &Snapshot,
        impacts: impl Iterator<Item = ([f64; 3], bool)>,
        cuts: bool,
    ) {
        for (i, u) in s.units.iter().enumerate() {
            if u.flash == 9 && s.visible(i) {
                self.push(
                    if u.role == Role::Tank {
                        Cue::Cannon
                    } else {
                        Cue::Rifle
                    },
                    u.body.position,
                );
            }
        }
        for (point, explosive) in impacts {
            if explosive {
                self.push(Cue::Blast, point);
            }
            if cuts {
                self.push(Cue::Debris, point);
            }
        }
    }

    pub fn take(&mut self, src: &mut Self) {
        self.0.clear();
        std::mem::swap(self, src);
    }
    pub fn flush(&mut self, audio: &Audio, view: &View) {
        for (cue, point) in self.0.drain(..) {
            let (metres, pan) = spatial(point, view.focus, view.yaw);
            audio.play(cue, metres, pan);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn focus_tracks_camera_and_backlog_is_bounded() {
        let point = [80., 64., 0.];
        assert_eq!(spatial(point, [0.; 2], 0.), (10., 1.));
        assert_eq!(spatial(point, [0.; 2], std::f32::consts::PI), (10., -1.));
        assert_eq!(spatial(point, [80., 0.], 0.), (0., 0.));
        let (mut src, mut sink) = (Queue::default(), Queue::default());
        for _ in 0..100 {
            src.push(Cue::Ui, point);
        }
        sink.take(&mut src);
        assert_eq!(sink.0.len(), 48);
        sink.take(&mut src);
        assert!(sink.0.is_empty());
    }
}
