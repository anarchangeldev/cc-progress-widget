//! `dl tray`: a tray icon on Windows, a menu bar item on macOS. It reads the
//! same status files as everything else and shows the running tasks in its
//! icon, tooltip and menu, with a system notification when one ends.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use tao::event::{Event, StartCause};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

use crate::status::{self, Status};
use crate::{dur, human};

const STALE_MS: u64 = 30_000;
const RECENT_MS: u64 = 30 * 60_000;
const FLASH_MS: u64 = 30_000;

pub fn cmd_tray(args: &[String]) -> i32 {
    let has = |f: &str| args.iter().any(|a| a == f);
    if has("--help") || has("-h") {
        println!("dl tray               start the tray icon (Windows) / menu bar item (macOS) in the background");
        println!("dl tray --stop        stop it");
        println!("dl tray --autostart   also start it at login (--no-autostart undoes it)");
        println!("dl tray --foreground  run in this process (used by the above)");
        println!("        --no-notify   no system notification when a task ends");
        return 0;
    }
    if has("--stop") {
        return if stop_running() { println!("tray stopped"); 0 } else { println!("tray is not running"); 0 };
    }
    if has("--autostart") {
        return match set_autostart(true) {
            Ok(m) => {
                println!("{m}");
                if running_pid().is_none() {
                    spawn_background(has("--no-notify"))
                } else {
                    0
                }
            }
            Err(e) => {
                eprintln!("dl tray: {e}");
                1
            }
        };
    }
    if has("--no-autostart") {
        return match set_autostart(false) {
            Ok(m) => {
                println!("{m}");
                0
            }
            Err(e) => {
                eprintln!("dl tray: {e}");
                1
            }
        };
    }
    if let Some(pid) = running_pid() {
        println!("tray is already running (pid {pid})");
        return 0;
    }
    if has("--foreground") {
        run(!has("--no-notify"));
        0
    } else {
        spawn_background(has("--no-notify"))
    }
}

// ---------- process handling ----------

fn pid_file() -> PathBuf {
    status::state_dir().join("tray.pid")
}

fn running_pid() -> Option<u32> {
    use sysinfo::{Pid, ProcessesToUpdate, System};
    let pid: u32 = std::fs::read_to_string(pid_file()).ok()?.trim().parse().ok()?;
    if pid == std::process::id() {
        return None;
    }
    let mut sys = System::new().ok()?;
    sys.refresh_processes(ProcessesToUpdate::Some(&[Pid::from_u32(pid)]), true);
    let p = sys.process(Pid::from_u32(pid))?;
    p.name().to_string_lossy().to_ascii_lowercase().starts_with("dl").then_some(pid)
}

fn stop_running() -> bool {
    use sysinfo::{Pid, ProcessesToUpdate, System};
    let Some(pid) = running_pid() else { return false };
    let Ok(mut sys) = System::new() else { return false };
    sys.refresh_processes(ProcessesToUpdate::Some(&[Pid::from_u32(pid)]), true);
    let ok = sys.process(Pid::from_u32(pid)).map(|p| p.kill()).unwrap_or(false);
    let _ = std::fs::remove_file(pid_file());
    ok
}

fn spawn_background(no_notify: bool) -> i32 {
    let exe = match std::env::current_exe() {
        Ok(e) => e,
        Err(e) => {
            eprintln!("dl tray: {e}");
            return 1;
        }
    };
    let mut cmd = std::process::Command::new(exe);
    cmd.args(["tray", "--foreground"]);
    if no_notify {
        cmd.arg("--no-notify");
    }
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    match cmd.spawn() {
        Ok(c) => {
            println!("tray started (pid {})", c.id());
            0
        }
        Err(e) => {
            eprintln!("dl tray: cannot start: {e}");
            1
        }
    }
}

// ---------- autostart ----------

/// A console tool started from the tray: on Windows with no console window,
/// since the tray itself has none and each call would flash one.
#[cfg(windows)]
fn console_cmd(prog: &str) -> std::process::Command {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut c = std::process::Command::new(prog);
    c.creation_flags(CREATE_NO_WINDOW);
    c
}

#[cfg(windows)]
fn set_autostart(on: bool) -> Result<String, String> {
    let key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let out = if on {
        let value = format!("\"{}\" tray", exe.display());
        console_cmd("reg")
            .args(["add", key, "/v", "dl-tray", "/t", "REG_SZ", "/d", &value, "/f"])
            .output()
    } else {
        console_cmd("reg").args(["delete", key, "/v", "dl-tray", "/f"]).output()
    }
    .map_err(|e| e.to_string())?;
    if out.status.success() || !on {
        Ok(if on { "tray starts at login (HKCU Run: dl-tray)".into() } else { "tray no longer starts at login".into() })
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

#[cfg(target_os = "macos")]
fn launch_agent() -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    home.join("Library/LaunchAgents/com.github.anarchangeldev.dl-tray.plist")
}

#[cfg(target_os = "macos")]
fn set_autostart(on: bool) -> Result<String, String> {
    let path = launch_agent();
    if !on {
        let _ = std::fs::remove_file(&path);
        return Ok("tray no longer starts at login".into());
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>com.github.anarchangeldev.dl-tray</string>
  <key>ProgramArguments</key>
  <array><string>{}</string><string>tray</string><string>--foreground</string></array>
  <key>RunAtLoad</key><true/>
  <key>ProcessType</key><string>Interactive</string>
</dict>
</plist>
"#,
        exe.display()
    );
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
    }
    std::fs::write(&path, plist).map_err(|e| e.to_string())?;
    Ok(format!("tray starts at login ({})", path.display()))
}

fn autostart_on() -> bool {
    #[cfg(windows)]
    {
        console_cmd("reg")
            .args(["query", r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run", "/v", "dl-tray"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }
    #[cfg(target_os = "macos")]
    {
        launch_agent().exists()
    }
}

// ---------- the icon ----------

#[derive(Clone, Copy, PartialEq)]
enum Look {
    Idle,
    Running(Option<f64>, u32),
    Done,
    Failed,
}

const SIZE: u32 = 32;

fn mix(px: &mut [u8], c: [u8; 4], cover: f32) {
    if cover <= 0.0 {
        return;
    }
    let a = (c[3] as f32 / 255.0) * cover.min(1.0);
    let ba = px[3] as f32 / 255.0;
    let out_a = a + ba * (1.0 - a);
    for i in 0..3 {
        let v = (c[i] as f32 * a + px[i] as f32 * ba * (1.0 - a)) / out_a.max(1e-6);
        px[i] = v.round().clamp(0.0, 255.0) as u8;
    }
    px[3] = (out_a * 255.0).round() as u8;
}

/// Draws the icon with 4x4 supersampling.
fn draw(look: Look) -> Icon {
    let blue = [0x4C, 0x8E, 0xF0, 0xFF];
    let track = [0x80, 0x84, 0x90, 0x70];
    let green = [0x2E, 0xA0, 0x43, 0xFF];
    let red = [0xD9, 0x3F, 0x3A, 0xFF];
    let white = [0xFF, 0xFF, 0xFF, 0xFF];
    let gray = [0x8A, 0x8E, 0x99, 0xFF];
    let mut buf = vec![0u8; (SIZE * SIZE * 4) as usize];
    let c = SIZE as f32 / 2.0;
    let ss = 4;
    for y in 0..SIZE {
        for x in 0..SIZE {
            // coverage of each layer
            let (mut ring_bg, mut ring_fg, mut disc, mut mark) = (0f32, 0f32, 0f32, 0f32);
            for sy in 0..ss {
                for sx in 0..ss {
                    let fx = x as f32 + (sx as f32 + 0.5) / ss as f32;
                    let fy = y as f32 + (sy as f32 + 0.5) / ss as f32;
                    let dx = fx - c;
                    let dy = fy - c;
                    let r = (dx * dx + dy * dy).sqrt();
                    let w = 1.0 / (ss * ss) as f32;
                    match look {
                        Look::Idle | Look::Running(..) => {
                            if (11.0..=15.0).contains(&r) {
                                // angle from 12 o'clock, clockwise, 0..1
                                let ang = (dx.atan2(-dy) / std::f32::consts::TAU).rem_euclid(1.0);
                                let on = match look {
                                    Look::Running(Some(p), _) => ang <= (p as f32 / 100.0),
                                    Look::Running(None, tick) => {
                                        let start = (tick % 12) as f32 / 12.0;
                                        (ang - start).rem_euclid(1.0) < 0.28
                                    }
                                    _ => false,
                                };
                                if on { ring_fg += w } else { ring_bg += w }
                            }
                            // down arrow: stem and head
                            let stem = dx.abs() <= 1.6 && (-7.0..=1.5).contains(&dy);
                            let head = dy >= 0.0 && dy <= 6.0 && dx.abs() <= (6.0 - dy) * 0.95;
                            if stem || head {
                                mark += w;
                            }
                        }
                        Look::Done | Look::Failed => {
                            if r <= 14.5 {
                                disc += w;
                            }
                            let m = if look == Look::Done {
                                // check mark: two strokes
                                let d1 = seg_dist(fx, fy, 9.0, 16.5, 14.0, 21.5);
                                let d2 = seg_dist(fx, fy, 14.0, 21.5, 23.0, 11.5);
                                d1.min(d2) <= 1.9
                            } else {
                                let d1 = seg_dist(fx, fy, 11.0, 11.0, 21.0, 21.0);
                                let d2 = seg_dist(fx, fy, 21.0, 11.0, 11.0, 21.0);
                                d1.min(d2) <= 1.9
                            };
                            if m {
                                mark += w;
                            }
                        }
                    }
                }
            }
            let i = ((y * SIZE + x) * 4) as usize;
            let px = &mut buf[i..i + 4];
            match look {
                Look::Idle => {
                    mix(px, track, ring_bg);
                    mix(px, gray, mark);
                }
                Look::Running(..) => {
                    mix(px, track, ring_bg);
                    mix(px, blue, ring_fg);
                    mix(px, blue, mark);
                }
                Look::Done => {
                    mix(px, green, disc);
                    mix(px, white, mark);
                }
                Look::Failed => {
                    mix(px, red, disc);
                    mix(px, white, mark);
                }
            }
        }
    }
    Icon::from_rgba(buf, SIZE, SIZE).expect("icon")
}

fn seg_dist(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let (vx, vy) = (bx - ax, by - ay);
    let t = (((px - ax) * vx + (py - ay) * vy) / (vx * vx + vy * vy)).clamp(0.0, 1.0);
    let (qx, qy) = (ax + t * vx - px, ay + t * vy - py);
    (qx * qx + qy * qy).sqrt()
}

// ---------- text ----------

fn short(s: &str, n: usize) -> String {
    if s.chars().count() > n {
        format!("{}…", s.chars().take(n - 1).collect::<String>())
    } else {
        s.to_string()
    }
}

fn figures(t: &Status) -> String {
    let mut p = vec![];
    let quiet = t.progress_ms.map(|m| t.updated_ms.saturating_sub(m)).unwrap_or(0);
    if t.state == "running" && quiet > 20_000 && t.source != "none" {
        return format!("stalled · no data for {}", dur(quiet as f64 / 1000.0));
    }
    if let Some(pc) = t.percent {
        p.push(format!("{:.0}%", pc.floor()));
    }
    match (t.bytes_done, t.bytes_total) {
        (Some(d), Some(tot)) => p.push(format!("{} of {}", human(d as f64), human(tot as f64))),
        (Some(d), None) if t.source == "estimate" => p.push(format!("≈ {}", human(d as f64))),
        (Some(d), None) => p.push(human(d as f64)),
        _ => {}
    }
    if let Some(s) = t.speed_bps {
        p.push(format!("{}/s", human(s)));
    }
    if let Some(e) = t.eta_s {
        p.push(format!("{} left", dur(e)));
    }
    p.join(" · ")
}

fn ago(ms: u64) -> String {
    let s = ms / 1000;
    if s < 45 {
        "just now".into()
    } else if s < 3600 {
        format!("{} min ago", (s + 30) / 60)
    } else {
        format!("{} h ago", s / 3600)
    }
}

fn failure(t: &Status) -> String {
    match t.exit_code {
        Some(130) | Some(-1073741510) => "interrupted".into(),
        _ => match &t.error {
            Some(e) if !e.starts_with("exit code ") => e.clone(),
            _ => t.exit_code.map(|c| format!("exit code {c}")).unwrap_or_else(|| "failed".into()),
        },
    }
}

fn kind_icon(t: &Status) -> &'static str {
    if t.kind == "download" { "⬇" } else { "▶" }
}

// ---------- the loop ----------

struct Ui {
    tray: TrayIcon,
    /// structure of the menu now: one id per item, in order
    shape: Vec<String>,
    items: HashMap<String, MenuItem>,
    autostart: Option<CheckMenuItem>,
    /// menu item id -> file to reveal
    reveal: HashMap<String, PathBuf>,
    look: Option<Look>,
}

struct Model {
    seen: HashMap<String, String>,
    first: bool,
    last_end: Option<(u64, bool)>,
    notify: bool,
    tick: u32,
    last_orphans: Instant,
}

pub fn run(notify: bool) {
    let _ = std::fs::create_dir_all(status::state_dir());
    let _ = std::fs::write(pid_file(), std::process::id().to_string());

    #[allow(unused_mut)]
    let mut event_loop = EventLoopBuilder::new().build();
    #[cfg(target_os = "macos")]
    {
        use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS};
        event_loop.set_activation_policy(ActivationPolicy::Accessory);
    }

    let mut ui: Option<Ui> = None;
    let mut model = Model {
        seen: HashMap::new(),
        first: true,
        last_end: None,
        notify,
        tick: 0,
        last_orphans: Instant::now() - Duration::from_secs(3600),
    };
    let mut next_scan = Instant::now();

    event_loop.run(move |event, _, flow| {
        *flow = ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(250));
        if let Event::NewEvents(StartCause::Init) = event {
            // macOS wants the icon made once the loop runs
            let tray = TrayIconBuilder::new()
                .with_icon(draw(Look::Idle))
                .with_tooltip("dl: nothing running")
                .with_menu(Box::new(Menu::new()))
                .build()
                .expect("tray icon");
            ui = Some(Ui {
                tray,
                shape: vec![],
                items: HashMap::new(),
                autostart: None,
                reveal: HashMap::new(),
                look: None,
            });
        }
        let Some(u) = ui.as_mut() else { return };

        while let Ok(ev) = MenuEvent::receiver().try_recv() {
            let id = ev.id().0.clone();
            match id.as_str() {
                "quit" => {
                    let _ = std::fs::remove_file(pid_file());
                    *flow = ControlFlow::Exit;
                    return;
                }
                "folder" => open_path(&status::tasks_dir()),
                "clear" => {
                    for (p, s) in status::read_all() {
                        if s.state != "running" {
                            let _ = std::fs::remove_file(p);
                        }
                    }
                    next_scan = Instant::now();
                }
                "autostart" => {
                    let want = !autostart_on();
                    let _ = set_autostart(want);
                    if let Some(c) = &u.autostart {
                        c.set_checked(autostart_on());
                    }
                }
                other => {
                    if let Some(p) = u.reveal.get(other) {
                        reveal(p);
                    }
                }
            }
        }

        if Instant::now() >= next_scan {
            next_scan = Instant::now() + Duration::from_secs(1);
            scan(u, &mut model);
        }
    });
}

fn scan(u: &mut Ui, m: &mut Model) {
    m.tick = m.tick.wrapping_add(1);
    if m.last_orphans.elapsed() > Duration::from_secs(30) {
        status::mark_orphans();
        m.last_orphans = Instant::now();
    }
    let now = status::now_ms();
    let all: Vec<Status> = status::read_all().into_iter().map(|(_, s)| s).collect();

    // notifications on running -> done / failed
    for t in &all {
        let before = m.seen.get(&t.id).cloned();
        if !m.first && t.state != "running" && before.as_deref().map(|b| b == "running").unwrap_or(true) && now.saturating_sub(t.updated_ms) < 60_000 {
            let ok = t.state == "done";
            m.last_end = Some((now, ok));
            if m.notify {
                let (title, body) = if ok {
                    let size = t.bytes_total.or(t.bytes_done).filter(|b| *b > 0).map(|b| format!("{} · ", human(b as f64))).unwrap_or_default();
                    (format!("✓ {} finished", short(&t.label, 40)), format!("{size}took {}", dur((t.updated_ms - t.started_ms) as f64 / 1000.0)))
                } else {
                    (format!("✕ {} failed", short(&t.label, 40)), failure(t))
                };
                notify(&title, &body);
            }
        }
        m.seen.insert(t.id.clone(), t.state.clone());
    }
    m.first = false;

    let mut running: Vec<&Status> = all
        .iter()
        .filter(|t| t.state == "running" && now.saturating_sub(t.updated_ms) < STALE_MS)
        .collect();
    running.sort_by_key(|t| t.started_ms);
    let mut recent: Vec<&Status> = all
        .iter()
        .filter(|t| t.state != "running" && now.saturating_sub(t.updated_ms) < RECENT_MS)
        .collect();
    recent.sort_by(|a, b| b.updated_ms.cmp(&a.updated_ms));
    recent.truncate(6);

    // icon
    let look = if let Some(t) = running.last() {
        let pct = if running.len() == 1 {
            t.percent
        } else {
            // several: the slowest known one leads
            running.iter().filter_map(|t| t.percent).fold(None, |a: Option<f64>, p| Some(a.map_or(p, |a| a.min(p))))
        };
        Look::Running(pct.map(|p| (p / 2.5).floor() * 2.5), if pct.is_none() { m.tick } else { 0 })
    } else {
        match m.last_end {
            Some((at, ok)) if now.saturating_sub(at) < FLASH_MS => {
                if ok { Look::Done } else { Look::Failed }
            }
            _ => Look::Idle,
        }
    };
    if u.look != Some(look) {
        let _ = u.tray.set_icon(Some(draw(look)));
        u.look = Some(look);
    }
    #[cfg(target_os = "macos")]
    {
        let title = running.last().and_then(|t| t.percent).map(|p| format!("{:.0}%", p.floor()));
        u.tray.set_title(title.as_deref());
    }

    // tooltip
    let tip = match running.len() {
        0 => "dl: nothing running".to_string(),
        1 => {
            let t = running[0];
            format!("{} {}\n{}", kind_icon(t), short(&t.label, 40), figures(t))
        }
        n => {
            let t = running.last().unwrap();
            format!("{n} running\n{} {} {}", kind_icon(t), short(&t.label, 30), t.percent.map(|p| format!("{:.0}%", p.floor())).unwrap_or_default())
        }
    };
    let _ = u.tray.set_tooltip(Some(short(&tip, 120)));

    // menu: (id, text, enabled, reveal path)
    let mut rows: Vec<(String, String, bool, Option<PathBuf>)> = vec![];
    let total: f64 = running.iter().filter_map(|t| t.speed_bps).sum();
    rows.push((
        "head".into(),
        if running.is_empty() {
            "Nothing running".into()
        } else if total > 0.0 {
            format!("{} running · {}/s", running.len(), human(total))
        } else {
            format!("{} running", running.len())
        },
        false,
        None,
    ));
    for t in &running {
        let path = t.output_path.as_ref().map(PathBuf::from);
        rows.push((format!("t:{}", t.id), format!("{} {}    {}", kind_icon(t), short(&t.label, 36), figures(t)), path.is_some(), path));
    }
    if !recent.is_empty() {
        rows.push(("sep1".into(), String::new(), false, None));
        rows.push(("recent".into(), "Recent".into(), false, None));
        for t in &recent {
            let path = t.output_path.as_ref().map(PathBuf::from).filter(|p| p.exists());
            let text = if t.state == "done" {
                let size = t.bytes_total.or(t.bytes_done).filter(|b| *b > 0).map(|b| format!("{} · ", human(b as f64))).unwrap_or_default();
                format!("✓ {}    {}{}", short(&t.label, 36), size, ago(now - t.updated_ms))
            } else {
                format!("✕ {}    {} · {}", short(&t.label, 36), failure(t), ago(now - t.updated_ms))
            };
            rows.push((format!("t:{}", t.id), text, path.is_some(), path));
        }
    }
    let shape: Vec<String> = rows.iter().map(|r| format!("{}:{}", r.0, r.2)).collect();
    if shape == u.shape {
        for (id, text, _, _) in &rows {
            if let Some(it) = u.items.get(id) {
                if it.text() != *text {
                    it.set_text(text);
                }
            }
        }
        return;
    }
    let menu = Menu::new();
    u.items.clear();
    u.reveal.clear();
    for (id, text, enabled, path) in rows {
        if id.starts_with("sep") {
            let _ = menu.append(&PredefinedMenuItem::separator());
            continue;
        }
        let it = MenuItem::with_id(id.clone(), &text, enabled, None);
        let _ = menu.append(&it);
        if let Some(p) = path {
            u.reveal.insert(id.clone(), p);
        }
        u.items.insert(id, it);
    }
    let _ = menu.append(&PredefinedMenuItem::separator());
    let _ = menu.append(&MenuItem::with_id("folder", "Open status folder", true, None));
    let _ = menu.append(&MenuItem::with_id("clear", "Clear finished", true, None));
    let auto = CheckMenuItem::with_id("autostart", "Start at login", true, autostart_on(), None);
    let _ = menu.append(&auto);
    let _ = menu.append(&PredefinedMenuItem::separator());
    let _ = menu.append(&MenuItem::with_id("quit", "Quit tray", true, None));
    u.autostart = Some(auto);
    u.tray.set_menu(Some(Box::new(menu)));
    u.shape = shape;
}

fn notify(title: &str, body: &str) {
    let _ = notify_rust::Notification::new().summary(title).body(body).appname("dl").show();
}

fn open_path(p: &Path) {
    #[cfg(windows)]
    let _ = std::process::Command::new("explorer").arg(p).spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(p).spawn();
}

fn reveal(p: &Path) {
    if !p.exists() {
        if let Some(parent) = p.parent() {
            open_path(parent);
        }
        return;
    }
    #[cfg(windows)]
    let _ = std::process::Command::new("explorer").arg(format!("/select,{}", p.display())).spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg("-R").arg(p).spawn();
}
