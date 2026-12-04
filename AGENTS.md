# AGENTS.md

Dictate is a push-to-talk dictation app for macOS (Apple Silicon): a Rust menu-bar app
running whisper.cpp on Metal through `whisper-rs`. See README.md for features and layout.

## Build and run

- Build: `cargo build --release --manifest-path app/Cargo.toml`
- Install and relaunch the real app: `scripts/install.sh` (builds `Dictate.app` into
  `~/Applications`, installs the `dictate` CLI, launches). A change isn't live until this runs.
- CLI: `dictate status | restart | logs -n 50`
- Needs `cmake` and Xcode command line tools to build whisper.cpp.

## Files at runtime

- Config: `~/Library/Application Support/Dictate/config.toml`
- Log: `~/Library/Logs/Dictate.log`. Each dictation logs its text, duration, time, language
  and avg logprob, plus any rejected fast pass.
- Recordings: with `save_last_recording = true`, the last 20 clips are kept in
  `~/Library/Application Support/Dictate/recordings` as raw 16 kHz mono f32le, named by
  timestamp. The log line names the file.

## Testing transcription changes

Test with real recordings, not synthetic `say` clips: the real bugs only showed up with real
speech, including mixed-language use.

- `cargo run --release --example replay_recordings`: runs every saved clip, oldest first,
  through one long-lived `engine::Transcriber`, the way the app does. Compare its output
  against the log.
- `cargo run --release --example bench_whisper -- <model.bin> <clip.f32> [runs]`: one clip
  on a fresh state. Env: `WLANG`, `AUDIO_CTX`, `PROMPT`, `THREADS`.
- The app uses the quantized model (`ggml-large-v3-turbo-q5_0.bin` for `turbo`). Benchmark
  that one, not the full-precision model.

## Engine pitfalls (app/src/engine.rs)

- A reduced `audio_ctx` combined with language auto-detect gives garbage, so the reduced
  window is only used when a language is set. Results with logprob < -1 or repetitive text
  are retried with the full window.
- `no_context` must stay `true`. Otherwise the previous transcript becomes the prompt, and
  speech came out translated into the previous dictation's language.
- Every run creates a fresh `WhisperState` (about 10 ms). Reusing one state across
  dictations while `audio_ctx` changed corrupted later results: stuttered words and
  misheard phrases.
- The vocabulary is passed as Whisper's initial prompt. On short or unclear clips Whisper can
  repeat it back, or bend ordinary words toward it. Results that only repeat vocabulary entries
  are dropped (`echoes_vocabulary`). Keep the vocabulary to unusual names, not common words.
- Output is deterministic and doesn't depend on CPU load. If live output differs from a
  fresh replay of the same clip, look for state carried between runs.

## macOS permissions

Privacy grants (Accessibility, Input Monitoring, Microphone) are tied to the code signature.
`scripts/create-signing-identity.sh` creates a stable local identity so rebuilds keep them.
If the app says it needs permissions after a rebuild, check how it was signed before
touching the code.

## Conventions

- Keep commit messages short and imperative, like the existing history.
- Keep README.md in step when behavior, files or commands change.
