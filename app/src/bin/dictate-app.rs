//! Dictate.app — menu bar app that runs and controls the Whisper dictation service.
//!
//! It runs `service/dictate.py` (via uv) as a child process so macOS attributes the
//! Microphone / Accessibility / Input Monitoring permissions to Dictate.app, reads the
//! service's `@state` lines to update the icon, and writes everything to the log.

use dictate::{icon::Glyph, *};
use std::{
    env,
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, Write},
    os::unix::process::CommandExt,
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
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
    /// A `@kind value` line from the service, tagged with the run it came from.
    Service(u64, String, String),
    Exited(u64),
    Vocabulary(String),
    LoginChanged,
    /// Periodic check, used to notice newly granted permissions.
    Tick,
    Quit,
}

// ---------- the Python service ----------

fn service_dir() -> PathBuf {
    if let Ok(dir) = env::var("DICTATE_SERVICE_DIR") {
        return dir.into();
    }
    // Inside the bundle: Contents/MacOS/Dictate → Contents/Resources/service
    let exe = env::current_exe().unwrap_or_default();
    let bundled = exe.parent().and_then(|p| p.parent()).map(|c| c.join("Resources/service"));
    match bundled {
        Some(p) if p.join("dictate.py").exists() => p,
        // `cargo run` during development
        _ => PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../service")),
    }
}

fn find_uv() -> Option<PathBuf> {
    let h = home();
    let mut candidates = vec![
        h.join(".local/bin/uv"),
        h.join(".cargo/bin/uv"),
        "/opt/homebrew/bin/uv".into(),
        "/usr/local/bin/uv".into(),
    ];
    if let Ok(path) = env::var("PATH") {
        candidates.extend(env::split_paths(&path).map(|d| d.join("uv")));
    }
    candidates.into_iter().find(|p| p.is_file())
}

struct Service {
    child: Option<Child>,
    run_id: u64,
    stopping: bool,
}

impl Service {
    fn start(&mut self, cfg: &Config, log: &Arc<Mutex<File>>, proxy: &EventLoopProxy<Ev>) -> Result<(), String> {
        let uv = find_uv().ok_or("uv not found: install it from https://docs.astral.sh/uv/")?;
        let dir = service_dir();
        self.run_id += 1;
        self.stopping = false;
        let run_id = self.run_id;
        let mut child = Command::new(uv)
            .args(["run", "--frozen", "--quiet", "--project"])
            .arg(&dir)
            .args(["python", "-u"])
            .arg(dir.join("dictate.py"))
            .args(cfg.service_args())
            .args(["--parent-pid", &std::process::id().to_string()])
            .env("UV_PROJECT_ENVIRONMENT", venv_dir())
            .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin:/opt/homebrew/bin:/usr/local/bin")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0) // own group, so stop() also reaches uv's child
            .spawn()
            .map_err(|e| format!("failed to start the service: {e}"))?;

        logln(log, &format!("--- starting service: {}", cfg.service_args().join(" ")));
        logln(
            log,
            &format!("permissions: accessibility={} input-monitoring={}", perms::accessibility(), perms::input_monitoring()),
        );
        let out = child.stdout.take().unwrap();
        let err = child.stderr.take().unwrap();
        for (stream, is_stdout) in [(Box::new(out) as Box<dyn std::io::Read + Send>, true), (Box::new(err), false)] {
            let (log, proxy) = (log.clone(), proxy.clone());
            thread::spawn(move || {
                for line in BufReader::new(stream).lines().map_while(Result::ok) {
                    if let Some(rest) = line.strip_prefix('@') {
                        let (kind, value) = rest.split_once(' ').unwrap_or((rest, ""));
                        let _ = proxy.send_event(Ev::Service(run_id, kind.into(), value.into()));
                        if kind == "state" {
                            continue; // keep the log readable
                        }
                    }
                    logln(&log, &line);
                }
                if is_stdout {
                    let _ = proxy.send_event(Ev::Exited(run_id));
                }
            });
        }
        self.child = Some(child);
        Ok(())
    }

    fn stop(&mut self) {
        let Some(mut child) = self.child.take() else { return };
        self.stopping = true;
        let pgid = child.id() as i32;
        unsafe { libc::kill(-pgid, libc::SIGTERM) };
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if let Ok(Some(_)) = child.try_wait() {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        unsafe { libc::kill(-pgid, libc::SIGKILL) };
        let _ = child.wait();
    }

    fn running(&self) -> bool {
        self.child.is_some()
    }
}

fn logln(log: &Arc<Mutex<File>>, line: &str) {
    if let Ok(mut f) = log.lock() {
        let _ = writeln!(f, "{line}");
    }
}

// ---------- macOS permissions ----------

mod perms {
    use std::ffi::c_void;

    #[link(name = "ApplicationServices", kind = "framework")]
    unsafe extern "C" {
        fn AXIsProcessTrusted() -> bool;
        fn AXIsProcessTrustedWithOptions(options: *const c_void) -> bool;
        static kAXTrustedCheckOptionPrompt: *const c_void;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFBooleanTrue: *const c_void;
        static kCFTypeDictionaryKeyCallBacks: c_void;
        static kCFTypeDictionaryValueCallBacks: c_void;
        fn CFDictionaryCreate(
            allocator: *const c_void,
            keys: *const *const c_void,
            values: *const *const c_void,
            count: isize,
            key_callbacks: *const c_void,
            value_callbacks: *const c_void,
        ) -> *const c_void;
        fn CFRelease(cf: *const c_void);
    }
    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOHIDCheckAccess(request: u32) -> u32;
        fn IOHIDRequestAccess(request: u32) -> bool;
    }
    const LISTEN_EVENT: u32 = 1; // kIOHIDRequestTypeListenEvent
    const GRANTED: u32 = 0; // kIOHIDAccessTypeGranted

    /// Accessibility: needed to paste (send ⌘V).
    pub fn accessibility() -> bool {
        unsafe { AXIsProcessTrusted() }
    }

    /// Input Monitoring: needed to see the push-to-talk key.
    pub fn input_monitoring() -> bool {
        unsafe { IOHIDCheckAccess(LISTEN_EVENT) == GRANTED }
    }

    /// Ask macOS to show its permission prompts. This adds Dictate to the lists in
    /// System Settings with its current signature, so the user only flips the switches.
    pub fn request_missing() {
        unsafe {
            if !AXIsProcessTrusted() {
                let keys = [kAXTrustedCheckOptionPrompt];
                let values = [kCFBooleanTrue];
                let opts = CFDictionaryCreate(
                    std::ptr::null(),
                    keys.as_ptr(),
                    values.as_ptr(),
                    1,
                    &raw const kCFTypeDictionaryKeyCallBacks,
                    &raw const kCFTypeDictionaryValueCallBacks,
                );
                AXIsProcessTrustedWithOptions(opts);
                CFRelease(opts);
            }
            if IOHIDCheckAccess(LISTEN_EVENT) != GRANTED {
                IOHIDRequestAccess(LISTEN_EVENT);
            }
        }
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
    fn sync_config(&self, cfg: &Config) {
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
    }

    fn show(&self, state: &str, cfg: &Config, error: Option<&str>) {
        let (glyph, text) = match state {
            "loading" => (Glyph::Busy, "Loading model… (first run downloads it)".to_string()),
            "idle" => (Glyph::Idle, format!("Ready — hold {} to talk", cfg.hotkey_label())),
            "recording" => (Glyph::Recording, "Recording…".into()),
            "transcribing" => (Glyph::Busy, "Transcribing…".into()),
            "needs-permission" => (Glyph::Off, "⚠ Allow Dictate in Accessibility && Input Monitoring".into()),
            "crashed" => (Glyph::Off, "⚠ Service stopped unexpectedly — see log".into()),
            _ => (Glyph::Off, "Stopped".into()),
        };
        let text = match error {
            Some(e) if state == "idle" || state == "crashed" => format!("⚠ {e}"),
            _ => text,
        };
        let _ = if icon::is_template(glyph) {
            self.tray.set_icon_templated(Some(glyph_icon(glyph)))
        } else {
            self.tray.set_icon(Some(glyph_icon(glyph)))
        };
        let _ = self.tray.set_tooltip(Some(format!("Dictate — {text}")));
        self.status.set_text(text);
        let running = !matches!(state, "stopped" | "crashed" | "");
        self.toggle.set_text(if running { "Stop" } else { "Start" });
        write_state(if state.is_empty() { "stopped" } else { state });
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
    // Clean up a service left behind by an instance that didn't exit cleanly.
    let _ = Command::new("pkill").args(["-f", "Resources/service/dictate.py"]).status();
    let _ = fs::create_dir_all(log_path().parent().unwrap());
    let log = Arc::new(Mutex::new(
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
            loop {
                thread::sleep(Duration::from_secs(2));
                if proxy.send_event(Ev::Tick).is_err() {
                    break;
                }
            }
        });
    }

    let mut cfg = Config::load();
    let mut service = Service { child: None, run_id: 0, stopping: false };
    let mut ui: Option<Ui> = None;
    let mut state = String::from("loading");
    let mut error: Option<String> = None;

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        let mut restart = false;

        match event {
            Event::NewEvents(StartCause::Init) => {
                let u = build_ui();
                u.sync_config(&cfg);
                u.login.set_checked(login_item_enabled());
                ui = Some(u);
                perms::request_missing();
                restart = true;
            }
            Event::UserEvent(ev) => match ev {
                Ev::Service(id, kind, value) if id == service.run_id => match kind.as_str() {
                    "state" => {
                        if value == "recording" {
                            error = None;
                        }
                        state = value;
                    }
                    "error" => error = Some(value),
                    _ => {}
                },
                Ev::Service(..) => {}
                Ev::Exited(id) if id == service.run_id => {
                    if let Some(mut child) = service.child.take() {
                        let _ = child.wait();
                    }
                    if !service.stopping {
                        state = "crashed".into();
                    }
                }
                Ev::Exited(_) => {}
                Ev::Vocabulary(v) => {
                    cfg.vocabulary = v;
                    restart = true;
                }
                Ev::Tick => {
                    if state != "needs-permission" {
                        return;
                    }
                    if !(perms::accessibility() && perms::input_monitoring()) {
                        return;
                    }
                    logln(&log, "permissions granted, restarting the service");
                    restart = true;
                }
                Ev::LoginChanged => {
                    if let Some(u) = &ui {
                        u.login.set_checked(login_item_enabled());
                    }
                }
                Ev::Quit => {
                    service.stop();
                    let _ = fs::remove_file(pid_path());
                    write_state("stopped");
                    *control_flow = ControlFlow::Exit;
                    return;
                }
                Ev::Menu(id) => {
                    let (group, key) = id.split_once(':').unwrap_or((id.as_str(), ""));
                    match group {
                        "toggle" if service.running() => {
                            service.stop();
                            state = "stopped".into();
                        }
                        "toggle" => restart = true,
                        "restart" => {
                            cfg = Config::load(); // pick up hand edits
                            restart = true;
                        }
                        "model" => {
                            cfg.model = key.into();
                            restart = true;
                        }
                        "lang" => {
                            cfg.language = key.into();
                            restart = true;
                        }
                        "hotkey" => {
                            cfg.hotkey = key.into();
                            restart = true;
                        }
                        "sounds" => {
                            cfg.sounds = !cfg.sounds;
                            restart = true;
                        }
                        "vocabulary" => ask_vocabulary(&cfg.vocabulary, proxy.clone()),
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
                }
            },
            _ => return,
        }

        if restart {
            let _ = cfg.save();
            service.stop();
            error = None;
            state = match service.start(&cfg, &log, &proxy) {
                Ok(()) => "loading".into(),
                Err(e) => {
                    logln(&log, &format!("error: {e}"));
                    error = Some(e);
                    "crashed".into()
                }
            };
        }
        if let Some(u) = &ui {
            u.sync_config(&cfg);
            u.show(&state, &cfg, error.as_deref());
        }
    });
}
