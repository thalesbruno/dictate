//! Dictate.app — menu bar app: hold a key, speak, release; the text is pasted
//! into the focused app. Everything runs in this process: the key listener
//! (event tap), microphone (cpal), Whisper (whisper.cpp on Metal) and pasting.

use dictate::{audio, engine, hotkey::Hotkey, icon::Glyph, paste, perms, *};
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    process::Command,
    sync::{mpsc, Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use tao::{
    event::{Event, StartCause},
    event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy},
    platform::macos::{ActivationPolicy, EventLoopExtMacOS},
};
use tray_icon::{
    menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu},
    Icon, TrayIcon, TrayIconBuilder,
};

#[derive(Debug)]
enum Ev {
    Menu(String),
    /// Push-to-talk key pressed (true) or released (false).
    Key(bool),
    /// Model download progress for load number `.0`.
    Progress(u64, u32),
    /// Model load number `.0` finished.
    Loaded(u64, Result<(), String>),
    Transcribed(Result<(), String>),
    Vocabulary(String),
    LoginChanged,
    /// Periodic check, used to notice newly granted permissions.
    Tick,
    Quit,
}

type Log = Arc<Mutex<File>>;

fn logln(log: &Log, line: &str) {
    if let Ok(mut f) = log.lock() {
        let _ = writeln!(f, "{line}");
    }
}

// ---------- transcription worker ----------

enum Job {
    Load { id: u64, model: String },
    Unload,
    Transcribe { audio: Vec<f32>, language: Option<String>, prompt: String, save: bool },
}

/// Owns the Whisper model on its own thread, so loading and transcribing never block the menu.
fn spawn_worker(proxy: EventLoopProxy<Ev>, log: Log) -> mpsc::Sender<Job> {
    let (tx, rx) = mpsc::channel::<Job>();
    thread::spawn(move || {
        let mut model: Option<engine::Transcriber> = None;
        for job in rx {
            match job {
                Job::Load { id, model: name } => {
                    model = None; // free the old model first
                    let t = Instant::now();
                    let result = engine::download(&name, |pct| {
                        let _ = proxy.send_event(Ev::Progress(id, pct));
                    })
                    .and_then(|path| engine::Transcriber::load(&path));
                    let result = result.map(|m| {
                        logln(&log, &format!("model '{name}' loaded in {}", engine::secs_since(t)));
                        model = Some(m);
                    });
                    let _ = proxy.send_event(Ev::Loaded(id, result));
                }
                Job::Unload => model = None,
                Job::Transcribe { audio, language, prompt, save } => {
                    let saved = if save { save_recording(&audio) } else { String::new() };
                    let result = match model.as_mut() {
                        None => Err("model not loaded".to_string()),
                        Some(m) => {
                            let t = Instant::now();
                            m.transcribe(&audio, language.as_deref(), &prompt).and_then(|tr| {
                                let secs = audio.len() as f32 / engine::SAMPLE_RATE as f32;
                                let lang = m.last_language();
                                if let Some((bad, score)) = &tr.retried_from {
                                    logln(&log, &format!("   fast pass rejected (logprob {score:.2}): {bad:?}"));
                                }
                                if let Some(echo) = &tr.dropped_echo {
                                    logln(&log, &format!("   dropped, only repeats the vocabulary: {echo:?}"));
                                }
                                logln(
                                    &log,
                                    &format!(
                                        "-> {:?} ({secs:.1}s of audio in {}, {lang}, logprob {:.2}{saved})",
                                        tr.text,
                                        engine::secs_since(t),
                                        tr.avg_logprob
                                    ),
                                );
                                if tr.text.is_empty() { Ok(()) } else { paste::paste(&format!("{} ", tr.text)) }
                            })
                        }
                    };
                    let _ = proxy.send_event(Ev::Transcribed(result));
                }
            }
        }
    });
    tx
}

/// Keep the clip (debugging aid, opt-in); the 20 most recent are kept.
fn save_recording(audio: &[f32]) -> String {
    let dir = support_dir().join("recordings");
    let _ = fs::create_dir_all(&dir);
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let name = format!("{ms}.f32");
    let bytes: Vec<u8> = audio.iter().flat_map(|s| s.to_le_bytes()).collect();
    if fs::write(dir.join(&name), bytes).is_err() {
        return String::new();
    }
    let mut files: Vec<_> = fs::read_dir(&dir).into_iter().flatten().flatten().map(|e| e.path()).collect();
    files.sort();
    for old in files.iter().rev().skip(20) {
        let _ = fs::remove_file(old);
    }
    format!(", saved {name}")
}

// ---------- app state ----------

struct App {
    cfg: Config,
    log: Log,
    proxy: EventLoopProxy<Ev>,
    worker: mpsc::Sender<Job>,
    hotkey: Option<Hotkey>,
    recording: Option<audio::Recording>,
    /// The user hasn't chosen Stop.
    running: bool,
    load_id: u64,
    loading: bool,
    download_pct: Option<u32>,
    load_error: Option<String>,
    transcribing: bool,
    /// Last problem with a dictation, shown until the next recording.
    error: Option<String>,
}

impl App {
    fn state(&self) -> &'static str {
        if !self.running {
            "stopped"
        } else if self.load_error.is_some() {
            "crashed"
        } else if self.loading {
            "loading"
        } else if self.hotkey.is_none() || !perms::accessibility() {
            "needs-permission"
        } else if self.recording.is_some() {
            "recording"
        } else if self.transcribing {
            "transcribing"
        } else {
            "idle"
        }
    }

    /// (Re)load the model and make sure the key listener runs.
    fn start(&mut self) {
        let _ = self.cfg.save();
        self.running = true;
        self.load_error = None;
        self.error = None;
        self.loading = true;
        self.download_pct = None;
        self.load_id += 1;
        logln(&self.log, &format!("--- starting: model {}, key {}", self.cfg.model, self.cfg.hotkey));
        let _ = self.worker.send(Job::Load { id: self.load_id, model: self.cfg.model.clone() });
        self.ensure_hotkey();
    }

    fn stop(&mut self) {
        self.running = false;
        self.recording = None;
        self.loading = false;
        self.load_id += 1; // ignore a load still in flight
        let _ = self.worker.send(Job::Unload);
        logln(&self.log, "--- stopped");
    }

    fn ensure_hotkey(&mut self) {
        if let Some(h) = &self.hotkey {
            h.set_key(&self.cfg.hotkey);
            return;
        }
        let proxy = self.proxy.clone();
        match Hotkey::start(&self.cfg.hotkey, move |down| {
            let _ = proxy.send_event(Ev::Key(down));
        }) {
            Ok(h) => self.hotkey = Some(h),
            Err(e) => logln(&self.log, &format!("key listener: {e}")),
        }
        logln(
            &self.log,
            &format!(
                "permissions: accessibility={} input-monitoring={} key-listener={}",
                perms::accessibility(),
                perms::input_monitoring(),
                self.hotkey.is_some()
            ),
        );
    }

    fn key(&mut self, down: bool) {
        if down {
            if self.state() != "idle" {
                return;
            }
            match audio::start() {
                Ok(rec) => {
                    self.recording = Some(rec);
                    self.error = None;
                    if self.cfg.sounds {
                        paste::sound("Tink");
                    }
                }
                Err(e) => {
                    logln(&self.log, &format!("error: {e}"));
                    self.error = Some(e);
                }
            }
            return;
        }
        let Some(rec) = self.recording.take() else { return };
        if self.cfg.sounds {
            paste::sound("Pop");
        }
        let audio = rec.finish();
        if audio.len() < engine::SAMPLE_RATE * 3 / 10 {
            return; // a tap shorter than 0.3 s
        }
        if audio.iter().all(|&s| s == 0.0) {
            self.error = Some("Microphone is silent: allow Dictate under Privacy Settings → Microphone".into());
            return;
        }
        self.transcribing = true;
        let language = (!self.cfg.language.is_empty()).then(|| self.cfg.language.clone());
        let _ = self.worker.send(Job::Transcribe {
            audio,
            language,
            prompt: self.cfg.vocabulary.clone(),
            save: self.cfg.save_last_recording,
        });
    }
}

// ---------- the menu ----------

struct Ui {
    tray: TrayIcon,
    status: MenuItem,
    toggle: MenuItem,
    models: Vec<(String, CheckMenuItem)>,
    languages: Vec<(String, CheckMenuItem)>,
    hotkeys: Vec<(String, CheckMenuItem)>,
    sounds: CheckMenuItem,
    login: CheckMenuItem,
}

fn check_group(menu: &Submenu, prefix: &str, items: &[(&str, &str)]) -> Vec<(String, CheckMenuItem)> {
    items
        .iter()
        .map(|(key, label)| {
            let item = CheckMenuItem::with_id(format!("{prefix}:{key}"), *label, true, false, None);
            menu.append(&item).unwrap();
            (key.to_string(), item)
        })
        .collect()
}

fn build_ui() -> Ui {
    let menu = Menu::new();
    let status = MenuItem::new("Starting…", false, None);
    let toggle = MenuItem::with_id("toggle", "Stop", true, None);

    let model_menu = Submenu::new("Model", true);
    let models = check_group(&model_menu, "model", MODELS);
    let lang_menu = Submenu::new("Language", true);
    let languages = check_group(&lang_menu, "lang", LANGUAGES);
    let hotkey_menu = Submenu::new("Push-to-Talk Key", true);
    let hotkeys = check_group(&hotkey_menu, "hotkey", HOTKEYS);

    let privacy_menu = Submenu::new("Privacy Settings", true);
    privacy_menu
        .append_items(&[
            &MenuItem::with_id("privacy:Privacy_Accessibility", "Accessibility…", true, None),
            &MenuItem::with_id("privacy:Privacy_ListenEvent", "Input Monitoring…", true, None),
            &MenuItem::with_id("privacy:Privacy_Microphone", "Microphone…", true, None),
        ])
        .unwrap();

    let sounds = CheckMenuItem::with_id("sounds", "Sounds", true, false, None);
    let login = CheckMenuItem::with_id("login", "Start at Login", true, false, None);

    menu.append_items(&[
        &status,
        &PredefinedMenuItem::separator(),
        &toggle,
        &MenuItem::with_id("restart", "Restart", true, None),
        &PredefinedMenuItem::separator(),
        &model_menu,
        &lang_menu,
        &hotkey_menu,
        &MenuItem::with_id("vocabulary", "Vocabulary…", true, None),
        &sounds,
        &login,
        &PredefinedMenuItem::separator(),
        &privacy_menu,
        &MenuItem::with_id("config", "Open Config File", true, None),
        &MenuItem::with_id("log", "Open Log", true, None),
        &PredefinedMenuItem::separator(),
        &MenuItem::with_id("quit", "Quit Dictate", true, None),
    ])
    .unwrap();

    let tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip("Dictate")
        .with_icon_templated(glyph_icon(Glyph::Busy))
        .build()
        .expect("failed to create the menu bar icon");

    Ui { tray, status, toggle, models, languages, hotkeys, sounds, login }
}

fn glyph_icon(g: Glyph) -> Icon {
    Icon::from_rgba_with_scale(icon::render(g), icon::SIZE, icon::SIZE, icon::SCALE).unwrap()
}

impl Ui {
    fn update(&self, app: &App) {
        let cfg = &app.cfg;
        for (key, item) in &self.models {
            item.set_checked(*key == cfg.model);
        }
        for (key, item) in &self.languages {
            item.set_checked(*key == cfg.language);
        }
        for (key, item) in &self.hotkeys {
            item.set_checked(*key == cfg.hotkey);
        }
        self.sounds.set_checked(cfg.sounds);

        let state = app.state();
        let (glyph, text) = match state {
            "loading" => (
                Glyph::Busy,
                match app.download_pct {
                    Some(p) if p < 100 => format!("Downloading model… {p}%"),
                    _ => "Loading model…".to_string(),
                },
            ),
            "idle" => (Glyph::Idle, format!("Ready — hold {} to talk", cfg.hotkey_label())),
            "recording" => (Glyph::Recording, "Recording…".into()),
            "transcribing" => (Glyph::Busy, "Transcribing…".into()),
            "needs-permission" => (Glyph::Off, "⚠ Allow Dictate in Accessibility & Input Monitoring".into()),
            "crashed" => (Glyph::Off, format!("⚠ {}", app.load_error.as_deref().unwrap_or("error"))),
            _ => (Glyph::Off, "Stopped".into()),
        };
        let text = match &app.error {
            Some(e) if state == "idle" => format!("⚠ {e}"),
            _ => text,
        };
        let _ = if icon::is_template(glyph) {
            self.tray.set_icon_templated(Some(glyph_icon(glyph)))
        } else {
            self.tray.set_icon(Some(glyph_icon(glyph)))
        };
        let _ = self.tray.set_tooltip(Some(format!("Dictate — {text}")));
        self.status.set_text(text.replace('&', "&&")); // a single & marks a mnemonic in menus
        self.toggle.set_text(if app.running { "Stop" } else { "Start" });
        write_state(state);
    }
}

fn ask_vocabulary(current: &str, proxy: EventLoopProxy<Ev>) {
    let current = current.replace('\\', "\\\\").replace('"', "\\\"");
    thread::spawn(move || {
        let script = format!(
            "display dialog \"Words Whisper should expect (names, jargon), comma separated:\" \
             default answer \"{current}\" with title \"Dictate\" buttons {{\"Cancel\", \"Save\"}} default button \"Save\"\n\
             text returned of result"
        );
        if let Ok(out) = Command::new("osascript").args(["-e", &script]).output() {
            if out.status.success() {
                let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
                let _ = proxy.send_event(Ev::Vocabulary(text));
            }
        }
    });
}

fn open(args: &[&str]) {
    let _ = Command::new("open").args(args).spawn();
}

// ---------- main ----------

fn main() {
    let _ = fs::create_dir_all(support_dir());
    if let Some(pid) = app_pid() {
        if pid != std::process::id() as i32 {
            eprintln!("Dictate is already running (pid {pid})");
            return;
        }
    }
    let _ = fs::write(pid_path(), std::process::id().to_string());
    let _ = fs::create_dir_all(log_path().parent().unwrap());
    let log: Log = Arc::new(Mutex::new(
        OpenOptions::new().create(true).append(true).open(log_path()).expect("cannot open log"),
    ));

    let mut event_loop = EventLoopBuilder::<Ev>::with_user_event().build();
    event_loop.set_activation_policy(ActivationPolicy::Accessory); // no Dock icon
    let proxy = event_loop.create_proxy();

    {
        let proxy = proxy.clone();
        MenuEvent::set_event_handler(Some(Arc::new(move |e: MenuEvent| {
            let _ = proxy.send_event(Ev::Menu(e.id.0));
        })));
    }
    {
        let proxy = proxy.clone();
        let mut signals = signal_hook::iterator::Signals::new([libc::SIGTERM, libc::SIGINT, libc::SIGHUP]).unwrap();
        thread::spawn(move || {
            if signals.forever().next().is_some() {
                let _ = proxy.send_event(Ev::Quit);
            }
        });
    }
    {
        let proxy = proxy.clone();
        thread::spawn(move || {
            while proxy.send_event(Ev::Tick).is_ok() {
                thread::sleep(Duration::from_secs(2));
            }
        });
    }

    let mut app = App {
        cfg: Config::load(),
        worker: spawn_worker(proxy.clone(), log.clone()),
        log,
        proxy: proxy.clone(),
        hotkey: None,
        recording: None,
        running: false,
        load_id: 0,
        loading: false,
        download_pct: None,
        load_error: None,
        transcribing: false,
        error: None,
    };
    let mut ui: Option<Ui> = None;
    let mut last_state = "";

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::NewEvents(StartCause::Init) => {
                let u = build_ui();
                u.login.set_checked(login_item_enabled());
                ui = Some(u);
                perms::request_missing();
                app.start();
            }
            Event::UserEvent(ev) => match ev {
                Ev::Key(down) => app.key(down),
                Ev::Progress(id, pct) if id == app.load_id => app.download_pct = Some(pct),
                Ev::Progress(..) => return,
                Ev::Loaded(id, result) if id == app.load_id => {
                    app.loading = false;
                    if let Err(e) = result {
                        logln(&app.log, &format!("error: {e}"));
                        app.load_error = Some(e);
                    }
                }
                Ev::Loaded(..) => return,
                Ev::Transcribed(result) => {
                    app.transcribing = false;
                    if let Err(e) = result {
                        logln(&app.log, &format!("error: {e}"));
                        app.error = Some(e);
                    }
                }
                Ev::Vocabulary(v) => {
                    app.cfg.vocabulary = v;
                    let _ = app.cfg.save();
                }
                Ev::LoginChanged => {
                    if let Some(u) = &ui {
                        u.login.set_checked(login_item_enabled());
                    }
                }
                Ev::Tick => {
                    // Pick up permissions granted while we're running.
                    if app.running && app.hotkey.is_none() && perms::input_monitoring() {
                        app.ensure_hotkey();
                    }
                    if app.state() == last_state {
                        return; // nothing to redraw
                    }
                }
                Ev::Quit => {
                    app.hotkey = None;
                    let _ = fs::remove_file(pid_path());
                    write_state("stopped");
                    *control_flow = ControlFlow::Exit;
                    return;
                }
                Ev::Menu(id) => {
                    let (group, key) = id.split_once(':').unwrap_or((id.as_str(), ""));
                    match group {
                        "toggle" if app.running => app.stop(),
                        "toggle" => app.start(),
                        "restart" => {
                            app.cfg = Config::load(); // pick up hand edits
                            app.start();
                        }
                        "model" => {
                            app.cfg.model = key.into();
                            app.start();
                        }
                        "lang" => app.cfg.language = key.into(),
                        "hotkey" => {
                            app.cfg.hotkey = key.into();
                            app.ensure_hotkey();
                        }
                        "sounds" => app.cfg.sounds = !app.cfg.sounds,
                        "vocabulary" => ask_vocabulary(&app.cfg.vocabulary, proxy.clone()),
                        "login" => {
                            let on = !login_item_enabled();
                            let proxy = proxy.clone();
                            thread::spawn(move || {
                                let _ = set_login_item(on);
                                let _ = proxy.send_event(Ev::LoginChanged);
                            });
                        }
                        "privacy" => open(&[&format!("x-apple.systempreferences:com.apple.preference.security?{key}")]),
                        "config" => open(&["-t", &config_path().to_string_lossy()]),
                        "log" => open(&["-a", "Console", &log_path().to_string_lossy()]),
                        "quit" => {
                            let _ = proxy.send_event(Ev::Quit);
                        }
                        _ => {}
                    }
                    let _ = app.cfg.save();
                }
            },
            _ => return,
        }
        if let Some(u) = &ui {
            u.update(&app);
            last_state = app.state();
        }
    });
}
