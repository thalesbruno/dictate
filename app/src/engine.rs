//! Speech-to-text with whisper.cpp (via whisper-rs, on the GPU with Metal).

use crate::support_dir;
use std::{
    fs,
    path::PathBuf,
    process::Command,
    thread,
    time::{Duration, Instant},
};
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperState};

pub const SAMPLE_RATE: usize = 16_000;

/// whisper.cpp model file for a model name from the config (or a file name / path as-is).
pub fn model_file(name: &str) -> String {
    match name {
        "tiny" => "ggml-tiny.bin",
        "base" => "ggml-base.bin",
        "small" => "ggml-small.bin",
        "medium" => "ggml-medium-q5_0.bin",
        "turbo" => "ggml-large-v3-turbo-q5_0.bin",
        "large-v3" => "ggml-large-v3-q5_0.bin",
        other => other,
    }
    .to_string()
}

pub fn models_dir() -> PathBuf {
    support_dir().join("models")
}

/// Local path of the model; a config value containing '/' is used as a path.
pub fn model_path(name: &str) -> PathBuf {
    let file = model_file(name);
    if file.contains('/') { PathBuf::from(file) } else { models_dir().join(file) }
}

/// Download a model from the whisper.cpp repo on Hugging Face, reporting progress (0–100).
pub fn download(name: &str, mut progress: impl FnMut(u32)) -> Result<PathBuf, String> {
    let path = model_path(name);
    if path.exists() {
        return Ok(path);
    }
    let file = model_file(name);
    if file.contains('/') {
        return Err(format!("model file not found: {file}"));
    }
    fs::create_dir_all(models_dir()).map_err(|e| e.to_string())?;
    let url = format!("https://huggingface.co/ggerganov/whisper.cpp/resolve/main/{file}");
    let total = remote_size(&url);
    let part = path.with_extension("part");
    let mut child = Command::new("curl")
        .args(["-sSL", "--fail", "-o"])
        .arg(&part)
        .arg(&url)
        .spawn()
        .map_err(|e| format!("couldn't run curl: {e}"))?;
    loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            if !status.success() {
                let _ = fs::remove_file(&part);
                return Err(format!("download failed: {url}"));
            }
            break;
        }
        if let (Some(total), Ok(meta)) = (total, fs::metadata(&part)) {
            progress((meta.len() * 100 / total.max(1)).min(99) as u32);
        }
        thread::sleep(Duration::from_millis(500));
    }
    fs::rename(&part, &path).map_err(|e| e.to_string())?;
    progress(100);
    Ok(path)
}

fn remote_size(url: &str) -> Option<u64> {
    let out = Command::new("curl").args(["-sIL", url]).output().ok()?;
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().to_string()))
        .filter_map(|v| v.parse().ok())
        .last()
}

pub struct Transcriber {
    // `state` borrows nothing from `ctx` in whisper-rs, but keep ctx alive alongside it.
    _ctx: WhisperContext,
    state: WhisperState,
}

impl Transcriber {
    pub fn load(path: &PathBuf) -> Result<Transcriber, String> {
        whisper_rs::install_logging_hooks(); // keep whisper.cpp's logs out of stderr
        let mut params = WhisperContextParameters::default();
        params.use_gpu(true).flash_attn(true);
        let ctx = WhisperContext::new_with_params(path, params)
            .map_err(|e| format!("couldn't load {}: {e}", path.display()))?;
        let state = ctx.create_state().map_err(|e| e.to_string())?;
        let mut t = Transcriber { _ctx: ctx, state };
        t.transcribe(&vec![0.0; SAMPLE_RATE], None, "")?; // warm up the GPU kernels
        Ok(t)
    }

    /// Transcribe 16 kHz mono audio. `language` None = auto-detect.
    pub fn transcribe(&mut self, audio: &[f32], language: Option<&str>, prompt: &str) -> Result<String, String> {
        let mut p = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        p.set_language(Some(language.unwrap_or("auto")));
        if !prompt.trim().is_empty() {
            p.set_initial_prompt(prompt.trim());
        }
        p.set_print_progress(false);
        p.set_print_realtime(false);
        p.set_print_special(false);
        p.set_print_timestamps(false);
        p.set_no_timestamps(true);
        p.set_n_threads(4);
        // Whisper pads every clip to 30 s; for short clips, only encode what's needed.
        // 1500 encoder frames = 30 s. Below ~10 s (512 frames) quality drops, so never go lower.
        let secs = audio.len() as f32 / SAMPLE_RATE as f32;
        if secs < 28.0 {
            p.set_audio_ctx(((secs * 50.0).ceil() as i32 + 128).clamp(512, 1500));
        }
        self.state.full(p, audio).map_err(|e| format!("transcription failed: {e}"))?;
        let text: String = self
            .state
            .as_iter()
            .map(|s| s.to_str_lossy().map(|t| t.into_owned()).unwrap_or_default())
            .collect();
        Ok(clean(&text))
    }
}

/// Drop whisper.cpp's non-speech markers: "[BLANK_AUDIO]", "[MUSIC]", or a clip that
/// is only a sound description like "(wind blowing)".
fn clean(text: &str) -> String {
    let mut out = String::new();
    let mut depth = 0;
    for ch in text.chars() {
        match ch {
            '[' => depth += 1,
            ']' if depth > 0 => depth -= 1,
            _ if depth == 0 => out.push(ch),
            _ => {}
        }
    }
    let out = out.split_whitespace().collect::<Vec<_>>().join(" ");
    let only_description = out.starts_with('(') && out.ends_with(')') && !out[1..].contains('(');
    if only_description { String::new() } else { out }
}

/// Timing helper for the log.
pub fn secs_since(t: Instant) -> String {
    format!("{:.2}s", t.elapsed().as_secs_f32())
}

#[cfg(test)]
mod tests {
    use super::clean;

    #[test]
    fn strips_markers() {
        assert_eq!(clean(" [BLANK_AUDIO]"), "");
        assert_eq!(clean(" Hello there. [MUSIC] Bye."), "Hello there. Bye.");
        assert_eq!(clean(" (wind blowing)"), "");
        assert_eq!(clean(" I said (quietly) hi"), "I said (quietly) hi");
    }
}
