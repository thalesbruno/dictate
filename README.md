# Dictate

Push-to-talk dictation for macOS that runs entirely on your Mac.

Hold a key, speak, let go: what you said is typed into whatever text field has
focus: your editor, terminal, browser, chat app. Speech is transcribed locally
by [OpenAI's Whisper](https://github.com/openai/whisper) running on Apple
Silicon through [MLX](https://github.com/ml-explore/mlx-examples/tree/main/whisper),
so no audio ever leaves your machine.

- **Menu bar app**: shows when it's ready, recording or transcribing; switch
  model, language and hotkey from the menu.
- **CLI**: `dictate start | stop | restart | status | logs | config | login`.
- **Fast**: the model stays loaded; a sentence with Large v3 Turbo takes a second or two on an M-series Mac.

## Requirements

- macOS 13+ on Apple Silicon
- [Rust](https://rustup.rs) and [uv](https://docs.astral.sh/uv/) (to build and to run the Python service)

## Install

```sh
git clone https://github.com/thalesbruno/dictate.git
cd dictate
scripts/create-signing-identity.sh   # optional, recommended (see below)
scripts/install.sh
```

This builds `Dictate.app` into `~/Applications`, installs the `dictate` CLI with
`cargo install`, installs the Python dependencies, and launches the app.

The first time, macOS has to allow Dictate:

1. **System Settings → Privacy & Security → Accessibility**: add `~/Applications/Dictate.app` (to paste).
2. **… → Input Monitoring**: add it too (to see the push-to-talk key).
3. Choose **Restart** from the Dictate menu (or run `dictate restart`).
4. The first time you dictate, allow **Microphone** access.

The first launch also downloads the Whisper model (Turbo is about 1.6 GB).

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

| Model | Size | Notes |
| --- | --- | --- |
| `tiny`, `base` | 75–150 MB | fastest, English is OK, other languages weak |
| `small`, `medium` | 0.5–1.5 GB | |
| `turbo` (default) | 1.6 GB | near Large v3 accuracy, much faster |
| `large-v3` | 3 GB | most accurate, slowest |

Any MLX Whisper repo on Hugging Face also works as `model` in the config file.

## Files

| Path | What |
| --- | --- |
| `~/Library/Application Support/Dictate/config.toml` | settings |
| `~/Library/Application Support/Dictate/venv` | Python environment |
| `~/Library/Logs/Dictate.log` | log (transcriptions, errors) |
| `~/.cache/huggingface` | downloaded models |

## How it works

```
Dictate.app (Rust: tray-icon/tao)  ──spawns──▶  uv run service/dictate.py (Python)
   menu bar icon + menu       ◀── @state lines ──   hotkey listener (pynput)
   config.toml, log                                 mic → mlx-whisper → ⌘V paste
         ▲
dictate CLI (Rust) ── pid/state files, open/SIGTERM
```

- `service/dictate.py` records while the key is held, transcribes with
  `mlx-whisper`, and pastes by putting the text on the clipboard, pressing ⌘V
  and restoring your previous clipboard.
- `Dictate.app` runs the service as its child process, so macOS attributes the
  permissions to Dictate.app. It reads `@state …` lines from the service to
  update the icon.
- The menu bar icons are drawn in code (`app/src/icon.rs`); preview them with
  `cargo run --example render_icons`.

The service also runs on its own, without the app:

```sh
uv run --project service service/dictate.py --model turbo --language en
```

(Your terminal then needs the Accessibility and Input Monitoring permissions.)

## Uninstall

```sh
dictate login off; dictate stop
rm -rf ~/Applications/Dictate.app "$HOME/Library/Application Support/Dictate" ~/Library/Logs/Dictate.log
cargo uninstall dictate
```

Downloaded models are in `~/.cache/huggingface/hub` (`models--mlx-community--whisper-*`).

## License

MIT
