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
    ctx: WhisperContext,
    // State of the last run, kept for last_language(). Every run gets a fresh one.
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
        let mut t = Transcriber { ctx, state };
        t.run(&vec![0.0; SAMPLE_RATE], Some("en"), "", 512)?; // warm up the GPU kernels
        Ok(t)
    }

    /// Transcribe 16 kHz mono audio. `language` None = auto-detect.
    ///
    /// Whisper pads every clip to 30 s. When the language is set, we encode only as much
    /// audio as the clip needs (1500 encoder frames = 30 s; never below 512, where quality
    /// drops), which is 2–3x faster for short clips. Not with auto-detect: whisper.cpp's
    /// language detection combined with a reduced window produces garbage on some clips.
    /// As a backstop, a result that looks unreliable is redone with the full window, using
    /// OpenAI Whisper's checks (average log probability below -1, or repetitive text).
    pub fn transcribe(&mut self, audio: &[f32], language: Option<&str>, prompt: &str) -> Result<Transcript, String> {
        let mut tr = self.transcribe_with_retry(audio, language, prompt)?;
        if echoes_vocabulary(&tr, prompt) {
            tr.dropped_echo = Some(std::mem::take(&mut tr.text));
        }
        Ok(tr)
    }

    fn transcribe_with_retry(&mut self, audio: &[f32], language: Option<&str>, prompt: &str) -> Result<Transcript, String> {
        let secs = audio.len() as f32 / SAMPLE_RATE as f32;
        if secs >= 28.0 || language.is_none() {
            return self.run(audio, language, prompt, 0);
        }
        let window = ((secs * 50.0).ceil() as i32 + 128).clamp(512, 1500);
        let fast = self.run(audio, language, prompt, window)?;
        if !fast.unreliable() {
            return Ok(fast);
        }
        let mut full = self.run(audio, language, prompt, 0)?;
        full.retried_from = Some((fast.text, fast.avg_logprob));
        Ok(full)
    }

    fn run(&mut self, audio: &[f32], language: Option<&str>, prompt: &str, audio_ctx: i32) -> Result<Transcript, String> {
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
        // Each dictation stands alone. whisper.cpp otherwise feeds the previous result in as
        // context, so after a Portuguese dictation it would "continue" in Portuguese and
        // translate English speech, even with the language set to English.
        p.set_no_context(true);
        p.set_n_threads(4);
        p.set_audio_ctx(audio_ctx);
        // A fresh state per run (about 10 ms). Reusing one across dictations, with audio_ctx
        // changing between them, corrupted later results: stuttered, repeated words
        // and misheard phrases that the same clip never produced on its own.
        self.state = self.ctx.create_state().map_err(|e| e.to_string())?;
        self.state.full(p, audio).map_err(|e| format!("transcription failed: {e}"))?;

        let mut text = String::new();
        let (mut logprob_sum, mut n_tokens) = (0.0f32, 0usize);
        for seg in self.state.as_iter() {
            text.push_str(&seg.to_str_lossy().map(|t| t.into_owned()).unwrap_or_default());
            for i in 0..seg.n_tokens() {
                let Some(tok) = seg.get_token(i) else { continue };
                let piece = tok.to_str_lossy().map(|t| t.into_owned()).unwrap_or_default();
                if piece.starts_with("[_") || piece.starts_with("<|") {
                    continue; // special tokens
                }
                logprob_sum += tok.token_probability().max(1e-6).ln();
                n_tokens += 1;
            }
        }
        let avg_logprob = if n_tokens == 0 { 0.0 } else { logprob_sum / n_tokens as f32 };
        Ok(Transcript { text: clean(&text), avg_logprob, retried_from: None, dropped_echo: None })
    }

    /// Language Whisper used for the last transcription (the detected one when auto).
    pub fn last_language(&self) -> &'static str {
        whisper_rs::get_lang_str(self.state.full_lang_id_from_state()).unwrap_or("?")
    }
}

pub struct Transcript {
    pub text: String,
    /// Mean log probability of the text tokens; below -1 is unreliable.
    pub avg_logprob: f32,
    /// When the fast pass looked wrong: its text and score (we then used the full window).
    pub retried_from: Option<(String, f32)>,
    /// Text thrown away because it only repeated the vocabulary (see `echoes_vocabulary`).
    pub dropped_echo: Option<String>,
}

impl Transcript {
    fn unreliable(&self) -> bool {
        self.avg_logprob < -1.0 || repetitive(&self.text)
    }
}

/// Text where a few words repeat over and over, e.g. "- 2, - 2, - 2, ...".
fn repetitive(text: &str) -> bool {
    let words: Vec<String> = text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect();
    if words.len() < 12 {
        return false;
    }
    let distinct: std::collections::HashSet<&String> = words.iter().collect();
    (distinct.len() as f32) / (words.len() as f32) < 0.35
}

/// The vocabulary is passed to Whisper as preceding text. On a short or unclear clip,
/// Whisper sometimes just repeats it back ("Ghostty, Whisper"). Treat a result as such an
/// echo when every word in it comes from the vocabulary and it either names two or more
/// entries, or wasn't confident. A confident single entry ("Claude Code") is kept: the
/// person may really have said it.
fn echoes_vocabulary(tr: &Transcript, vocabulary: &str) -> bool {
    let words = |s: &str| -> Vec<String> {
        s.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect()
    };
    let vocab_words: std::collections::HashSet<String> = words(vocabulary).into_iter().collect();
    let text_words = words(&tr.text);
    if text_words.is_empty() || !text_words.iter().all(|w| vocab_words.contains(w)) {
        return false;
    }
    let text = format!(" {} ", text_words.join(" "));
    let entries = vocabulary
        .split(',')
        .map(|e| words(e).join(" "))
        .filter(|e| !e.is_empty() && text.contains(&format!(" {e} ")))
        .count();
    entries >= 2 || tr.avg_logprob < -0.5 || tr.retried_from.is_some()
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
    fn detects_repetition() {
        use super::repetitive;
        assert!(repetitive("- 2, - 2, 2,2, - 2, 2, 3, 2, 2, 2, 1,2- 1,5-2 - 1,4 is - 1,2 almost - 2.b 2, 2 - 2,b 2, works"));
        assert!(!repetitive("Okay, it's probably my dictation, or like I'm not a native English speaker, so I guess it's my fault"));
        assert!(!repetitive("Now a quick one."));
    }

    #[test]
    fn drops_vocabulary_echo() {
        use super::{echoes_vocabulary, Transcript};
        let v = "cmux, Claude Code, Ghostty, Whisper";
        let tr = |text: &str, avg_logprob: f32| Transcript { text: text.into(), avg_logprob, retried_from: None, dropped_echo: None };
        assert!(echoes_vocabulary(&tr("Ghostty, Whisper", -0.2), v));
        assert!(echoes_vocabulary(&tr("Whisper", -0.8), v));
        assert!(!echoes_vocabulary(&tr("Claude Code", -0.1), v));
        assert!(!echoes_vocabulary(&tr("Open Ghostty", -0.9), v));
        assert!(!echoes_vocabulary(&tr("", -2.0), v));
        assert!(!echoes_vocabulary(&tr("Code", -0.9), ""));
    }

    #[test]
    fn strips_markers() {
        assert_eq!(clean(" [BLANK_AUDIO]"), "");
        assert_eq!(clean(" Hello there. [MUSIC] Bye."), "Hello there. Bye.");
        assert_eq!(clean(" (wind blowing)"), "");
        assert_eq!(clean(" I said (quietly) hi"), "I said (quietly) hi");
    }
}
