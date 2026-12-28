//! Estimates for wrapped commands that print no usable progress:
//! bytes received over the network and growth of a watched folder.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

/// Network bytes received since `start()`.
pub struct NetMeter {
    root_pid: u32,
    base_system: u64,
    networks: Option<sysinfo::Networks>,
    #[cfg(target_os = "macos")]
    per_pid: HashMap<u32, u64>,
    #[cfg(target_os = "macos")]
    nettop_ok: bool,
    last: Option<(Instant, u64)>,
    rate: Option<f64>,
}

pub struct NetReading {
    pub bytes: u64,
    pub bps: Option<f64>,
    pub scope: &'static str,
}

fn system_received(n: &sysinfo::Networks) -> u64 {
    n.iter()
        .filter(|(name, _)| {
            let l = name.to_string_lossy().to_ascii_lowercase();
            // skip loopback and virtual adapters that mirror traffic
            !(l.starts_with("lo") || l.contains("loopback") || l.contains("vethernet") || l.starts_with("utun") || l.starts_with("awdl") || l.starts_with("llw"))
        })
        .map(|(_, d)| d.total_received())
        .sum()
}

impl NetMeter {
    pub fn start(root_pid: u32) -> Self {
        let networks = sysinfo::Networks::new_with_refreshed_list().ok();
        let base_system = networks.as_ref().map(system_received).unwrap_or(0);
        NetMeter {
            root_pid,
            base_system,
            networks,
            #[cfg(target_os = "macos")]
            per_pid: HashMap::new(),
            #[cfg(target_os = "macos")]
            nettop_ok: true,
            last: None,
            rate: None,
        }
    }

    pub fn sample(&mut self) -> NetReading {
        let (bytes, scope) = self.read();
        let now = Instant::now();
        if let Some((t, b)) = self.last {
            let dt = now.duration_since(t).as_secs_f64();
            if dt > 0.2 {
                let inst = bytes.saturating_sub(b) as f64 / dt;
                self.rate = Some(match self.rate {
                    Some(r) => r * 0.6 + inst * 0.4,
                    None => inst,
                });
                self.last = Some((now, bytes));
            }
        } else {
            self.last = Some((now, bytes));
        }
        NetReading { bytes, bps: self.rate, scope }
    }

    fn read(&mut self) -> (u64, &'static str) {
        #[cfg(target_os = "macos")]
        {
            if self.nettop_ok {
                if let Some(b) = self.read_process_tree_macos() {
                    return (b, "process-tree");
                }
                self.nettop_ok = false;
            }
        }
        let _ = self.root_pid;
        match self.networks.as_mut() {
            Some(n) => {
                n.refresh(true);
                (system_received(n).saturating_sub(self.base_system), "system")
            }
            None => (0, "system"),
        }
    }

    /// macOS: `nettop` reports bytes per process without root.
    #[cfg(target_os = "macos")]
    fn read_process_tree_macos(&mut self) -> Option<u64> {
        let pids = process_tree(self.root_pid);
        let out = std::process::Command::new("/usr/bin/nettop")
            .args(["-P", "-L", "1", "-n", "-x", "-J", "bytes_in"])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let text = String::from_utf8_lossy(&out.stdout);
        let mut seen_any = false;
        for line in text.lines().skip(1) {
            // "curl.12345,1048576,"
            let mut cols = line.split(',');
            let name = cols.next().unwrap_or("");
            let bytes: u64 = cols.next().and_then(|b| b.trim().parse().ok()).unwrap_or(0);
            let Some(pid) = name.rsplit('.').next().and_then(|p| p.parse::<u32>().ok()) else { continue };
            seen_any = true;
            if pids.contains(&pid) {
                let e = self.per_pid.entry(pid).or_insert(0);
                // nettop forgets closed sockets: keep the highest figure seen
                *e = (*e).max(bytes);
            }
        }
        if !seen_any {
            return None;
        }
        Some(self.per_pid.values().sum())
    }
}

#[cfg(target_os = "macos")]
fn process_tree(root: u32) -> std::collections::HashSet<u32> {
    use sysinfo::{ProcessesToUpdate, System};
    let mut set = std::collections::HashSet::new();
    let Ok(mut sys) = System::new() else {
        set.insert(root);
        return set;
    };
    sys.refresh_processes(ProcessesToUpdate::All, true);
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    for (pid, p) in sys.processes() {
        if let Some(pp) = p.parent() {
            children.entry(pp.as_u32()).or_default().push(pid.as_u32());
        }
    }
    let mut stack = vec![root];
    while let Some(p) = stack.pop() {
        if set.insert(p) {
            if let Some(c) = children.get(&p) {
                stack.extend(c);
            }
        }
    }
    set
}

#[allow(dead_code)]
fn _unused(_: HashMap<u32, u32>) {}

/// Total size of a file or folder, walking it recursively.
pub fn tree_size(p: &Path) -> u64 {
    let Ok(m) = std::fs::symlink_metadata(p) else { return 0 };
    if m.is_file() {
        return m.len();
    }
    if !m.is_dir() {
        return 0;
    }
    let mut total = 0;
    let mut stack: Vec<PathBuf> = vec![p.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                stack.push(e.path());
            } else if ft.is_file() {
                total += e.metadata().map(|m| m.len()).unwrap_or(0);
            }
        }
    }
    total
}
