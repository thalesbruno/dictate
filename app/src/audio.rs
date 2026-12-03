//! Microphone recording. The input stream only exists while recording, so the
//! macOS microphone indicator is on only while you hold the key.

use crate::engine::SAMPLE_RATE;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::sync::{Arc, Mutex};

pub struct Recording {
    stream: cpal::Stream,
    samples: Arc<Mutex<Vec<f32>>>,
    rate: u32,
}

/// Start recording from the default input device.
pub fn start() -> Result<Recording, String> {
    let device = cpal::default_host().default_input_device().ok_or("no microphone found")?;
    let supported = device.default_input_config().map_err(|e| format!("microphone: {e}"))?;
    let channels = supported.channels() as usize;
    let rate = supported.sample_rate();
    let format = supported.sample_format();
    let config: cpal::StreamConfig = supported.into();
    let samples = Arc::new(Mutex::new(Vec::with_capacity(rate as usize * 30)));
    let err = |e| eprintln!("microphone stream error: {e}");

    // Store mono: average the channels of each frame.
    let stream = match format {
        cpal::SampleFormat::F32 => {
            let buf = samples.clone();
            device.build_input_stream(
                config,
                move |data: &[f32], _: &_| {
                    let mut b = buf.lock().unwrap();
                    b.extend(data.chunks(channels).map(|f| f.iter().sum::<f32>() / channels as f32));
                },
                err,
                None,
            )
        }
        cpal::SampleFormat::I16 => {
            let buf = samples.clone();
            device.build_input_stream(
                config,
                move |data: &[i16], _: &_| {
                    let mut b = buf.lock().unwrap();
                    b.extend(
                        data.chunks(channels)
                            .map(|f| f.iter().map(|&s| s as f32 / 32768.0).sum::<f32>() / channels as f32),
                    );
                },
                err,
                None,
            )
        }
        other => return Err(format!("unsupported microphone sample format {other:?}")),
    }
    .map_err(|e| format!("microphone: {e}"))?;
    stream.play().map_err(|e| format!("microphone: {e}"))?;
    Ok(Recording { stream, samples, rate })
}

impl Recording {
    /// Stop and return the audio as 16 kHz mono.
    pub fn finish(self) -> Vec<f32> {
        drop(self.stream);
        let samples = std::mem::take(&mut *self.samples.lock().unwrap());
        resample(&samples, self.rate as usize, SAMPLE_RATE)
    }
}

/// Resample with a box low-pass followed by linear interpolation. Plenty for speech.
fn resample(input: &[f32], from: usize, to: usize) -> Vec<f32> {
    if from == to || input.is_empty() {
        return input.to_vec();
    }
    let ratio = from as f64 / to as f64;
    let window = ratio.ceil().max(1.0) as usize;
    let smoothed: Vec<f32> = if window > 1 {
        let mut acc = 0.0f32;
        let mut out = Vec::with_capacity(input.len());
        for i in 0..input.len() {
            acc += input[i];
            if i >= window {
                acc -= input[i - window];
            }
            out.push(acc / window.min(i + 1) as f32);
        }
        out
    } else {
        input.to_vec()
    };
    let n = (input.len() as f64 / ratio) as usize;
    (0..n)
        .map(|i| {
            let pos = i as f64 * ratio;
            let j = pos as usize;
            let frac = (pos - j as f64) as f32;
            let a = smoothed[j];
            let b = *smoothed.get(j + 1).unwrap_or(&a);
            a + (b - a) * frac
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::resample;

    #[test]
    fn resample_length() {
        assert_eq!(resample(&vec![0.5; 48_000], 48_000, 16_000).len(), 16_000);
        assert_eq!(resample(&vec![0.5; 44_100], 44_100, 16_000).len(), 16_000);
        assert!(resample(&vec![0.5; 48_000], 48_000, 16_000).iter().all(|&s| (s - 0.5).abs() < 1e-4));
    }
}
