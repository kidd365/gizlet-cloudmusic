use serde::{Deserialize, Serialize};

#[derive(Default, Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sound {
    pub gain: u8,
    pub eq: u8,
    pub bands: [i8; 3],
    pub crossfade: u8,
    pub fade_timer: bool,
    pub high_quality: bool,
}

impl Sound {
    pub fn processor(self, file: Option<&crate::local::FileTrack>) -> Processor {
        let gain = file
            .and_then(|file| match self.gain {
                1 => file.track_gain.or(file.album_gain),
                2 => file.album_gain.or(file.track_gain),
                _ => None,
            })
            .unwrap_or(0)
            .clamp(-3000, 1200) as f32
            / 100.;
        let levels = match self.eq {
            1 => [-3, 3, -2],
            2 => [5, 0, -1],
            3 => [-6, -2, -5],
            4 => self.bands,
            _ => [0; 3],
        };
        let headroom = levels.into_iter().max().unwrap_or(0).max(0) as f32;
        let weights =
            levels.map(|value| 10f32.powf((value.clamp(-9, 9) as f32 + gain - headroom) / 20.));
        Processor {
            weights,
            low: [0.; 2],
            mid: [0.; 2],
        }
    }
}

pub struct Processor {
    weights: [f32; 3],
    low: [f32; 2],
    mid: [f32; 2],
}

impl Processor {
    pub fn process(&mut self, samples: &mut [i16]) {
        if self.weights == [1.; 3] {
            return;
        }
        for (index, sample) in samples.iter_mut().enumerate() {
            let channel = index % 2;
            let amplitude = *sample as f32;
            self.low[channel] += 0.0308 * (amplitude - self.low[channel]);
            self.mid[channel] += 0.3288 * (amplitude - self.mid[channel]);
            let [bass, voice, treble] = self.weights;
            let value = self.low[channel] * (bass - voice)
                + self.mid[channel] * (voice - treble)
                + amplitude * treble;
            *sample = value.clamp(-32767., 32767.) as i16;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gain_headroom_and_bypass() {
        let file = crate::local::FileTrack {
            track_gain: Some(-602),
            album_gain: Some(-1204),
            ..Default::default()
        };
        for (gain, expected) in [(0, 24000), (1, 12000), (2, 6000)] {
            let mut data = [24000; 128];
            Sound {
                gain,
                ..Default::default()
            }
            .processor(Some(&file))
            .process(&mut data);
            assert!(data[0].abs_diff(expected) < 3);
        }
        for eq in 1..=4 {
            let mut data = [i16::MAX, i16::MIN].repeat(300);
            Sound {
                eq,
                bands: [9, 3, -9],
                ..Default::default()
            }
            .processor(None)
            .process(&mut data);
            assert!(data.iter().all(|sample| sample.unsigned_abs() <= 32767));
        }
    }
}
