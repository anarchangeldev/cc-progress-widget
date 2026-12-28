//! dl: wrap a download or a long-running command and publish its progress
//! as a JSON status file other programs (the Claude panel, a tray widget,
//! a phone widget) can read. See docs/FORMAT.md.

mod net;
mod parse;
mod status;
#[cfg(any(windows, target_os = "macos"))]
mod tray;

use std::io::{IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use status::Status;

const USAGE: &str = "\
dl - downloads and long commands with visible progress

USAGE:
  dl <url> [-o FILE] [--label TEXT] [DOWNLOAD OPTIONS]
                                            download a file (exact progress)
  dl run [OPTIONS] -- <command> [args...]   run a command and track it
  dl list [--json] [--all]                  show tasks of this device
  dl clean                                  remove finished tasks older than PROGRESS_KEEP_HOURS (24)
  dl dir                                    print the status folder
  dl tray [--autostart|--stop]              tray icon (Windows) / menu bar item (macOS)

DOWNLOAD OPTIONS:
  --limit RATE     cap the speed, e.g. 5MB (per second)
  --stall SECS     fail when no data comes for this long (default 30; 0 = wait forever)
  --retries N      instead of failing, try again N times, resuming where it stopped

RUN OPTIONS:
  --label TEXT     name shown in the panel (default: the command)
  --watch PATH     also measure growth of this folder/file (disk estimate)
  --total SIZE     expected size (e.g. 2.5GB) so an estimate gets percent/ETA
  --no-pty         transparent pipes: stdout/stderr passed byte for byte
                   (use it when a script parses the output)

Status files: <dir>/tasks/<id>.json, written atomically every 0.5 s.
";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match args.first().map(|s| s.as_str()) {
        None | Some("-h") | Some("--help") | Some("help") => {
            print!("{USAGE}");
            0
        }
        Some("-V") | Some("--version") => {
            println!("dl {}", env!("CARGO_PKG_VERSION"));
            0
        }
        Some("run") => cmd_run(&args[1..]),
        Some("list") | Some("ls") => {
            status::mark_orphans();
            cmd_list(&args[1..])
        }
        Some("clean") => {
            let n = status::cleanup(status::keep_duration());
            println!("removed {n} task file(s)");
            0
        }
        Some("tray") => {
            #[cfg(any(windows, target_os = "macos"))]
            {
                tray::cmd_tray(&args[1..])
            }
            #[cfg(not(any(windows, target_os = "macos")))]
            {
                eprintln!("dl tray: only on Windows and macOS");
                1
            }
        }
        Some("dir") => {
            println!("{}", status::state_dir().display());
            0
        }
        Some(_) => cmd_download(&args),
    };
    std::process::exit(code);
}

// ---------- shared tracking ----------

struct Shared {
    st: Status,
    /// Figures read from the command's own output.
    out_fig: parse::Figures,
    out_fig_at: Option<Instant>,
    /// Latest estimates from the background meter.
    est: status::Estimate,
    /// Expected size given by --total.
    total_hint: Option<u64>,
}

type Track = Arc<Mutex<Shared>>;

fn new_status(kind: &str, label: String) -> Status {
    let ms = status::now_ms();
    Status {
        v: status::FORMAT_VERSION,
        id: status::new_id(),
        label,
        kind: kind.into(),
        cwd: std::env::current_dir().ok().map(|p| status::path_str(&p)),
        host: status::host_name(),
        os: status::os_name(),
        pid: std::process::id(),
        started_at: status::iso(ms),
        updated_at: status::iso(ms),
        started_ms: ms,
        updated_ms: ms,
        progress_ms: Some(ms),
        state: "running".into(),
        source: "none".into(),
        ..Default::default()
    }
}

/// Derives speed, percent and ETA, stamps the time and writes the file.
struct Deriver {
    last_bytes: Option<(Instant, u64)>,
    bps: Option<f64>,
    last_pct: Option<(Instant, f64)>,
    pct_rate: Option<f64>,
    moved: (Option<u64>, Option<f64>),
}

impl Deriver {
    fn new() -> Self {
        Deriver { last_bytes: None, bps: None, last_pct: None, pct_rate: None, moved: (None, None) }
    }

    fn tick(&mut self, sh: &mut Shared) {
        let now = Instant::now();
        let st = &mut sh.st;
        let fresh_out = sh.out_fig_at.map(|t| now.duration_since(t) < Duration::from_secs(20)).unwrap_or(false);

        if st.kind == "command" {
            let f = &sh.out_fig;
            if fresh_out && !f.is_empty() && (f.done.is_some() || f.percent.is_some()) {
                st.source = "output".into();
                st.bytes_done = f.done;
                st.bytes_total = f.total;
                st.percent = f.percent;
            } else {
                // nothing usable printed: fall back to the estimates
                let e = &sh.est;
                let done = e.watch_bytes.filter(|b| *b > 0).or(e.net_bytes);
                st.source = if done.is_some() { "estimate".into() } else { "none".into() };
                st.bytes_done = done;
                st.bytes_total = sh.total_hint;
                st.percent = match (done, sh.total_hint) {
                    (Some(d), Some(t)) if t > 0 => Some((d as f64 / t as f64 * 100.0).min(99.9)),
                    _ => None,
                };
            }
            st.estimate = Some(sh.est.clone());
        }

        // speed from byte deltas, smoothed
        if let Some(done) = st.bytes_done {
            match self.last_bytes {
                Some((t, b)) => {
                    let dt = now.duration_since(t).as_secs_f64();
                    if dt >= 0.4 {
                        if done >= b {
                            let inst = (done - b) as f64 / dt;
                            self.bps = Some(match self.bps {
                                Some(r) => r * 0.7 + inst * 0.3,
                                None => inst,
                            });
                        } else {
                            // a new item started (multi-file installers): restart
                            self.bps = None;
                        }
                        self.last_bytes = Some((now, done));
                    }
                }
                None => self.last_bytes = Some((now, done)),
            }
        }
        let out_speed = if st.kind == "command" && st.source == "output" && fresh_out { sh.out_fig.speed } else { None };
        st.speed_bps = out_speed.or(self.bps).or(if st.source == "estimate" { sh.est.net_bps } else { None });

        // percent pace, for ETA when there are no bytes
        if let Some(p) = st.percent {
            match self.last_pct {
                Some((t, lp)) => {
                    let dt = now.duration_since(t).as_secs_f64();
                    if dt >= 1.0 {
                        if p >= lp {
                            let inst = (p - lp) / dt;
                            self.pct_rate = Some(match self.pct_rate {
                                Some(r) => r * 0.7 + inst * 0.3,
                                None => inst,
                            });
                        } else {
                            self.pct_rate = None;
                        }
                        self.last_pct = Some((now, p));
                    }
                }
                None => self.last_pct = Some((now, p)),
            }
        }

        st.eta_s = match (st.bytes_total, st.bytes_done, st.speed_bps) {
            (Some(t), Some(d), Some(s)) if s > 1.0 && t >= d => Some((t - d) as f64 / s),
            _ => match (st.percent, self.pct_rate) {
                (Some(p), Some(r)) if r > 0.0001 => Some((100.0 - p) / r),
                _ => None,
            },
        };

        let ms = status::now_ms();
        if (st.bytes_done, st.percent) != self.moved {
            self.moved = (st.bytes_done, st.percent);
            st.progress_ms = Some(ms);
        }
        // nothing comes in: say so rather than show the last speed
        if st.progress_ms.map(|p| ms.saturating_sub(p) > 5_000).unwrap_or(false) && st.source != "none" {
            st.speed_bps = Some(0.0);
            st.eta_s = None;
        }
        st.updated_ms = ms;
        st.updated_at = status::iso(ms);
        if let Err(e) = status::write(st) {
            eprintln!("dl: cannot write status: {e}");
        }
    }
}

fn finish(track: &Track, code: Option<i32>, error: Option<String>) {
    let mut sh = track.lock().unwrap();
    let ms = status::now_ms();
    let st = &mut sh.st;
    let ok = error.is_none() && code.unwrap_or(0) == 0;
    st.state = if ok { "done".into() } else { "failed".into() };
    st.exit_code = code;
    st.error = error;
    st.finished_at = Some(status::iso(ms));
    st.updated_ms = ms;
    st.updated_at = status::iso(ms);
    st.eta_s = None;
    if ok {
        if let (Some(t), "exact") = (st.bytes_total, st.source.as_str()) {
            st.bytes_done = Some(t);
        }
        if st.source == "exact" || st.source == "output" {
            st.percent = Some(100.0);
        }
    }
    let _ = status::write(st);
}

/// Every 0.5 s: derive figures and write the status file.
fn spawn_ticker(track: Track, stop: Arc<AtomicBool>, show: bool) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let mut d = Deriver::new();
        while !stop.load(Ordering::Relaxed) {
            {
                let mut sh = track.lock().unwrap();
                if sh.st.state != "running" {
                    break;
                }
                d.tick(&mut sh);
                if show {
                    eprint!("\r\x1b[2K{}", meter_line(&sh.st));
                    let _ = std::io::stderr().flush();
                }
            }
            thread::sleep(Duration::from_millis(500));
        }
    })
}

fn install_ctrlc(track: Track, killer: Option<Box<dyn portable_pty::ChildKiller + Send + Sync>>) {
    let killer = Mutex::new(killer);
    let _ = ctrlc::set_handler(move || {
        if let Some(k) = killer.lock().unwrap().as_mut() {
            let _ = k.kill();
        }
        finish(&track, Some(130), Some("interrupted".into()));
        eprintln!("\ndl: interrupted");
        std::process::exit(130);
    });
}

// ---------- download ----------

fn cmd_download(args: &[String]) -> i32 {
    let mut url = None;
    let mut out: Option<PathBuf> = None;
    let mut label = None;
    let mut limit: Option<u64> = None;
    let mut pat = Patience { stall: Some(Duration::from_secs(30)), retries: 0 };
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--stall" => {
                i += 1;
                match args.get(i).map(|s| s.trim_end_matches('s')) {
                    Some("0") | Some("off") | Some("never") => pat.stall = None,
                    Some(v) => match v.parse::<u64>() {
                        Ok(n) => pat.stall = Some(Duration::from_secs(n)),
                        Err(_) => {
                            eprintln!("dl: --stall needs seconds, or 0 to wait forever");
                            return 2;
                        }
                    },
                    None => {
                        eprintln!("dl: --stall needs seconds, or 0 to wait forever");
                        return 2;
                    }
                }
            }
            "--retries" => {
                i += 1;
                match args.get(i).and_then(|v| v.parse::<u32>().ok()) {
                    Some(n) => pat.retries = n,
                    None => {
                        eprintln!("dl: --retries needs a number");
                        return 2;
                    }
                }
            }
            "--limit" => {
                i += 1;
                limit = args.get(i).and_then(|s| parse_size(s.trim_end_matches("/s")));
                if limit.is_none() {
                    eprintln!("dl: --limit needs a rate like 5MB or 500KB");
                    return 2;
                }
            }
            "-o" | "--output" => {
                i += 1;
                out = args.get(i).map(PathBuf::from);
            }
            "--label" => {
                i += 1;
                label = args.get(i).cloned();
            }
            a if a.starts_with('-') => {
                eprintln!("dl: unknown option {a}\n\n{USAGE}");
                return 2;
            }
            a => url = Some(a.to_string()),
        }
        i += 1;
    }
    let Some(url) = url else {
        eprint!("{USAGE}");
        return 2;
    };
    let out = out.unwrap_or_else(|| PathBuf::from(file_name_from_url(&url)));
    let out = if out.is_absolute() { out } else { std::env::current_dir().unwrap_or_default().join(out) };
    status::cleanup(status::keep_duration());

    let mut st = new_status("download", label.unwrap_or_else(|| file_name(&out)));
    st.url = Some(url.clone());
    st.output_path = Some(status::path_str(&out));
    st.source = "exact".into();
    let track: Track = Arc::new(Mutex::new(Shared {
        st,
        out_fig: Default::default(),
        out_fig_at: None,
        est: Default::default(),
        total_hint: None,
    }));
    let _ = status::write(&track.lock().unwrap().st);
    install_ctrlc(track.clone(), None);

    let stop = Arc::new(AtomicBool::new(false));
    let show = std::io::stderr().is_terminal();
    let ticker = spawn_ticker(track.clone(), stop.clone(), show);

    let result = download(&url, &out, &track, limit, &pat);
    stop.store(true, Ordering::Relaxed);
    let _ = ticker.join();
    match result {
        Ok(()) => {
            finish(&track, Some(0), None);
            let st = track.lock().unwrap().st.clone();
            if show {
                eprintln!("\r\x1b[2K{}", meter_line(&st));
            }
            eprintln!("dl: saved {} ({})", out.display(), human(st.bytes_done.unwrap_or(0) as f64));
            0
        }
        Err(e) => {
            finish(&track, Some(1), Some(e.clone()));
            if show {
                eprintln!();
            }
            eprintln!("dl: download failed: {e}");
            1
        }
    }
}

/// How a download treats a connection that stops sending data.
struct Patience {
    /// No data for this long ends the attempt; None waits forever.
    stall: Option<Duration>,
    /// Further attempts (resumed with a Range request) after a stall or a drop.
    retries: u32,
}

fn download(url: &str, out: &Path, track: &Track, limit: Option<u64>, pat: &Patience) -> Result<(), String> {
    let attempts = pat.retries + 1;
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_recv_response(Some(Duration::from_secs(60)))
        // a stalled connection ends with an error after this long without data
        .timeout_per_read(pat.stall)
        .timeout_recv_body(None)
        .http_status_as_error(false)
        .build()
        .into();
    if let Some(p) = out.parent() {
        std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
    }
    let part = PathBuf::from(format!("{}.part", out.display()));
    let mut f = std::fs::File::create(&part).map_err(|e| format!("{}: {e}", part.display()))?;
    let mut buf = vec![0u8; if limit.is_some() { 32 * 1024 } else { 256 * 1024 }];
    let mut done: u64 = 0;
    let mut total: Option<u64> = None;
    let began = Instant::now();
    let mut attempt = 0;
    let mut last_err: String;

    loop {
        attempt += 1;
        let mut req = agent.get(url).header("User-Agent", concat!("dl/", env!("CARGO_PKG_VERSION")));
        if done > 0 {
            req = req.header("Range", &format!("bytes={done}-"));
        }
        let resp = match req.call() {
            Ok(r) => r,
            Err(e) => {
                last_err = e.to_string();
                if attempt >= attempts {
                    break;
                }
                retry_note(track, attempt, attempts, &last_err);
                thread::sleep(Duration::from_secs(2 * attempt as u64));
                continue;
            }
        };
        let code = resp.status().as_u16();
        let header = |n: &str| resp.headers().get(n).and_then(|v| v.to_str().ok()).map(|s| s.to_string());
        if done > 0 && code == 200 {
            // the server ignored the range: start over
            done = 0;
            f = std::fs::File::create(&part).map_err(|e| e.to_string())?;
        } else if code >= 400 || (done > 0 && code != 206) {
            let _ = std::fs::remove_file(&part);
            return Err(format!("http status: {code}"));
        }
        if total.is_none() {
            total = header("content-length").and_then(|v| v.parse::<u64>().ok()).map(|l| if code == 206 { l + done } else { l });
            track.lock().unwrap().st.bytes_total = total;
        }
        let mut reader = resp.into_body().into_reader();
        let mut failed = None;
        loop {
            let n = match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) => {
                    let text = e.to_string();
                    failed = Some(match pat.stall {
                        Some(d) if text.to_ascii_lowercase().contains("timeout") || text.to_ascii_lowercase().contains("timed out") => {
                            format!("stalled: no data for {} s", d.as_secs())
                        }
                        _ => text,
                    });
                    break;
                }
            };
            f.write_all(&buf[..n]).map_err(|e| e.to_string())?;
            done += n as u64;
            if let Some(rate) = limit {
                // keep the average at or below the limit
                let due = Duration::from_secs_f64(done as f64 / rate.max(1) as f64);
                let spent = began.elapsed();
                if due > spent {
                    thread::sleep(due - spent);
                }
            }
            let mut sh = track.lock().unwrap();
            sh.st.bytes_done = Some(done);
            if let Some(t) = sh.st.bytes_total {
                if t > 0 {
                    sh.st.percent = Some((done as f64 / t as f64 * 100.0).min(100.0));
                }
            }
        }
        let complete = match total {
            Some(t) => done >= t,
            None => failed.is_none(),
        };
        if complete {
            f.sync_all().ok();
            drop(f);
            std::fs::rename(&part, out).map_err(|e| e.to_string())?;
            track.lock().unwrap().st.last_line = None;
            return Ok(());
        }
        last_err = failed.unwrap_or_else(|| format!("connection closed after {done} bytes"));
        if attempt >= attempts {
            break;
        }
        retry_note(track, attempt, attempts, &last_err);
        thread::sleep(Duration::from_secs(2));
    }
    drop(f);
    let _ = std::fs::remove_file(&part);
    Err(if attempt > 1 { format!("{last_err} (after {attempt} attempts)") } else { last_err })
}

fn retry_note(track: &Track, attempt: u32, attempts: u32, err: &str) {
    let msg = format!("retrying ({}/{}) after: {err}", attempt + 1, attempts);
    if std::io::stderr().is_terminal() {
        eprint!("\r\x1b[2K");
    }
    eprintln!("dl: {msg}");
    track.lock().unwrap().st.last_line = Some(msg);
}

fn file_name_from_url(url: &str) -> String {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let name = path.trim_end_matches('/').rsplit('/').next().unwrap_or("");
    if name.is_empty() || name.contains(':') {
        "download.bin".into()
    } else {
        name.to_string()
    }
}

/// `C:\\tools\\npm.cmd install -g C:\\x\\pkg` -> `npm install -g pkg`
fn short_label(argv: &[String]) -> String {
    let base = |a: &str| -> String {
        let b = a.rsplit(['/', '\\']).next().unwrap_or(a);
        b.to_string()
    };
    let mut parts = vec![];
    if let Some(p) = argv.first() {
        let b = base(p);
        let lower = b.to_ascii_lowercase();
        let stem = [".exe", ".cmd", ".bat", ".com"]
            .iter()
            .find(|e| lower.ends_with(*e))
            .map(|e| b[..b.len() - e.len()].to_string())
            .unwrap_or(b);
        parts.push(stem);
    }
    for a in argv.iter().skip(1) {
        let looks_like_path = (a.contains('/') || a.contains('\\')) && !a.contains("://");
        parts.push(if looks_like_path { base(a) } else { a.clone() });
    }
    let s = parts.join(" ");
    if s.chars().count() > 60 {
        format!("{}…", s.chars().take(59).collect::<String>())
    } else {
        s
    }
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| status::path_str(p))
}

// ---------- run ----------

fn cmd_run(args: &[String]) -> i32 {
    let mut label = None;
    let mut watch: Option<PathBuf> = None;
    let mut total_hint = None;
    let mut use_pty = true;
    let mut i = 0;
    let mut argv: Vec<String> = vec![];
    while i < args.len() {
        match args[i].as_str() {
            "--" => {
                argv = args[i + 1..].to_vec();
                break;
            }
            "--label" => {
                i += 1;
                label = args.get(i).cloned();
            }
            "--watch" => {
                i += 1;
                watch = args.get(i).map(PathBuf::from);
            }
            "--total" => {
                i += 1;
                total_hint = args.get(i).and_then(|s| parse_size(s));
                if total_hint.is_none() {
                    eprintln!("dl: --total needs a size like 750MB or 2.5GB");
                    return 2;
                }
            }
            "--no-pty" => use_pty = false,
            a if a.starts_with('-') => {
                eprintln!("dl: unknown option {a}\n\n{USAGE}");
                return 2;
            }
            _ => {
                argv = args[i..].to_vec();
                break;
            }
        }
        i += 1;
    }
    if argv.is_empty() {
        eprintln!("dl run: no command given\n\n{USAGE}");
        return 2;
    }
    status::cleanup(status::keep_duration());

    let default_label = short_label(&argv);
    let mut st = new_status("command", label.unwrap_or(default_label));
    st.command = Some(argv.clone());
    let watch = watch.map(|w| if w.is_absolute() { w } else { std::env::current_dir().unwrap_or_default().join(w) });
    let track: Track = Arc::new(Mutex::new(Shared {
        st,
        out_fig: Default::default(),
        out_fig_at: None,
        est: status::Estimate { watch_path: watch.as_deref().map(status::path_str), ..Default::default() },
        total_hint,
    }));
    let _ = status::write(&track.lock().unwrap().st);

    let stop = Arc::new(AtomicBool::new(false));
    let tty_out = std::io::stdout().is_terminal();
    let sink = Arc::new(Mutex::new(OutputSink::new(tty_out)));

    let res = if use_pty { run_pty(&argv, &track, &sink) } else { run_pipes(&argv, &track, &sink) };
    let (child_pid, waiter) = match res {
        Ok(x) => x,
        Err(e) => {
            finish(&track, None, Some(e.clone()));
            eprintln!("dl: cannot start {}: {e}", argv[0]);
            return 127;
        }
    };
    let meter = spawn_meter(track.clone(), stop.clone(), child_pid, watch);
    let ticker = spawn_ticker(track.clone(), stop.clone(), false);

    let code = waiter();
    stop.store(true, Ordering::Relaxed);
    let _ = ticker.join();
    let _ = meter.join();
    sink.lock().unwrap().end();
    let failed = code != 0;
    finish(&track, Some(code), if failed { Some(format!("exit code {code}")) } else { None });
    code
}

type Waiter = Box<dyn FnOnce() -> i32>;

fn run_pty(argv: &[String], track: &Track, sink: &Arc<Mutex<OutputSink>>) -> Result<(u32, Waiter), String> {
    use portable_pty::{native_pty_system, CommandBuilder, PtySize};
    let pty = native_pty_system();
    let pair = pty
        .openpty(PtySize { rows: 30, cols: 160, pixel_width: 0, pixel_height: 0 })
        .map_err(|e| e.to_string())?;
    let mut cmd = CommandBuilder::new(resolve_program(&argv[0]));
    cmd.args(&argv[1..]);
    if let Ok(cwd) = std::env::current_dir() {
        cmd.cwd(cwd);
    }
    let mut child = pair.slave.spawn_command(cmd).map_err(|e| e.to_string())?;
    drop(pair.slave);
    let pid = child.process_id().unwrap_or(0);
    install_ctrlc(track.clone(), Some(child.clone_killer()));

    let mut reader = pair.master.try_clone_reader().map_err(|e| e.to_string())?;
    let writer: Arc<Mutex<Box<dyn Write + Send>>> =
        Arc::new(Mutex::new(pair.master.take_writer().map_err(|e| e.to_string())?));
    // forward our stdin so prompts (licence questions etc.) can be answered.
    // The writer stays open either way: closing ConPTY's input ends the child
    // as if Ctrl-C was pressed.
    {
        let writer = writer.clone();
        let stdin_tty = std::io::stdin().is_terminal();
        thread::spawn(move || {
            let mut b = [0u8; 1024];
            let mut stdin = std::io::stdin();
            // at EOF stop reading but keep the writer: closing it would end the child
            while let Ok(n) = stdin.read(&mut b) {
                if n == 0 {
                    break;
                }
                // a console takes Enter as \r: translate piped \n / \r\n on Windows
                let data: Vec<u8> = if cfg!(windows) && !stdin_tty {
                    let mut v = Vec::with_capacity(n);
                    for (i, &c) in b[..n].iter().enumerate() {
                        if c == b'\n' {
                            if i == 0 || b[i - 1] != b'\r' {
                                v.push(b'\r');
                            }
                        } else {
                            v.push(c);
                        }
                    }
                    v
                } else {
                    b[..n].to_vec()
                };
                let mut w = writer.lock().unwrap();
                if w.write_all(&data).is_err() {
                    break;
                }
                let _ = w.flush();
            }
        });
    }

    let (done_tx, done_rx) = mpsc::channel::<()>();
    {
        let track = track.clone();
        let sink = sink.clone();
        let writer = writer.clone();
        thread::spawn(move || {
            let mut split = parse::Splitter::default();
            let mut buf = [0u8; 16 * 1024];
            const DSR: &[u8] = b"\x1b[6n";
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let mut chunk = buf[..n].to_vec();
                        // ConPTY asks where the cursor is and waits for the answer
                        // before the child may write; answer it ourselves
                        while let Some(i) = chunk.windows(DSR.len()).position(|w| w == DSR) {
                            chunk.drain(i..i + DSR.len());
                            let mut w = writer.lock().unwrap();
                            let _ = w.write_all(b"\x1b[1;1R");
                            let _ = w.flush();
                        }
                        sink.lock().unwrap().raw(&chunk);
                        absorb(&mut split, &chunk, &track, &sink);
                    }
                }
            }
            let _ = done_tx.send(());
        });
    }
    let master = pair.master;
    Ok((
        pid,
        Box::new(move || {
            let code = child.wait().map(|s| s.exit_code() as i32).unwrap_or(1);
            // let the reader drain; ConPTY may only end the stream once closed
            let _ = done_rx.recv_timeout(Duration::from_millis(1500));
            drop(writer);
            drop(master);
            let _ = done_rx.recv_timeout(Duration::from_millis(500));
            code
        }),
    ))
}

fn run_pipes(argv: &[String], track: &Track, sink: &Arc<Mutex<OutputSink>>) -> Result<(u32, Waiter), String> {
    use std::process::{Command, Stdio};
    let mut child = Command::new(resolve_program(&argv[0]))
        .args(&argv[1..])
        .stdin(Stdio::inherit())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let pid = child.id();
    install_ctrlc(track.clone(), None);
    let mut handles = vec![];
    let split = Arc::new(Mutex::new(parse::Splitter::default()));
    let streams: Vec<Box<dyn Read + Send>> = vec![
        Box::new(child.stdout.take().unwrap()),
        Box::new(child.stderr.take().unwrap()),
    ];
    // --no-pty is the transparent mode: stdout goes to stdout and stderr to
    // stderr, byte for byte, whatever they are connected to
    let _ = sink;
    let quiet = Arc::new(Mutex::new(OutputSink::silent()));
    for (idx, mut r) in streams.into_iter().enumerate() {
        let track = track.clone();
        let quiet = quiet.clone();
        let split = split.clone();
        handles.push(thread::spawn(move || {
            let mut buf = [0u8; 16 * 1024];
            while let Ok(n) = r.read(&mut buf) {
                if n == 0 {
                    break;
                }
                if idx == 0 {
                    let mut o = std::io::stdout();
                    let _ = o.write_all(&buf[..n]);
                    let _ = o.flush();
                } else {
                    let mut o = std::io::stderr();
                    let _ = o.write_all(&buf[..n]);
                    let _ = o.flush();
                }
                absorb(&mut split.lock().unwrap(), &buf[..n], &track, &quiet);
            }
        }));
    }
    Ok((
        pid,
        Box::new(move || {
            let code = child.wait().ok().and_then(|s| s.code()).unwrap_or(1);
            for h in handles {
                let _ = h.join();
            }
            code
        }),
    ))
}

/// Windows: find `npm` as `npm.cmd`, `winget` as the app alias, etc.
fn resolve_program(p: &str) -> String {
    #[cfg(windows)]
    {
        let path = Path::new(p);
        if path.extension().is_none() && !p.contains(['/', '\\']) {
            let exts = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
            if let Some(dirs) = std::env::var_os("PATH") {
                for d in std::env::split_paths(&dirs) {
                    for e in exts.split(';').filter(|e| !e.is_empty()) {
                        let cand = d.join(format!("{p}{}", e.to_ascii_lowercase()));
                        if cand.exists() {
                            return status::path_str(&cand);
                        }
                    }
                }
            }
        }
    }
    p.to_string()
}

fn absorb(split: &mut parse::Splitter, bytes: &[u8], track: &Track, sink: &Arc<Mutex<OutputSink>>) {
    let frags = split.feed(bytes);
    let mut sh = track.lock().unwrap();
    for f in &frags {
        let fig = parse::figures(f);
        if !fig.is_empty() {
            merge(&mut sh, fig);
        }
        sh.st.last_line = Some(f.chars().take(300).collect());
        sink.lock().unwrap().line(f, !parse::figures(f).is_empty());
    }
    let partial = split.partial().trim();
    if !partial.is_empty() {
        let fig = parse::figures(partial);
        if !fig.is_empty() {
            merge(&mut sh, fig);
            sh.st.last_line = Some(partial.chars().take(300).collect());
        }
    }
}

fn merge(sh: &mut Shared, fig: parse::Figures) {
    // keep a known total when a line shows only percent or speed
    let prev = std::mem::take(&mut sh.out_fig);
    sh.out_fig = parse::Figures {
        done: fig.done.or(if fig.percent.is_none() { prev.done } else { None }),
        total: fig.total.or(if fig.percent.is_none() { prev.total } else { None }),
        percent: fig.percent.or(prev.percent),
        speed: fig.speed.or(prev.speed),
    };
    sh.out_fig_at = Some(Instant::now());
}

/// Where the wrapped command's output goes: raw to a terminal, or as clean,
/// de-duplicated lines to a file/pipe (so a log stays readable).
struct OutputSink {
    tty: bool,
    last_progress: Option<Instant>,
    pending_progress: Option<String>,
    silent: bool,
}

impl OutputSink {
    fn new(tty: bool) -> Self {
        OutputSink { tty, last_progress: None, pending_progress: None, silent: false }
    }
    fn silent() -> Self {
        OutputSink { tty: true, last_progress: None, pending_progress: None, silent: true }
    }
    fn raw(&mut self, b: &[u8]) {
        if self.tty && !self.silent {
            let mut o = std::io::stdout();
            let _ = o.write_all(b);
            let _ = o.flush();
        }
    }
    fn line(&mut self, l: &str, is_progress: bool) {
        if self.tty {
            return;
        }
        let mut o = std::io::stdout();
        if is_progress {
            let due = self.last_progress.map(|t| t.elapsed() > Duration::from_secs(5)).unwrap_or(true);
            if due {
                let _ = writeln!(o, "{l}");
                self.last_progress = Some(Instant::now());
                self.pending_progress = None;
            } else {
                self.pending_progress = Some(l.to_string());
            }
        } else {
            if let Some(p) = self.pending_progress.take() {
                let _ = writeln!(o, "{p}");
            }
            let _ = writeln!(o, "{l}");
        }
        let _ = o.flush();
    }
    fn end(&mut self) {
        if let Some(p) = self.pending_progress.take() {
            println!("{p}");
        }
    }
}

/// Every 2 s: network bytes (process tree on macOS, whole machine elsewhere)
/// and the size of the watched path.
fn spawn_meter(track: Track, stop: Arc<AtomicBool>, pid: u32, watch: Option<PathBuf>) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let mut netm = net::NetMeter::start(pid);
        let watch_base = watch.as_deref().map(net::tree_size);
        let mut last_watch = Instant::now() - Duration::from_secs(60);
        let mut watch_bytes = None;
        while !stop.load(Ordering::Relaxed) {
            let r = netm.sample();
            if let (Some(w), Some(base)) = (watch.as_deref(), watch_base) {
                if last_watch.elapsed() > Duration::from_secs(4) {
                    watch_bytes = Some(net::tree_size(w).saturating_sub(base));
                    last_watch = Instant::now();
                }
            }
            {
                let mut sh = track.lock().unwrap();
                sh.est.net_bytes = Some(r.bytes);
                sh.est.net_bps = r.bps;
                sh.est.net_scope = Some(r.scope.into());
                sh.est.watch_bytes = watch_bytes;
            }
            for _ in 0..20 {
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                thread::sleep(Duration::from_millis(100));
            }
        }
    })
}

// ---------- list ----------

fn cmd_list(args: &[String]) -> i32 {
    let json = args.iter().any(|a| a == "--json");
    let all = args.iter().any(|a| a == "--all");
    let tasks: Vec<Status> = status::read_all()
        .into_iter()
        .map(|(_, s)| s)
        .filter(|s| all || s.state == "running" || status::now_ms() - s.updated_ms < 3_600_000)
        .collect();
    if json {
        println!("{}", serde_json::to_string_pretty(&tasks).unwrap_or_default());
        return 0;
    }
    if tasks.is_empty() {
        println!("no tasks (dir: {})", status::tasks_dir().display());
    }
    for t in &tasks {
        println!("{:<8} {}", t.state, meter_line(t));
    }
    0
}

// ---------- formatting ----------

fn human(b: f64) -> String {
    const U: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = b;
    let mut i = 0;
    while v >= 1000.0 && i < U.len() - 1 {
        v /= 1000.0;
        i += 1;
    }
    if i == 0 {
        format!("{v:.0} {}", U[i])
    } else {
        format!("{v:.1} {}", U[i])
    }
}

fn dur(s: f64) -> String {
    let s = s.max(0.0) as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

fn meter_line(st: &Status) -> String {
    let mut parts = vec![st.label.clone()];
    if let Some(p) = st.percent {
        parts.push(format!("{p:.0}%"));
    }
    match (st.bytes_done, st.bytes_total) {
        (Some(d), Some(t)) => parts.push(format!("{} / {}", human(d as f64), human(t as f64))),
        (Some(d), None) => parts.push(human(d as f64)),
        _ => {}
    }
    if let Some(s) = st.speed_bps {
        parts.push(format!("{}/s", human(s)));
    }
    if let Some(e) = st.eta_s {
        parts.push(format!("ETA {}", dur(e)));
    }
    if st.source == "estimate" {
        parts.push("(estimate)".into());
    }
    parts.join("  ")
}

fn parse_size(s: &str) -> Option<u64> {
    let s = s.trim();
    let idx = s.find(|c: char| !(c.is_ascii_digit() || c == '.' || c == ',')).unwrap_or(s.len());
    let n: f64 = s[..idx].replace(',', ".").parse().ok()?;
    let u = s[idx..].trim().to_ascii_lowercase();
    let bin = u.contains('i');
    let base: f64 = if bin { 1024.0 } else { 1000.0 };
    let m = match u.chars().next() {
        None | Some('b') => 1.0,
        Some('k') => base,
        Some('m') => base * base,
        Some('g') => base.powi(3),
        Some('t') => base.powi(4),
        _ => return None,
    };
    Some((n * m) as u64)
}
