//! Local sound only. No device, decoding or queue state enters the simulation.
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
        mpsc::{self, SyncSender},
    },
};

#[cfg(windows)]
mod win;

const RATE: usize = 24000;
#[cfg(any(test, windows))]
const FRAMES: usize = RATE / 60;
const LIMIT: usize = 24;
const NAMES: [&str; 6] = ["rifle", "cannon", "blast", "debris", "ui", "wind"];

#[derive(Clone, Copy, Debug)]
pub enum Cue {
    Rifle,
    Cannon,
    Blast,
    Debris,
    Ui,
}

#[derive(Default)]
pub struct Audio {
    tx: Option<SyncSender<Voice>>,
    gain: Arc<AtomicU8>,
}

impl Audio {
    pub fn new(assets: &Path, volume: u8) -> Self {
        let (tx, rx) = mpsc::sync_channel(64);
        let gain = Arc::new(AtomicU8::new(volume.min(100)));
        let level = gain.clone();
        let folder = assets.join("base/audio");
        let worker = std::thread::Builder::new()
            .name("battle-audio".into())
            .spawn(move || {
                let mut mixer = Mixer::new(|name| load(&folder.join(format!("{name}.wav"))));
                let mut pump = |out: &mut [i16]| {
                    let level = level.load(Ordering::Relaxed);
                    for _ in 0..64 {
                        match rx.try_recv() {
                            Ok(voice) => mixer.push(voice),
                            Err(mpsc::TryRecvError::Empty) => break,
                            Err(mpsc::TryRecvError::Disconnected) => return false,
                        }
                    }
                    mixer.fill(out, level);
                    true
                };
                #[cfg(windows)]
                if !win::stream(&mut pump) {
                    eprintln!("audio output unavailable; continuing silently");
                }
                #[cfg(not(windows))]
                let _ = &mut pump;
            });
        Self {
            tx: worker.ok().map(|_| tx),
            gain,
        }
    }

    pub fn set_volume(&self, volume: u8) {
        self.gain.store(volume.min(100), Ordering::Relaxed);
    }
    pub fn play(&self, cue: Cue, metres: f32, pan: f32) {
        if let Some(tx) = &self.tx
            && self.gain.load(Ordering::Relaxed) > 0
            && metres.is_finite()
            && pan.is_finite()
        {
            let _ = tx.try_send(Voice::new(cue, metres, pan));
        }
    }
}

struct Voice {
    slot: usize,
    cursor: usize,
    left: f32,
    right: f32,
}
impl Voice {
    fn new(cue: Cue, metres: f32, pan: f32) -> Self {
        let reach = match cue {
            Cue::Rifle => 55.,
            Cue::Cannon | Cue::Blast => 140.,
            Cue::Debris => 35.,
            Cue::Ui => 0.,
        };
        let (gain, p) = if reach == 0. {
            (0.30, 0.)
        } else {
            (
                0.52 / (1. + metres.max(0.) / reach),
                pan.clamp(-1., 1.) * 0.85,
            )
        };
        Self {
            slot: cue as usize,
            cursor: 0,
            left: gain * (1. - p).sqrt(),
            right: gain * (1. + p).sqrt(),
        }
    }
}

struct Mixer {
    clips: [Vec<f32>; 6],
    voices: Vec<Voice>,
    ambient: usize,
}
impl Mixer {
    fn new(mut read: impl FnMut(&str) -> Option<Vec<f32>>) -> Self {
        let clips = std::array::from_fn(|i| read(NAMES[i]).unwrap_or_else(|| synth(i)));
        Self {
            clips,
            voices: Vec::with_capacity(LIMIT),
            ambient: 0,
        }
    }
    fn push(&mut self, v: Voice) {
        if self.voices.len() >= LIMIT {
            let weakest = self
                .voices
                .iter()
                .enumerate()
                .min_by(|(_, a), (_, b)| (a.left + a.right).total_cmp(&(b.left + b.right)))
                .unwrap()
                .0;
            let old = &self.voices[weakest];
            if old.left + old.right > v.left + v.right && v.slot != Cue::Ui as usize {
                return;
            }
            self.voices.swap_remove(weakest);
        }
        self.voices.push(v);
    }
    fn fill(&mut self, out: &mut [i16], level: u8) {
        if level == 0 {
            self.voices.clear();
            out.fill(0);
            return;
        }
        let master = f32::from(level) * 327.67;
        let wind = &self.clips[5];
        for frame in out.as_chunks_mut::<2>().0 {
            let background = wind[self.ambient] * 0.07;
            self.ambient = (self.ambient + 1) % wind.len();
            let (mut l, mut r) = (background, background);
            for v in &mut self.voices {
                if let Some(x) = self.clips[v.slot].get(v.cursor) {
                    l += v.left * x;
                    r += v.right * x;
                    v.cursor += 1;
                }
            }
            for (dst, x) in frame.iter_mut().zip([l, r]) {
                *dst = (master * x / (1. + x.abs())) as i16;
            }
        }
        self.voices.retain(|v| v.cursor < self.clips[v.slot].len());
    }
}

fn synth(slot: usize) -> Vec<f32> {
    let duration = [180, 520, 960, 390, 65, 4000][slot];
    let n = RATE * duration / 1000;
    let mut rng = 4321 + slot as u32;
    let mut low = 0.;
    (0..n)
        .map(|i| {
            rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
            let noise = (rng as i32) as f32 / 2147483648.;
            low += ([0.6, 0.17, 0.09, 0.8, 0.2, 0.025][slot]) * (noise - low);
            let t = i as f32 / RATE as f32;
            let phase = std::f32::consts::TAU * t;
            let raw = match slot {
                0 => noise * 0.62 + low * 0.85 + (phase * 195.).sin() * 0.26,
                1 => low * 1.5 + (phase * (105. - 60. * t)).sin() * 0.82,
                2 => low * 2.7 + (phase * (57. - 20. * t)).sin() * 0.45,
                3 => noise * 0.64 * (phase * 13.).cos().powi(8) + low * 0.28,
                4 => (phase * 860.).sin() * 0.62 + (phase * 1290.).sin() * 0.18,
                _ => {
                    return low
                        * (0.7 + 0.28 * (phase * 0.5).sin())
                        * (t * 8.).min(1.)
                        * ((4. - t) * 8.).min(1.);
                }
            };
            raw * (1. - i as f32 / n as f32).powi(4) * (t * 3000.).min(1.)
        })
        .collect()
}

fn load(path: &Path) -> Option<Vec<f32>> {
    use std::io::Read;
    let mut data = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(512001)
        .read_to_end(&mut data)
        .ok()?;
    wav(&data)
}

// PCM mono 16-bit, 24 kHz. Ignore unknown chunks including their padding.
fn wav(data: &[u8]) -> Option<Vec<f32>> {
    if data.len() > 512000 || data.get(..4)? != b"RIFF" || data.get(8..12)? != b"WAVE" {
        return None;
    }
    let size = |x: &[u8]| u32::from_le_bytes(x.try_into().unwrap()) as usize;
    let mut rest = data
        .get(8..8usize.checked_add(size(&data[4..8]))?)?
        .get(4..)?;
    let mut pcm = false;
    while rest.len() >= 8 {
        let n = size(&rest[4..8]);
        let bytes = rest.get(8..8usize.checked_add(n)?)?;
        match &rest[..4] {
            b"fmt " => {
                pcm = bytes.get(..16)? == [1, 0, 1, 0, 192, 93, 0, 0, 128, 187, 0, 0, 2, 0, 16, 0]
            }
            b"data" if pcm && n > 0 && n.is_multiple_of(2) => {
                return Some(
                    bytes
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|p| f32::from(i16::from_le_bytes([p[0], p[1]])) / 32768.)
                        .collect(),
                );
            }
            _ => {}
        }
        rest = rest.get(8 + n + n % 2..)?;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn distance_pan_and_ui() {
        let near = Voice::new(Cue::Rifle, 0., 0.);
        let far = Voice::new(Cue::Rifle, 200., 0.);
        assert!(near.left > far.left * 4.);
        let v = Voice::new(Cue::Cannon, 10., -1.);
        assert!(v.left > v.right);
        assert_eq!(
            Voice::new(Cue::Ui, 800., 1.).left,
            Voice::new(Cue::Ui, 0., 0.).right
        );
    }
    #[test]
    fn bounded_polyphony_fallback_and_mute() {
        let mut mixer = Mixer::new(|_| None);
        let mut buf = [0; FRAMES * 2];
        mixer.fill(&mut buf, 60);
        assert!(buf.iter().any(|x| *x != 0));
        for cue in [Cue::Rifle, Cue::Cannon, Cue::Blast, Cue::Debris, Cue::Ui] {
            mixer.push(Voice::new(cue, 5., 1.));
            mixer.fill(&mut buf, 80);
            assert!(buf.as_chunks::<2>().0.iter().any(|p| p[0] != p[1]));
        }
        for _ in 0..100 {
            mixer.push(Voice::new(Cue::Blast, 0., 0.))
        }
        assert_eq!(mixer.voices.len(), LIMIT);
        mixer.fill(&mut buf, 0);
        assert_eq!(buf, [0; FRAMES * 2]);
        assert!(mixer.voices.is_empty());
    }
    #[test]
    fn truncated_wav_falls_back() {
        let bytes=b"RIFF\x26\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\xc0\x5d\0\0\x80\xbb\0\0\x02\0\x10\0data\x02\0\0\0\0\x40";
        assert_eq!(wav(bytes).unwrap(), vec![0.5]);
        for n in 0..bytes.len() {
            assert!(wav(&bytes[..n]).is_none())
        }
    }

    // Render the shipping mixer without starting a driver. No file I/O by default.
    #[test]
    fn offline_audio_sample() {
        const SECONDS: usize = 5;
        let mut samples = vec![0i16; RATE * 2 * SECONDS];
        let mut mixer = Mixer::new(|_| None);
        for (block, buf) in samples
            .as_chunks_mut::<{ FRAMES * 2 }>()
            .0
            .iter_mut()
            .enumerate()
        {
            match block {
                30 => mixer.push(Voice::new(Cue::Rifle, 5., -1.)),
                60 => mixer.push(Voice::new(Cue::Rifle, 5., 1.)),
                90 => mixer.push(Voice::new(Cue::Rifle, 250., 1.)),
                120 => mixer.push(Voice::new(Cue::Cannon, 20., -0.35)),
                165 => mixer.push(Voice::new(Cue::Blast, 45., 0.4)),
                225 => mixer.push(Voice::new(Cue::Debris, 8., 0.65)),
                270 => mixer.push(Voice::new(Cue::Ui, 0., 0.)),
                _ => {}
            }
            mixer.fill(buf, if block >= 294 { 0 } else { 60 });
        }
        // Compare equal 100 ms windows, before any following event.
        let energy = |block: usize| {
            let start = block * FRAMES * 2;
            let mut e = [0_u64; 2];
            for (i, x) in samples[start..start + FRAMES * 12].iter().enumerate() {
                e[i % 2] += u64::from(x.unsigned_abs()).pow(2);
            }
            e
        };
        let wind = energy(12);
        assert!(wind[0] > 0);
        assert_eq!(wind[0], wind[1]);
        let left = energy(30);
        let right = energy(60);
        assert!(left[0] > left[1] * 3 && right[1] > right[0] * 3);
        assert!(right[1] > energy(90)[1] * 6);
        for block in [90, 120, 165, 225, 270] {
            assert!(
                energy(block).into_iter().sum::<u64>() > wind[0] * 4,
                "weak event on block {block}"
            );
        }
        assert_eq!(energy(270)[0], energy(270)[1]);
        assert_eq!(energy(294), [0, 0]);

        let data_len = (samples.len() * 2) as u32;
        let mut wav = Vec::with_capacity(data_len as usize + 44);
        wav.extend(b"RIFF");
        wav.extend((36 + data_len).to_le_bytes());
        wav.extend(b"WAVEfmt ");
        wav.extend(16u32.to_le_bytes());
        wav.extend(1u16.to_le_bytes()); // PCM
        wav.extend(2u16.to_le_bytes()); // stereo
        wav.extend((RATE as u32).to_le_bytes());
        wav.extend((RATE as u32 * 4).to_le_bytes());
        wav.extend(4u16.to_le_bytes());
        wav.extend(16u16.to_le_bytes());
        wav.extend(b"data");
        wav.extend(data_len.to_le_bytes());
        wav.extend(samples.into_iter().flat_map(i16::to_le_bytes));
        assert_eq!(wav.len(), 480044);
        if let Some(path) = std::env::var_os("VOXEL_AUDIO_SAMPLE").filter(|s| !s.is_empty()) {
            std::fs::write(path, wav).expect("write offline audio sample");
        }
    }
}
