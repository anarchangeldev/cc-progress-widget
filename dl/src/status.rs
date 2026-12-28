//! The common status format (see docs/FORMAT.md): one JSON file per task.

use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const FORMAT_VERSION: u32 = 1;

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Estimate {
    /// Bytes received over the network since the task started.
    pub net_bytes: Option<u64>,
    /// Current receive rate, bytes per second.
    pub net_bps: Option<f64>,
    /// "process-tree" (only the wrapped process and its children) or
    /// "system" (all network interfaces of the machine).
    pub net_scope: Option<String>,
    /// Folder or file whose size is watched (`--watch`).
    pub watch_path: Option<String>,
    /// Growth of `watch_path` since the task started, in bytes.
    pub watch_bytes: Option<u64>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Status {
    pub v: u32,
    pub id: String,
    pub label: String,
    /// "download" or "command"
    pub kind: String,
    pub command: Option<Vec<String>>,
    pub url: Option<String>,
    pub output_path: Option<String>,
    pub cwd: Option<String>,
    pub host: String,
    pub os: String,
    pub pid: u32,
    pub started_at: String,
    pub updated_at: String,
    pub finished_at: Option<String>,
    pub started_ms: u64,
    pub updated_ms: u64,
    /// When the figures last moved (bytes or percent). Running but far
    /// behind `updated_ms` means stalled: the wrapper lives, no data comes.
    #[serde(default)]
    pub progress_ms: Option<u64>,
    /// "running", "done" or "failed"
    pub state: String,
    pub bytes_total: Option<u64>,
    pub bytes_done: Option<u64>,
    pub speed_bps: Option<f64>,
    pub eta_s: Option<f64>,
    pub percent: Option<f64>,
    /// Where the figures come from: "exact", "output", "estimate" or "none".
    pub source: String,
    pub estimate: Option<Estimate>,
    pub last_line: Option<String>,
    pub exit_code: Option<i32>,
    pub error: Option<String>,
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn iso(ms: u64) -> String {
    let t = UNIX_EPOCH + Duration::from_millis(ms);
    humantime::format_rfc3339_millis(t).to_string()
}

/// Per-user state directory. `PROGRESS_DIR` overrides it.
pub fn state_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("PROGRESS_DIR") {
        return PathBuf::from(d);
    }
    #[cfg(windows)]
    {
        if let Some(d) = std::env::var_os("LOCALAPPDATA") {
            return PathBuf::from(d).join("progress");
        }
    }
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    #[cfg(target_os = "macos")]
    {
        return home.join("Library").join("Application Support").join("progress");
    }
    #[allow(unreachable_code)]
    {
        if let Some(d) = std::env::var_os("XDG_STATE_HOME") {
            return PathBuf::from(d).join("progress");
        }
        home.join(".local").join("state").join("progress")
    }
}

pub fn tasks_dir() -> PathBuf {
    state_dir().join("tasks")
}

pub fn new_id() -> String {
    let ms = now_ms();
    let pid = std::process::id();
    // time first so names sort by start; pid keeps parallel starts apart
    format!("{}-{:x}", iso_compact(ms), pid)
}

fn iso_compact(ms: u64) -> String {
    iso(ms)
        .chars()
        .filter(|c| c.is_ascii_digit())
        .take(17)
        .collect()
}

/// Writes the status atomically: a temp file in the same folder, then rename.
pub fn write(st: &Status) -> std::io::Result<()> {
    let dir = tasks_dir();
    fs::create_dir_all(&dir)?;
    let final_path = dir.join(format!("{}.json", st.id));
    let tmp = dir.join(format!(".{}.json.tmp", st.id));
    {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(serde_json::to_string_pretty(st).unwrap_or_default().as_bytes())?;
        f.sync_all().ok();
    }
    // rename replaces the target on Windows too; a reader holding the file
    // open can make it fail for a moment, so retry briefly
    let mut last = Ok(());
    for _ in 0..10 {
        last = fs::rename(&tmp, &final_path);
        if last.is_ok() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    let _ = fs::remove_file(&tmp);
    last
}

pub fn read_all() -> Vec<(PathBuf, Status)> {
    let mut out = vec![];
    let Ok(rd) = fs::read_dir(tasks_dir()) else { return out };
    for e in rd.flatten() {
        let p = e.path();
        if p.extension().and_then(|x| x.to_str()) != Some("json") {
            continue;
        }
        if let Ok(text) = fs::read_to_string(&p) {
            if let Ok(st) = serde_json::from_str::<Status>(&text) {
                out.push((p, st));
            }
        }
    }
    out.sort_by_key(|(_, s)| s.started_ms);
    out
}

/// Removes finished tasks older than `keep` and running ones that stopped
/// updating longer ago than `keep` (their wrapper died). Also stray temp files.
pub fn cleanup(keep: Duration) -> usize {
    let now = now_ms();
    let keep_ms = keep.as_millis() as u64;
    let mut n = 0;
    mark_orphans();
    for (p, st) in read_all() {
        let age = now.saturating_sub(st.updated_ms);
        if age > keep_ms {
            if fs::remove_file(&p).is_ok() {
                n += 1;
            }
        }
    }
    if let Ok(rd) = fs::read_dir(tasks_dir()) {
        for e in rd.flatten() {
            let p = e.path();
            let name = p.file_name().and_then(|x| x.to_str()).unwrap_or("");
            if name.ends_with(".tmp") {
                if let Ok(m) = e.metadata().and_then(|m| m.modified()) {
                    if m.elapsed().map(|d| d > Duration::from_secs(600)).unwrap_or(false) {
                        let _ = fs::remove_file(&p);
                    }
                }
            }
        }
    }
    n
}

pub fn keep_duration() -> Duration {
    let hours: f64 = std::env::var("PROGRESS_KEEP_HOURS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(24.0);
    Duration::from_secs_f64(hours.max(0.0) * 3600.0)
}

pub fn host_name() -> String {
    sysinfo::System::host_name().unwrap_or_else(|_| "unknown".into())
}

pub fn os_name() -> String {
    match std::env::consts::OS {
        "macos" => "macos".into(),
        o => o.into(),
    }
}

pub fn path_str(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// A task still marked running whose wrapper process is gone (killed, crashed,
/// machine restarted) is marked failed, so readers stop showing it as running.
pub fn mark_orphans() {
    use sysinfo::{Pid, ProcessesToUpdate, System};
    let now = now_ms();
    let stale: Vec<Status> = read_all()
        .into_iter()
        .map(|(_, s)| s)
        .filter(|s| s.state == "running" && now.saturating_sub(s.updated_ms) > 10_000)
        .collect();
    if stale.is_empty() {
        return;
    }
    let Ok(mut sys) = System::new() else { return };
    sys.refresh_processes(ProcessesToUpdate::All, true);
    let me = std::process::id();
    let host = host_name();
    for mut st in stale {
        if st.host != host || st.pid == me {
            continue;
        }
        let alive = sys
            .process(Pid::from_u32(st.pid))
            .map(|p| p.name().to_string_lossy().to_ascii_lowercase().starts_with("dl"))
            .unwrap_or(false);
        if !alive {
            st.state = "failed".into();
            st.error = Some("dl stopped before the task ended".into());
            st.finished_at = Some(iso(st.updated_ms));
            let _ = write(&st);
        }
    }
}
