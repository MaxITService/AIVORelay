//! Streaming mono 16 kHz inference for Ceva's Apache-2.0 DPDFNet-4 export.

use ort::session::Session;
use ort::value::{DynValue, Tensor, TensorRef};
use rustfft::{num_complex::Complex32, Fft, FftPlanner};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

pub(crate) const MODEL_URL: &str = "https://huggingface.co/Ceva-IP/DPDFNet/resolve/dd6818d00f50c836fed43a6243ebe49116de5964/onnx/dpdfnet4.onnx";
pub(crate) const MODEL_SHA256: &str =
    "42a386d3601922f474c4309927e1f471cce422e9bd8e3fd3967bb943bac36c01";
const MODEL_BYTES: usize = 11_633_337;
const WINDOW: usize = 320;
const HOP: usize = WINDOW / 2;
const BINS: usize = HOP + 1;
const STATE_SIZE: usize = 52_592;
// Ceva's reference advances the enhanced spectrum by four frames for alignment.
const GRAPH_DELAY_HOPS: usize = 4;

pub(crate) fn model_path(app: &tauri::AppHandle) -> PathBuf {
    crate::portable::resolve_app_data(app, "models/dpdfnet4.onnx").unwrap_or_else(|err| {
        log::warn!("Unable to resolve the DPDFNet-4 model directory: {err}");
        PathBuf::new()
    })
}

fn validate(bytes: &[u8]) -> io::Result<()> {
    if bytes.len() != MODEL_BYTES || format!("{:x}", Sha256::digest(bytes)) != MODEL_SHA256 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "DPDFNet-4 model failed size or SHA-256 verification",
        ));
    }
    Ok(())
}

fn read_model(path: &Path) -> io::Result<Vec<u8>> {
    let file = File::open(path)?;
    if file.metadata()?.len() != MODEL_BYTES as u64 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Unexpected DPDFNet-4 model size",
        ));
    }
    let mut bytes = Vec::with_capacity(MODEL_BYTES);
    file.take(MODEL_BYTES as u64 + 1).read_to_end(&mut bytes)?;
    validate(&bytes)?;
    Ok(bytes)
}

/// Called during model preparation only. A cancelled download never publishes a partial model.
pub(crate) async fn ensure_model(path: &Path) -> Result<(), String> {
    let parent = path.parent().ok_or("Missing DPDFNet-4 model directory")?;
    let existing = path.to_owned();
    let verified = tokio::task::spawn_blocking(move || read_model(&existing).map(|_| ()))
        .await
        .map_err(|err| err.to_string())?;
    match verified {
        Ok(()) => return Ok(()),
        Err(err)
            if matches!(
                err.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::InvalidData
            ) => {}
        Err(err) => return Err(format!("Cannot read DPDFNet-4 model: {err}")),
    }

    let mut response = reqwest::Client::builder()
        .https_only(true)
        .timeout(Duration::from_secs(120))
        .build()
        .map_err(|err| err.to_string())?
        .get(MODEL_URL)
        .send()
        .await
        .and_then(|response| response.error_for_status())
        .map_err(|err| format!("Cannot download DPDFNet-4: {err}"))?;
    if response
        .content_length()
        .is_some_and(|n| n != MODEL_BYTES as u64)
    {
        return Err("Unexpected DPDFNet-4 download size".into());
    }
    let mut bytes = Vec::with_capacity(MODEL_BYTES);
    while let Some(chunk) = response.chunk().await.map_err(|err| err.to_string())? {
        if chunk.len() > MODEL_BYTES - bytes.len() {
            return Err("Oversized DPDFNet-4 download".into());
        }
        bytes.extend_from_slice(&chunk);
    }

    let path = path.to_owned();
    let parent = parent.to_owned();
    tokio::task::spawn_blocking(move || -> io::Result<()> {
        validate(&bytes)?;
        std::fs::create_dir_all(&parent)?;
        let mut file = tempfile::NamedTempFile::new_in(&parent)?;
        file.write_all(&bytes)?;
        file.as_file().sync_all()?;
        file.persist(path)?;
        Ok(())
    })
    .await
    .map_err(|err| err.to_string())?
    .map_err(|err| format!("Cannot install DPDFNet-4 model: {err}"))
}

pub(crate) struct DpdfNet4 {
    session: Session,
    state: DynValue,
    initial_state: Vec<f32>,
    forward: Arc<dyn Fft<f32>>,
    inverse: Arc<dyn Fft<f32>>,
    window: [f32; WINDOW],
    input: [f32; WINDOW],
    filled: usize,
    overlap: [f32; HOP],
    skip_hops: usize,
    owed: usize,
    finished: bool,
    fft: [Complex32; WINDOW],
    scratch: Vec<Complex32>,
}

impl DpdfNet4 {
    pub(crate) fn load(path: &Path) -> Result<Self, String> {
        let bytes = read_model(path)
            .map_err(|err| format!("Cannot load DPDFNet-4 from {}: {err}", path.display()))?;
        let session = (|| -> ort::Result<Session> {
            Session::builder()?
                .with_no_environment_execution_providers()?
                .with_intra_threads(1)?
                .with_inter_threads(1)?
                .with_deterministic_compute(true)?
                .commit_from_memory(&bytes)
        })()
        .map_err(|err| format!("Cannot initialize DPDFNet-4 on CPU: {err}"))?;

        // The first two slices hold the export's ERB and spectral normalization estimates.
        // All remaining recurrent, convolution and deep-filter history starts at zero.
        let metadata = session.metadata().map_err(|err| err.to_string())?;
        let mut initial = vec![0.0f32; STATE_SIZE];
        for (key, range) in [("erb_norm_init", 0..32), ("spec_norm_init", 32..128)] {
            let values = metadata
                .custom(key)
                .ok_or_else(|| format!("Missing {key}"))?;
            let values = values
                .split(',')
                .map(str::parse::<f32>)
                .collect::<Result<Vec<_>, _>>()
                .map_err(|err| format!("Invalid {key}: {err}"))?;
            if range.len() != values.len() {
                return Err(format!("Invalid DPDFNet-4 {key} length"));
            }
            initial[range].copy_from_slice(&values);
        }
        drop(metadata);
        let state = Tensor::from_array(([STATE_SIZE], initial.clone()))
            .map_err(|err| err.to_string())?;
        let mut planner = FftPlanner::new();
        let forward = planner.plan_fft_forward(WINDOW);
        let inverse = planner.plan_fft_inverse(WINDOW);
        let scratch_len = forward
            .get_inplace_scratch_len()
            .max(inverse.get_inplace_scratch_len());
        // The exported model uses the same Vorbis window for analysis and synthesis.
        let window = std::array::from_fn(|i| {
            let angle = std::f64::consts::PI * (i as f64 + 0.5) / WINDOW as f64;
            (std::f64::consts::FRAC_PI_2 * angle.sin().powi(2)).sin() as f32
        });
        Ok(Self {
            session,
            state: state.into_dyn(),
            initial_state: initial,
            forward,
            inverse,
            window,
            input: [0.0; WINDOW],
            filled: HOP, // center the first frame on sample zero with left zero-padding
            overlap: [0.0; HOP],
            skip_hops: 1 + GRAPH_DELAY_HOPS,
            owed: 0,
            finished: false,
            fft: [Complex32::default(); WINDOW],
            scratch: vec![Complex32::default(); scratch_len],
        })
    }

    /// Start a new independent stream on the already loaded session.
    pub(crate) fn reset(&mut self) -> Result<(), String> {
        self.state = Tensor::from_array(([STATE_SIZE], self.initial_state.clone()))
            .map_err(|err| err.to_string())?
            .into_dyn();
        self.input = [0.0; WINDOW];
        self.filled = HOP;
        self.overlap = [0.0; HOP];
        self.skip_hops = 1 + GRAPH_DELAY_HOPS;
        self.owed = 0;
        self.finished = false;
        Ok(())
    }

    pub(crate) fn process(&mut self, mut samples: &[f32]) -> Result<Vec<f32>, String> {
        if self.finished && !samples.is_empty() {
            return Err("DPDFNet-4 stream already finished".into());
        }
        let mut output = Vec::new();
        self.owed += samples.len();
        while !samples.is_empty() {
            let n = samples.len().min(WINDOW - self.filled);
            self.input[self.filled..self.filled + n].copy_from_slice(&samples[..n]);
            self.filled += n;
            samples = &samples[n..];
            if self.filled == WINDOW {
                self.frame(&mut output)?;
            }
        }
        Ok(output)
    }

    pub(crate) fn finish(&mut self) -> Result<Vec<f32>, String> {
        let mut tail = Vec::with_capacity(self.owed);
        while self.owed > 0 {
            self.input[self.filled..].fill(0.0);
            self.frame(&mut tail)?;
        }
        self.finished = true;
        Ok(tail)
    }

    fn frame(&mut self, output: &mut Vec<f32>) -> Result<(), String> {
        for (i, bin) in self.fft.iter_mut().enumerate() {
            *bin = Complex32::new(self.input[i] * self.window[i], 0.0);
        }
        self.forward
            .process_with_scratch(&mut self.fft, &mut self.scratch);
        let mut spec = [0.0f32; BINS * 2];
        for (pair, bin) in spec.chunks_exact_mut(2).zip(&self.fft) {
            pair.copy_from_slice(&[bin.re, bin.im]);
        }
        let input = TensorRef::from_array_view(([1, 1, BINS, 2], &spec[..]))
            .map_err(|err| err.to_string())?;
        let mut values = self
            .session
            .run(ort::inputs![input, &self.state])
            .map_err(|err| format!("DPDFNet-4 inference failed: {err}"))?;
        self.state = values
            .remove("state_out")
            .ok_or("Missing DPDFNet-4 state")?;
        let (_, enhanced) = values["spec_e"]
            .try_extract_tensor::<f32>()
            .map_err(|err| err.to_string())?;
        for (i, pair) in enhanced.chunks_exact(2).enumerate() {
            let value = Complex32::new(pair[0], pair[1]);
            self.fft[i] = value;
            if i > 0 && i < HOP {
                self.fft[WINDOW - i] = value.conj();
            }
        }
        self.inverse
            .process_with_scratch(&mut self.fft, &mut self.scratch);
        let count = if self.skip_hops > 0 {
            self.skip_hops -= 1;
            0
        } else {
            self.owed.min(HOP)
        };
        for i in 0..count {
            output.push(self.overlap[i] + self.fft[i].re * self.window[i] / WINDOW as f32);
        }
        self.owed -= count;
        for i in 0..HOP {
            self.overlap[i] = self.fft[i + HOP].re * self.window[i + HOP] / WINDOW as f32;
        }
        self.input.copy_within(HOP.., 0);
        self.filled = HOP;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: usize = 16_000;

    fn energy_db(samples: &[f32]) -> f64 {
        let power = samples.iter().map(|&s| (s as f64).powi(2)).sum::<f64>() / samples.len() as f64;
        10.0 * (power + 1e-20).log10()
    }

    /// Scale-invariant signal-to-distortion ratio of `estimate` against `reference`.
    fn si_sdr(estimate: &[f32], reference: &[f32]) -> f64 {
        let dot: f64 = estimate.iter().zip(reference).map(|(&e, &r)| e as f64 * r as f64).sum();
        let ref_power: f64 = reference.iter().map(|&r| (r as f64).powi(2)).sum();
        let scale = dot / ref_power;
        let (mut target, mut error) = (0.0f64, 0.0f64);
        for (&e, &r) in estimate.iter().zip(reference) {
            let t = scale * r as f64;
            target += t * t;
            error += (e as f64 - t).powi(2);
        }
        10.0 * (target / error).log10()
    }

    /// Lag (in samples) at which `output` best matches `reference`.
    fn best_lag(output: &[f32], reference: &[f32], max_lag: isize) -> isize {
        (-max_lag..=max_lag)
            .max_by(|&a, &b| {
                let score = |lag: isize| -> f64 {
                    reference
                        .iter()
                        .enumerate()
                        .filter_map(|(i, &r)| {
                            let j = i as isize + lag;
                            (j >= 0 && (j as usize) < output.len())
                                .then(|| r as f64 * output[j as usize] as f64)
                        })
                        .sum()
                };
                score(a).total_cmp(&score(b))
            })
            .unwrap()
    }

    fn noise(len: usize, seed: u64) -> Vec<f32> {
        // Sum of uniform values approximates Gaussian white noise.
        let mut state = seed;
        let mut next = || {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((state >> 40) as f32 / (1u64 << 24) as f32) - 0.5
        };
        (0..len).map(|_| (0..4).map(|_| next()).sum::<f32>()).collect()
    }

    fn run(model: &mut DpdfNet4, input: &[f32], chunk: usize) -> Vec<f32> {
        model.reset().unwrap();
        let mut output = Vec::new();
        for part in input.chunks(chunk) {
            output.extend(model.process(part).unwrap());
        }
        output.extend(model.finish().unwrap());
        output
    }

    /// Real-model smoke test. Needs network on first run (model is cached in the
    /// system temp folder, never the app's model cache) and a 16 kHz mono speech
    /// WAV in `AIVORELAY_DPDFNET_SPEECH_WAV`.
    #[test]
    #[ignore = "downloads the DPDFNet-4 model and needs a speech WAV"]
    fn dpdfnet4_removes_noise_and_keeps_speech_aligned() {
        let wav = std::env::var("AIVORELAY_DPDFNET_SPEECH_WAV")
            .expect("set AIVORELAY_DPDFNET_SPEECH_WAV to a 16 kHz mono speech WAV");
        let mut reader = hound::WavReader::open(&wav).unwrap();
        let spec = reader.spec();
        assert_eq!((spec.sample_rate, spec.channels), (RATE as u32, 1));
        let speech: Vec<f32> = reader
            .samples::<i16>()
            .map(|s| s.unwrap() as f32 / 32768.0)
            .collect();

        let model_path = std::env::temp_dir().join("aivorelay-dpdfnet4-test/dpdfnet4.onnx");
        tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(ensure_model(&model_path))
            .unwrap();
        let mut model = DpdfNet4::load(&model_path).unwrap();

        // 1 s noise-only lead-in and tail around the speech.
        let pad = RATE;
        let mut clean = vec![0.0f32; pad];
        clean.extend(&speech);
        clean.extend(vec![0.0f32; pad]);
        let speech_range = pad..pad + speech.len();
        let speech_db = energy_db(&clean[speech_range.clone()]);

        for snr_db in [10.0f64, 5.0, 0.0] {
            let mut hiss = noise(clean.len(), 7);
            let gain = 10f64.powf((speech_db - snr_db - energy_db(&hiss)) / 20.0) as f32;
            hiss.iter_mut().for_each(|s| *s *= gain);
            let noisy: Vec<f32> = clean.iter().zip(&hiss).map(|(c, n)| c + n).collect();

            let start = std::time::Instant::now();
            let output = run(&mut model, &noisy, 480);
            let elapsed = start.elapsed().as_secs_f64();
            assert_eq!(output.len(), noisy.len(), "output length must match input");
            assert!(output.iter().all(|s| s.is_finite()));

            let lead = 4_000..pad; // skip the first 0.25 s while normalization settles
            let noise_drop = energy_db(&noisy[lead.clone()]) - energy_db(&output[lead.clone()]);
            let sdr_in = si_sdr(&noisy[speech_range.clone()], &clean[speech_range.clone()]);
            let sdr_out = si_sdr(&output[speech_range.clone()], &clean[speech_range.clone()]);
            let lag = best_lag(
                &output[speech_range.clone()],
                &clean[speech_range.clone()],
                640,
            );
            let rtf = elapsed / (noisy.len() as f64 / RATE as f64);
            println!(
                "SNR {snr_db:>4} dB: noise-only drop {noise_drop:.1} dB, SI-SDR {sdr_in:.1} -> {sdr_out:.1} dB, lag {lag} samples, real-time factor {rtf:.3}"
            );
            assert!(noise_drop > 15.0, "noise-only part reduced by only {noise_drop:.1} dB");
            assert!(sdr_out > sdr_in, "speech quality did not improve");
            assert!(lag.abs() <= 16, "output is shifted by {lag} samples");
            assert!(rtf < 1.0, "slower than real time ({rtf:.2})");
        }

        // Chunking must not change the result, and reset must start a fresh stream.
        let mut hiss = noise(clean.len(), 11);
        hiss.iter_mut().for_each(|s| *s *= 0.02);
        let noisy: Vec<f32> = clean.iter().zip(&hiss).map(|(c, n)| c + n).collect();
        let whole = run(&mut model, &noisy, noisy.len());
        for chunk in [1usize, 159, 160, 161, 1024] {
            let streamed = run(&mut model, &noisy, chunk);
            let max_diff = whole
                .iter()
                .zip(&streamed)
                .map(|(a, b)| (a - b).abs())
                .fold(0.0f32, f32::max);
            assert_eq!(streamed.len(), whole.len());
            assert!(max_diff < 1e-5, "chunk {chunk}: max difference {max_diff}");
        }

        // Output for listening checks.
        let out_dir = std::path::Path::new(&wav).with_file_name("dpdfnet4-out");
        std::fs::create_dir_all(&out_dir).unwrap();
        let write = |name: &str, samples: &[f32]| {
            let mut w = hound::WavWriter::create(out_dir.join(name), spec).unwrap();
            for &s in samples {
                w.write_sample((s.clamp(-1.0, 1.0) * 32767.0) as i16).unwrap();
            }
            w.finalize().unwrap();
        };
        write("noisy.wav", &noisy);
        write("denoised.wav", &whole);
    }
}
