//! Benchmark whisper.cpp (via whisper-rs, Metal) on a raw 16 kHz mono f32le file:
//!   cargo run --release --example bench_whisper -- <model.bin> <audio.f32> [runs]
use std::time::Instant;
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (model, audio, runs) = (&args[1], &args[2], args.get(3).and_then(|r| r.parse().ok()).unwrap_or(3));
    let bytes = std::fs::read(audio).unwrap();
    let pcm: Vec<f32> = bytes.chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect();

    whisper_rs::install_logging_hooks(); // silence whisper.cpp's stderr logs
    let t = Instant::now();
    let mut cp = WhisperContextParameters::default();
    cp.use_gpu(true).flash_attn(true);
    let ctx = WhisperContext::new_with_params(model, cp).unwrap();
    let mut state = ctx.create_state().unwrap();
    println!("load: {:.2}s", t.elapsed().as_secs_f32());

    for i in 0..=runs {
        let mut p = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        let lang = std::env::var("WLANG").unwrap_or("en".into());
        p.set_language(Some(Box::leak(lang.into_boxed_str())));
        if let Ok(prompt) = std::env::var("PROMPT") { p.set_initial_prompt(Box::leak(prompt.into_boxed_str())); }
        p.set_print_progress(false);
        p.set_print_realtime(false);
        p.set_print_special(false);
        p.set_print_timestamps(false);
        p.set_no_timestamps(true);
        if let Ok(n) = std::env::var("THREADS") { p.set_n_threads(n.parse().unwrap()); }
        if std::env::var("AUDIO_CTX").is_ok() {
            // 1500 encoder frames = 30 s; use just enough for this clip, plus a margin.
            let frames = ((pcm.len() as f32 / 16000.0) * 50.0).ceil() as i32 + 128;
            let min: i32 = std::env::var("AUDIO_CTX").unwrap().parse().unwrap_or(0);
            p.set_audio_ctx(frames.max(min).min(1500));
        }
        let t = Instant::now();
        state.full(p, &pcm).unwrap();
        let text: String = state.as_iter().map(|s| s.to_str_lossy().unwrap().into_owned()).collect();
        let detected = whisper_rs::get_lang_str(state.full_lang_id_from_state()).unwrap_or("?");
        println!("{} {:.2}s [{detected}] {}", if i == 0 { "warm-up" } else { "run    " }, t.elapsed().as_secs_f32(), if i == 0 { text.trim() } else { "" });
    }
}
