//! `dictate` — control the Dictate menu bar app from the terminal.

use clap::{Parser, Subcommand};
use dictate::*;
use std::{
    env, fs,
    os::unix::process::CommandExt,
    process::{exit, Command},
    thread::sleep,
    time::{Duration, Instant},
};

#[derive(Parser)]
#[command(version, about = "Control Dictate, the push-to-talk Whisper dictation app")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Start Dictate (no-op if already running)
    Start,
    /// Quit Dictate
    Stop,
    /// Quit and start again (applies config changes)
    Restart,
    /// Show whether it's running and the current settings
    Status,
    /// Show the log (transcriptions, errors)
    Logs {
        /// Keep printing new lines
        #[arg(short, long)]
        follow: bool,
        /// Number of lines to show
        #[arg(short = 'n', long, default_value_t = 20)]
        lines: usize,
    },
    /// Edit config.toml in $EDITOR, then restart if it changed
    Config,
    /// Start automatically at login: `on` or `off`
    Login {
        #[arg(value_parser = ["on", "off"])]
        state: String,
    },
}

fn fail(msg: &str) -> ! {
    eprintln!("✗ {msg}");
    exit(1)
}

fn start() {
    if let Some(pid) = app_pid() {
        println!("● already running (pid {pid}, {})", read_state());
        return;
    }
    let app = find_app().unwrap_or_else(|| fail("Dictate.app not found in ~/Applications or /Applications; run scripts/install.sh"));
    write_state("starting");
    if !Command::new("open").arg(&app).status().is_ok_and(|s| s.success()) {
        fail("couldn't open Dictate.app");
    }
    print!("Starting (loading model)…");
    let _ = std::io::Write::flush(&mut std::io::stdout());
    let began = Instant::now();
    while began.elapsed() < Duration::from_secs(600) {
        sleep(Duration::from_millis(300));
        match read_state().as_str() {
            "idle" => {
                println!("\r● running — hold {} to talk   ", Config::load().hotkey_label());
                return;
            }
            "needs-permission" => {
                println!("\r⚠ running, but macOS hasn't allowed it yet: add Dictate.app under System Settings → Privacy & Security → Accessibility and Input Monitoring, then `dictate restart`.");
                return;
            }
            "crashed" => fail("the service failed to start; see `dictate logs`"),
            _ if began.elapsed() > Duration::from_secs(5) && app_pid().is_none() => {
                fail("Dictate exited during startup; see `dictate logs`")
            }
            _ => {}
        }
    }
    println!("\r⚠ still loading after 10 minutes; check `dictate logs -f`");
}

fn stop() {
    let Some(pid) = app_pid() else {
        println!("○ not running");
        return;
    };
    unsafe { libc::kill(pid, libc::SIGTERM) };
    let deadline = Instant::now() + Duration::from_secs(8);
    while process_alive(pid) && Instant::now() < deadline {
        sleep(Duration::from_millis(100));
    }
    if process_alive(pid) {
        unsafe { libc::kill(pid, libc::SIGKILL) };
    }
    // Let LaunchServices register the quit, otherwise an immediate `open` is ignored.
    sleep(Duration::from_millis(800));
    println!("○ stopped");
}

fn status() {
    let cfg = Config::load();
    match app_pid() {
        Some(pid) => println!("● running   pid {pid}, {}", read_state()),
        None => println!("○ stopped"),
    }
    let lang = if cfg.language.is_empty() { "auto" } else { &cfg.language };
    println!("  model     {}   language {lang}   key {}", cfg.model, cfg.hotkey_label());
    if !cfg.vocabulary.is_empty() {
        println!("  vocab     {}", cfg.vocabulary);
    }
    println!("  at login  {}", if login_item_enabled() { "on" } else { "off" });
    println!("  config    {}", config_path().display());
    println!("  log       {}", log_path().display());
}

fn logs(follow: bool, n: usize) {
    if follow {
        let err = Command::new("tail").args(["-n", &n.to_string(), "-F"]).arg(log_path()).exec();
        fail(&format!("tail: {err}"));
    }
    let text = fs::read_to_string(log_path()).unwrap_or_default();
    let lines: Vec<&str> = text.lines().filter(|l| !l.contains("Fetching")).collect();
    for l in &lines[lines.len().saturating_sub(n)..] {
        println!("{l}");
    }
}

fn config() {
    let before = Config::load(); // creates the file if missing
    let editor = env::var("VISUAL").or_else(|_| env::var("EDITOR")).unwrap_or_else(|_| "nano".into());
    let ok = Command::new("sh")
        .args(["-c", &format!("{editor} \"$1\""), "sh"])
        .arg(config_path())
        .status()
        .is_ok_and(|s| s.success());
    if !ok {
        fail("editor exited with an error");
    }
    let text = fs::read_to_string(config_path()).unwrap_or_default();
    if let Err(e) = toml::from_str::<Config>(&text) {
        fail(&format!("config.toml is invalid: {e}"));
    }
    if Config::load() != before && app_pid().is_some() {
        println!("Config changed, restarting…");
        stop();
        start();
    }
}

fn main() {
    // Exit quietly when piped into `head` etc. instead of panicking.
    unsafe { libc::signal(libc::SIGPIPE, libc::SIG_DFL) };
    match Cli::parse().cmd {
        Cmd::Start => start(),
        Cmd::Stop => stop(),
        Cmd::Restart => {
            stop();
            start();
        }
        Cmd::Status => status(),
        Cmd::Logs { follow, lines } => logs(follow, lines),
        Cmd::Config => config(),
        Cmd::Login { state } => match set_login_item(state == "on") {
            Ok(()) => println!("start at login: {state}"),
            Err(e) => fail(&format!("couldn't change login items: {e}")),
        },
    }
}
