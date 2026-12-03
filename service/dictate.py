"""
Push-to-talk dictation with Whisper, running locally via mlx-whisper on Apple Silicon.

Hold the hotkey (default: Right Option), speak, release: the transcription is
pasted into whatever text field has focus.

Normally started by Dictate.app, but it also runs standalone:

    uv run --project service service/dictate.py --model turbo --language en

Besides human-readable logs, it prints machine-readable lines for the app:
    @state loading|idle|recording|transcribing|needs-permission
    @error <message>
"""

import argparse
import os
import signal
import subprocess
import threading
import time

import mlx_whisper
import numpy as np
import sounddevice as sd
from pynput import keyboard

SAMPLE_RATE = 16_000  # Whisper expects 16 kHz mono

MODELS = {
    "tiny": "mlx-community/whisper-tiny-mlx",
    "base": "mlx-community/whisper-base-mlx",
    "small": "mlx-community/whisper-small-mlx",
    "medium": "mlx-community/whisper-medium-mlx",
    "large-v3": "mlx-community/whisper-large-v3-mlx",
    "turbo": "mlx-community/whisper-large-v3-turbo",
}

HOTKEYS = {
    "alt_r": keyboard.Key.alt_r,
    "cmd_r": keyboard.Key.cmd_r,
    "ctrl_r": keyboard.Key.ctrl_r,
    "f13": keyboard.Key.f13,
}


def emit(kind: str, value: str) -> None:
    print(f"@{kind} {value}", flush=True)


def log(msg: str) -> None:
    print(msg, flush=True)


def sound(name: str) -> None:
    subprocess.Popen(["afplay", f"/System/Library/Sounds/{name}.aiff"])


def get_clipboard() -> str:
    return subprocess.run(["pbpaste"], capture_output=True, text=True).stdout


def set_clipboard(text: str) -> None:
    subprocess.run(["pbcopy"], input=text, text=True)


def paste(text: str, kb: keyboard.Controller) -> None:
    """Paste text into the focused app, then restore the previous clipboard."""
    previous = get_clipboard()
    set_clipboard(text)
    time.sleep(0.05)
    with kb.pressed(keyboard.Key.cmd):
        kb.press("v")
        kb.release("v")
    time.sleep(0.3)  # give the target app time to read the clipboard
    set_clipboard(previous)


def main() -> None:
    p = argparse.ArgumentParser()
    p.add_argument("--model", default="turbo", help=f"{' | '.join(MODELS)} or a Hugging Face repo")
    p.add_argument("--language", default=None, help="e.g. en, pt (default: auto-detect)")
    p.add_argument("--hotkey", default="alt_r", choices=HOTKEYS.keys())
    p.add_argument("--prompt", default=None, help="vocabulary hint, e.g. 'cmux, Claude Code'")
    p.add_argument("--quiet", action="store_true", help="no start/stop sounds")
    p.add_argument("--parent-pid", type=int, default=None, help="exit when this process (the app) exits")
    args = p.parse_args()

    # Exit promptly and quietly when the app stops us.
    signal.signal(signal.SIGTERM, lambda *_: os._exit(0))

    # If the app dies without stopping us, don't linger with the hotkey active.
    if args.parent_pid:

        def watch_parent() -> None:
            while True:
                time.sleep(1)
                try:
                    os.kill(args.parent_pid, 0)
                except ProcessLookupError:
                    os._exit(0)

        threading.Thread(target=watch_parent, daemon=True).start()

    repo = MODELS.get(args.model, args.model)
    hotkey = HOTKEYS[args.hotkey]
    kb = keyboard.Controller()

    def run(audio: np.ndarray) -> str:
        return mlx_whisper.transcribe(
            audio, path_or_hf_repo=repo, language=args.language, initial_prompt=args.prompt or None
        )["text"].strip()

    emit("state", "loading")
    log(f"Loading Whisper model '{repo}' (downloads on first run)...")
    run(np.zeros(SAMPLE_RATE, dtype=np.float32))  # warm-up: download + load into memory

    frames: list[np.ndarray] = []
    recording = threading.Event()
    lock = threading.Lock()

    def on_audio(indata, _frames, _time, status):
        if recording.is_set():
            frames.append(indata[:, 0].copy())

    def transcribe(audio: np.ndarray) -> None:
        if len(audio) < SAMPLE_RATE * 0.3:  # ignore taps shorter than 0.3s
            emit("state", "idle")
            return
        if not np.any(audio):
            emit("error", "Microphone is silent: allow Dictate under Privacy & Security → Microphone")
            emit("state", "idle")
            return
        with lock:
            emit("state", "transcribing")
            t0 = time.time()
            try:
                text = run(audio)
            except Exception as e:  # keep the service alive
                emit("error", f"Transcription failed: {e}")
                emit("state", "idle")
                return
            log(f"-> {text!r} ({time.time() - t0:.1f}s)")
            if text:
                paste(text + " ", kb)
            emit("state", "idle")

    def on_press(key):
        if key == hotkey and not recording.is_set():
            frames.clear()
            recording.set()
            if not args.quiet:
                sound("Tink")
            emit("state", "recording")

    def on_release(key):
        if key == hotkey and recording.is_set():
            recording.clear()
            if not args.quiet:
                sound("Pop")
            audio = np.concatenate(frames) if frames else np.zeros(0, dtype=np.float32)
            threading.Thread(target=transcribe, args=(audio,), daemon=True).start()

    with sd.InputStream(samplerate=SAMPLE_RATE, channels=1, dtype="float32", callback=on_audio):
        with keyboard.Listener(on_press=on_press, on_release=on_release) as listener:
            time.sleep(0.2)
            if getattr(listener, "IS_TRUSTED", True):
                log(f"Ready. Hold [{args.hotkey}] to talk, release to paste.")
                emit("state", "idle")
            else:
                emit("state", "needs-permission")
            listener.join()


if __name__ == "__main__":
    main()
