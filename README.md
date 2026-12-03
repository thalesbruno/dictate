# Dictate

Push-to-talk dictation for macOS that runs entirely on your Mac.

Hold a key, speak, let go: what you said is typed into whatever text field has
focus: your editor, terminal, browser, chat app. Speech is transcribed locally
by [OpenAI's Whisper](https://github.com/openai/whisper) running on your Mac's
GPU through [whisper.cpp](https://github.com/ggml-org/whisper.cpp), so no audio
ever leaves your machine. It's a single native app written in Rust: no Python,
no server.

- **Menu bar app**: shows when it's ready, recording or transcribing; switch
  model, language and hotkey from the menu.
- **CLI**: `dictate start | stop | restart | status | logs | config | login`.
- **Fast**: the model stays loaded on the GPU; with the language set, a
  sentence with Large v3 Turbo takes about 0.3–0.4 s on an M5.

## Requirements

- macOS 13+ on Apple Silicon
- To build: [Rust](https://rustup.rs), `cmake` (`brew install cmake`) and the Xcode command line tools

## Install

```sh
git clone https://github.com/thalesbruno/dictate.git
cd dictate
scripts/create-signing-identity.sh   # optional, recommended (see below)
scripts/install.sh
```

This builds `Dictate.app` into `~/Applications`, installs the `dictate` CLI with
`cargo install`, and launches the app.

The first time, macOS asks you to allow Dictate. Turn it on in
**System Settings → Privacy & Security**:

1. **Accessibility** (to paste) and **Input Monitoring** (to see the push-to-talk key).
   Dictate notices and starts listening as soon as both are on.
2. The first time you dictate, allow **Microphone** access.

The **Privacy Settings** submenu opens each of these pages. If the switches are
on but Dictate still asks, the entries belong to an older build: remove Dictate
from both lists with **−** and relaunch it, or run
`tccutil reset Accessibility io.github.thalesbruno.dictate` (and the same with `ListenEvent`).

The first launch also downloads the Whisper model (Turbo is 574 MB) from the
[whisper.cpp model repo](https://huggingface.co/ggerganov/whisper.cpp) on Hugging Face.
After that, Dictate works offline.

### Why a signing identity?

macOS ties privacy permissions to the app's code signature. Without a developer
certificate, the app is signed ad-hoc, and that signature changes on every
build, so macOS forgets the permissions each time you rebuild.
`scripts/create-signing-identity.sh` creates a self-signed certificate in your
login keychain (it asks for your password to trust it for code signing) and the
installer then signs with it, so permissions survive updates.

## Use

Hold **Right Option ⌥** (configurable), speak, release. You'll hear a click when
recording starts and a pop when it stops; the text appears a moment later.

The menu bar icon shows the state:

| Icon | Meaning |
| --- | --- |
| microphone | ready |
| red microphone | recording |
| microphone with dots | loading the model or transcribing |
| crossed-out microphone | stopped, or needs permissions |

### Menu

Start/Stop, Restart, **Model**, **Language** (auto-detect by default),
**Push-to-Talk Key**, **Vocabulary…** (names and jargon Whisper should expect,
e.g. `Kubernetes, Claude Code`), Sounds, Start at Login, and shortcuts to the
privacy settings (Accessibility, Input Monitoring, Microphone), config file and log.

### CLI

```
dictate start        # launch the app and wait until the model is loaded
dictate stop
dictate restart      # e.g. after editing the config by hand
dictate status
dictate logs [-f] [-n 50]
dictate config       # edit config.toml in $EDITOR, restart if changed
dictate login on|off # start at login
```

### Models

| Model | Download | Notes |
| --- | --- | --- |
| `tiny`, `base` | 75–142 MB | fastest; English is OK, other languages weak |
| `small` | 466 MB | |
| `medium` | 539 MB | 5-bit quantized |
| `turbo` (default) | 574 MB | Large v3 Turbo, 5-bit quantized: near Large v3 accuracy, much faster |
| `large-v3` | 1.1 GB | 5-bit quantized; most accurate, slowest |

`model` in the config file also accepts any whisper.cpp `ggml-*.bin` file name
from that repo, or a path to a model file.

## Files

| Path | What |
| --- | --- |
| `~/Library/Application Support/Dictate/config.toml` | settings |
| `~/Library/Application Support/Dictate/models` | downloaded models |
| `~/Library/Logs/Dictate.log` | log (transcriptions, errors) |

## How it works

Everything runs inside `Dictate.app` (Rust):

| Part | Code | How |
| --- | --- | --- |
| Push-to-talk key | `app/src/hotkey.rs` | listen-only Quartz event tap (Input Monitoring) |
| Recording | `app/src/audio.rs` | `cpal`; the mic is open only while the key is held |
| Transcription | `app/src/engine.rs` | `whisper-rs` → whisper.cpp with Metal, on a worker thread |
| Typing | `app/src/paste.rs` | clipboard + ⌘V (Accessibility), then restores your clipboard |
| Menu bar | `app/src/bin/dictate-app.rs` | `tray-icon` + `tao` |
| CLI | `app/src/bin/dictate.rs` | talks to the app through its pid/state files |

Whisper pads every clip to 30 seconds. When you pick a language, Dictate
encodes only as much as the clip needs (at least ~10 s, below which accuracy
drops), which makes short dictations 2–3× faster, so **set your language** if you
mostly dictate in one. With auto-detect it uses the full window, because
whisper.cpp's language detection doesn't work reliably with a reduced one. Any
result that still looks unreliable (low confidence or repetitive) is
transcribed again with the full window.

The menu bar icons are drawn in code (`app/src/icon.rs`; preview with
`cargo run --example render_icons`), and the pixel-art app icon is generated by
`scripts/make-icon.py`. `cargo run --release --example bench_whisper -- <model> <audio.f32>`
benchmarks a model on raw 16 kHz mono audio.

## Uninstall

```sh
dictate login off; dictate stop
rm -rf ~/Applications/Dictate.app "$HOME/Library/Application Support/Dictate" ~/Library/Logs/Dictate.log
cargo uninstall dictate
```


## License

MIT
