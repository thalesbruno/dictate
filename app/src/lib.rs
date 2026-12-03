//! Shared pieces of the Dictate menu bar app and the `dictate` CLI:
//! file locations, the config file, and how to find the running app.

use serde::{Deserialize, Serialize};
use std::{env, fs, io, path::PathBuf, process::Command};

pub mod audio;
pub mod engine;
pub mod hotkey;
pub mod icon;
pub mod paste;
pub mod perms;

pub const BUNDLE_ID: &str = "io.github.thalesbruno.dictate";

/// Whisper models offered in the menu (keys understood by service/dictate.py).
pub const MODELS: &[(&str, &str)] = &[
    ("tiny", "Tiny (fastest)"),
    ("base", "Base"),
    ("small", "Small"),
    ("medium", "Medium"),
    ("turbo", "Large v3 Turbo (recommended)"),
    ("large-v3", "Large v3 (most accurate)"),
];

/// Languages offered in the menu; "" means auto-detect.
pub const LANGUAGES: &[(&str, &str)] = &[
    ("", "Auto-detect"),
    ("en", "English"),
    ("pt", "Portuguese"),
    ("es", "Spanish"),
    ("fr", "French"),
    ("de", "German"),
    ("it", "Italian"),
    ("ja", "Japanese"),
];

pub const HOTKEYS: &[(&str, &str)] = &[
    ("alt_r", "Right Option ⌥"),
    ("cmd_r", "Right Command ⌘"),
    ("ctrl_r", "Right Control ⌃"),
    ("f13", "F13"),
];

pub fn home() -> PathBuf {
    PathBuf::from(env::var("HOME").expect("HOME not set"))
}

/// ~/Library/Application Support/Dictate — config, state, Python venv.
pub fn support_dir() -> PathBuf {
    home().join("Library/Application Support/Dictate")
}
pub fn config_path() -> PathBuf {
    support_dir().join("config.toml")
}
pub fn pid_path() -> PathBuf {
    support_dir().join("app.pid")
}
pub fn state_path() -> PathBuf {
    support_dir().join("state")
}
pub fn venv_dir() -> PathBuf {
    support_dir().join("venv")
}
pub fn log_path() -> PathBuf {
    home().join("Library/Logs/Dictate.log")
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Config {
    /// tiny | base | small | medium | turbo | large-v3, or a Hugging Face repo id
    pub model: String,
    /// Language code such as "en"; empty = auto-detect
    pub language: String,
    /// alt_r | cmd_r | ctrl_r | f13
    pub hotkey: String,
    /// Words Whisper should expect (names, jargon), comma separated
    pub vocabulary: String,
    /// Play a sound when recording starts and stops
    pub sounds: bool,
    /// Debugging aid: keep the 20 most recent clips as raw 16 kHz mono f32 in
    /// ~/Library/Application Support/Dictate/recordings/
    pub save_last_recording: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            model: "turbo".into(),
            language: String::new(),
            hotkey: "alt_r".into(),
            vocabulary: String::new(),
            sounds: true,
            save_last_recording: false,
        }
    }
}

const CONFIG_HEADER: &str = "\
# Dictate settings. The menu bar app rewrites this file when you change
# settings from its menu; after editing by hand run `dictate restart`.
#
# model      tiny | base | small | medium | turbo | large-v3 (or a Hugging Face repo)
# language   e.g. \"en\", \"pt\"; empty = auto-detect
# hotkey     alt_r | cmd_r | ctrl_r | f13   (hold to talk)
# vocabulary words Whisper should expect, e.g. \"Kubernetes, Claude Code\"
# sounds     play a sound when recording starts/stops
# save_last_recording  keep the 20 most recent clips on disk (for debugging transcriptions)

";

impl Config {
    /// Load the config, creating it with defaults if missing.
    pub fn load() -> Config {
        match fs::read_to_string(config_path()) {
            Ok(text) => toml::from_str(&text).unwrap_or_else(|e| {
                eprintln!("config.toml is invalid, using defaults: {e}");
                Config::default()
            }),
            Err(_) => {
                let c = Config::default();
                let _ = c.save();
                c
            }
        }
    }

    pub fn save(&self) -> io::Result<()> {
        fs::create_dir_all(support_dir())?;
        let body = toml::to_string(self).map_err(io::Error::other)?;
        fs::write(config_path(), format!("{CONFIG_HEADER}{body}"))
    }

    /// Arguments for service/dictate.py.
    pub fn service_args(&self) -> Vec<String> {
        let mut a = vec!["--model".into(), self.model.clone(), "--hotkey".into(), self.hotkey.clone()];
        if !self.language.is_empty() {
            a.extend(["--language".into(), self.language.clone()]);
        }
        if !self.vocabulary.trim().is_empty() {
            a.extend(["--prompt".into(), self.vocabulary.trim().to_string()]);
        }
        if !self.sounds {
            a.push("--quiet".into());
        }
        a
    }

    pub fn hotkey_label(&self) -> &str {
        HOTKEYS.iter().find(|(k, _)| *k == self.hotkey).map(|(_, l)| *l).unwrap_or("hotkey")
    }
}

/// Where Dictate.app is installed.
pub fn find_app() -> Option<PathBuf> {
    [home().join("Applications/Dictate.app"), PathBuf::from("/Applications/Dictate.app")]
        .into_iter()
        .find(|p| p.exists())
}

pub fn process_alive(pid: i32) -> bool {
    unsafe { libc::kill(pid, 0) == 0 }
}

/// PID of the running menu bar app, verified against the process table.
pub fn app_pid() -> Option<i32> {
    let pid: i32 = fs::read_to_string(pid_path()).ok()?.trim().parse().ok()?;
    let out = Command::new("ps").args(["-p", &pid.to_string(), "-o", "comm="]).output().ok()?;
    String::from_utf8_lossy(&out.stdout).contains("Dictate.app").then_some(pid)
}

/// Current service state as written by the app (loading, idle, recording, ...).
pub fn read_state() -> String {
    fs::read_to_string(state_path()).map(|s| s.trim().to_string()).unwrap_or_default()
}

pub fn write_state(state: &str) {
    let _ = fs::write(state_path(), state);
}

/// Login items are managed through System Events (works for unsandboxed apps).
pub fn login_item_enabled() -> bool {
    Command::new("osascript")
        .args(["-e", "tell application \"System Events\" to get the name of every login item"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).split(", ").any(|n| n.trim() == "Dictate"))
        .unwrap_or(false)
}

pub fn set_login_item(on: bool) -> Result<(), String> {
    if on == login_item_enabled() {
        return Ok(());
    }
    let script = if on {
        let app = find_app().ok_or("Dictate.app is not installed")?;
        format!(
            "tell application \"System Events\" to make login item at end with properties {{path:\"{}\", hidden:true}}",
            app.display()
        )
    } else {
        "tell application \"System Events\" to delete (every login item whose name is \"Dictate\")".into()
    };
    let out = Command::new("osascript").args(["-e", &script]).output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}
