//! Turns a terminal output stream (with `\r` redraws and VT control codes)
//! into text fragments, and reads progress figures out of them.

use regex::Regex;
use std::sync::OnceLock;

/// Splits a byte stream into fragments. A fragment ends at `\n`, at `\r`,
/// and at any cursor movement or erase sequence, which is how progress bars
/// redraw (ConPTY on Windows turns `\r` redraws into such sequences).
#[derive(Default)]
pub struct Splitter {
    buf: String,
    pending: Vec<u8>,
    esc: EscState,
    csi: String,
}

#[derive(Default, PartialEq)]
enum EscState {
    #[default]
    None,
    Esc,
    Csi,
    Osc,
    OscEsc,
}

impl Splitter {
    /// Feeds bytes; returns the fragments completed by them.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<String> {
        self.pending.extend_from_slice(bytes);
        // decode as much valid UTF-8 as we can, keep an incomplete tail
        let (text, rest) = match std::str::from_utf8(&self.pending) {
            Ok(s) => (s.to_string(), vec![]),
            Err(e) => {
                let good = e.valid_up_to();
                let tail_len = self.pending.len() - good;
                if e.error_len().is_none() && tail_len < 4 {
                    (
                        String::from_utf8_lossy(&self.pending[..good]).into_owned(),
                        self.pending[good..].to_vec(),
                    )
                } else {
                    (String::from_utf8_lossy(&self.pending).into_owned(), vec![])
                }
            }
        };
        self.pending = rest;
        let mut out = vec![];
        for c in text.chars() {
            match self.esc {
                EscState::None => match c {
                    '\x1b' => self.esc = EscState::Esc,
                    '\n' | '\r' => self.flush(&mut out),
                    '\x08' => {
                        self.buf.pop();
                    }
                    c if c.is_control() && c != '\t' => {}
                    c => self.buf.push(c),
                },
                EscState::Esc => match c {
                    '[' => {
                        self.esc = EscState::Csi;
                        self.csi.clear();
                    }
                    ']' => self.esc = EscState::Osc,
                    _ => self.esc = EscState::None,
                },
                EscState::Csi => {
                    if ('\x40'..='\x7e').contains(&c) {
                        self.esc = EscState::None;
                        match c {
                            'H' | 'f' | 'G' | 'J' | 'A' | 'B' | 'E' | 'F' | 'd' => self.flush(&mut out),
                            'K' => {
                                // erase in line: on its own it often just clears the
                                // rest; treat as the end of what was drawn
                                if !self.buf.trim().is_empty() {
                                    self.flush(&mut out)
                                }
                            }
                            'C' => {
                                // cursor forward stands for spaces in ConPTY output
                                let n: usize = self.csi.parse().unwrap_or(1).min(200);
                                self.buf.extend(std::iter::repeat(' ').take(n));
                            }
                            _ => {}
                        }
                    } else {
                        self.csi.push(c);
                    }
                }
                EscState::Osc => match c {
                    '\x07' => self.esc = EscState::None,
                    '\x1b' => self.esc = EscState::OscEsc,
                    _ => {}
                },
                EscState::OscEsc => self.esc = EscState::None,
            }
        }
        out
    }

    /// The fragment being drawn right now (no terminator seen yet).
    pub fn partial(&self) -> &str {
        &self.buf
    }

    fn flush(&mut self, out: &mut Vec<String>) {
        let t = self.buf.trim();
        if !t.is_empty() {
            out.push(t.to_string());
        }
        self.buf.clear();
    }
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Figures {
    pub done: Option<u64>,
    pub total: Option<u64>,
    pub percent: Option<f64>,
    pub speed: Option<f64>,
}

impl Figures {
    pub fn is_empty(&self) -> bool {
        self.done.is_none() && self.total.is_none() && self.percent.is_none() && self.speed.is_none()
    }
}

fn unit_mult(u: &str) -> f64 {
    let u = u.to_ascii_lowercase();
    let bin = u.contains('i');
    let base: f64 = if bin { 1024.0 } else { 1000.0 };
    match u.chars().next() {
        Some('k') => base,
        Some('m') => base * base,
        Some('g') => base * base * base,
        Some('t') => base * base * base * base,
        _ => 1.0,
    }
}

fn num(s: &str) -> Option<f64> {
    s.replace(',', ".").parse().ok()
}

const SIZE: &str = r"(\d+(?:[.,]\d+)?)\s*([kKmMgGtT]i?B|B|bytes)";

fn re_pair() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(&format!(r"(?i){SIZE}\s*(?:/|of)\s*{SIZE}")).unwrap())
}
fn re_speed() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"(?i)(\d+(?:[.,]\d+)?)\s*([kmgt]i?B|B)/s\b").unwrap())
}
fn re_percent() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"(\d{1,3}(?:[.,]\d+)?)\s?%").unwrap())
}
fn re_count() -> &'static Regex {
    // cargo:  Building [=====>    ] 123/456: serde
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"\[[=>\-# ]*\]\s*(\d+)/(\d+)").unwrap())
}
fn re_curl_total() -> &'static Regex {
    // curl's meter: "% Total    % Received ..." rows, e.g. " 45  120M   45 54.2M ..."
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        Regex::new(r"^\s*(\d{1,3})\s+(\d+(?:\.\d+)?[kMGT]?)\s+(\d{1,3})\s+(\d+(?:\.\d+)?[kMGT]?)\s").unwrap()
    })
}

fn curl_size(s: &str) -> Option<u64> {
    let (n, m) = match s.chars().last() {
        Some('k') => (&s[..s.len() - 1], 1024.0),
        Some('M') => (&s[..s.len() - 1], 1024.0 * 1024.0),
        Some('G') => (&s[..s.len() - 1], 1024.0 * 1024.0 * 1024.0),
        Some('T') => (&s[..s.len() - 1], 1024f64.powi(4)),
        _ => (s, 1.0),
    };
    num(n).map(|v| (v * m) as u64)
}

/// Reads whatever progress figures a line shows.
pub fn figures(line: &str) -> Figures {
    let mut f = Figures::default();
    if let Some(c) = re_pair().captures(line) {
        let d = num(&c[1]).map(|v| v * unit_mult(&c[2]));
        let t = num(&c[3]).map(|v| v * unit_mult(&c[4]));
        if let (Some(d), Some(t)) = (d, t) {
            if t > 0.0 && d <= t * 1.01 {
                f.done = Some(d as u64);
                f.total = Some(t as u64);
                f.percent = Some((d / t * 100.0).min(100.0));
            }
        }
    } else if let Some(c) = re_curl_total().captures(line) {
        if let (Some(t), Some(d)) = (curl_size(&c[2]), curl_size(&c[4])) {
            if t > 0 {
                f.total = Some(t);
                f.done = Some(d);
                f.percent = Some(d as f64 / t as f64 * 100.0);
            }
        }
    }
    if let Some(c) = re_speed().captures(line) {
        f.speed = num(&c[1]).map(|v| v * unit_mult(&c[2]));
    }
    if f.percent.is_none() {
        if let Some(c) = re_count().captures(line) {
            let (a, b): (f64, f64) = (c[1].parse().unwrap_or(0.0), c[2].parse().unwrap_or(0.0));
            if b > 0.0 && a <= b {
                f.percent = Some(a / b * 100.0);
            }
        } else if let Some(c) = re_percent().captures_iter(line).last() {
            if let Some(p) = num(&c[1]) {
                if (0.0..=100.0).contains(&p) {
                    f.percent = Some(p);
                }
            }
        }
    }
    f
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn winget_bar() {
        let f = figures("  ██████████▒▒▒▒▒▒▒▒▒▒  12.0 MB / 50.0 MB");
        assert_eq!(f.done, Some(12_000_000));
        assert_eq!(f.total, Some(50_000_000));
        assert!((f.percent.unwrap() - 24.0).abs() < 0.01);
    }

    #[test]
    fn rustup_line() {
        let f = figures(" 45.3 MiB /  120.1 MiB ( 38 %)   5.2 MiB/s in 10s ETA: 15s");
        assert_eq!(f.total, Some((120.1 * 1048576.0) as u64));
        assert!(f.speed.unwrap() > 5.0 * 1048576.0);
    }

    #[test]
    fn brew_hashes() {
        let f = figures("######################                     45.3%");
        assert_eq!(f.percent, Some(45.3));
    }

    #[test]
    fn cargo_count() {
        let f = figures("Building [=======>          ] 120/480: serde, regex");
        assert_eq!(f.percent, Some(25.0));
    }

    #[test]
    fn curl_meter() {
        let f = figures(" 45  100M   45 45.0M    0     0  5120k      0  0:00:20  0:00:09  0:00:11 5200k");
        assert_eq!(f.total, Some(100 * 1048576));
        assert_eq!(f.percent.map(|p| p.round()), Some(45.0));
    }

    #[test]
    fn splitter_redraws() {
        let mut s = Splitter::default();
        let out = s.feed(b"a 10%\rb 20%\r\x1b[2K\x1b[1Gc 30%\nok\n");
        assert_eq!(out, vec!["a 10%", "b 20%", "c 30%", "ok"]);
        let out = s.feed(b"half\xe2\x96");
        assert!(out.is_empty());
        let out = s.feed(b"\x88 done\n");
        assert_eq!(out, vec!["half█ done"]);
    }
}
