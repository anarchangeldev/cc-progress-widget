<p align="center">
  <img src="docs/banner.svg" alt="cc-progress-widget: live progress for downloads and installs, in Claude" width="100%">
</p>

<p align="center">
  <a href="https://github.com/anarchangeldev/cc-progress-widget/releases/latest"><img alt="release" src="https://img.shields.io/github/v/release/anarchangeldev/cc-progress-widget?style=flat-square&color=5b9cf5"></a>
  <a href="https://github.com/anarchangeldev/cc-progress-widget/actions/workflows/ci.yml"><img alt="ci" src="https://img.shields.io/github/actions/workflow/status/anarchangeldev/cc-progress-widget/ci.yml?branch=master&style=flat-square&label=tests"></a>
  <img alt="platforms" src="https://img.shields.io/badge/windows%20%C2%B7%20macOS%20%C2%B7%20linux-supported-d97757?style=flat-square">
  <img alt="rust" src="https://img.shields.io/badge/rust-single%20binary-dea584?style=flat-square&logo=rust&logoColor=white">
  <a href="LICENSE"><img alt="license" src="https://img.shields.io/github/license/anarchangeldev/cc-progress-widget?style=flat-square&color=8a8e99"></a>
</p>

<p align="center">
  <b>Long downloads and installers, finally visible.</b><br>
  What is running · how big it is · how much is done · speed · ETA, in a pane beside the Claude chat,<br>
  in the status line, and as a toast when it finishes or fails.
</p>

---

## Why

When Claude (or you) starts a multi-GB `winget`, `brew`, `rustup`, `npm` or `cargo`
job in the background, nobody sees anything: background logs swallow the
progress bars (they redraw one line with `\r` and console control codes), so even
Claude ends up guessing from folder sizes. **`dl` wraps the job, reads its
progress, and writes it to a tiny JSON file. The Claude panel shows it live.**

<p align="center"><img src="docs/demo.gif" alt="dl in a terminal: an exact download, a wrapped curl, a failing command and dl list" width="90%"></p>

<table>
  <tr>
    <td width="58%"><img src="docs/panel.png" alt="The Progress pane in the Claude desktop app"></td>
    <td>
      <b>The pane</b><br>
      A card per running task (percent, size, speed, ETA, where the figures come from),
      a compact <i>Recent</i> list with ✓ / ✕ and the reason a task failed.<br><br>
      It opens by itself when a task starts. <code>/progress</code> opens it any time.<br><br>
      <b>The status line</b> under the prompt shows the newest task, and a toast pops up when it ends.
    </td>
  </tr>
</table>

<p align="center"><img src="docs/statusline.png" alt="Status line entry under the prompt" width="80%"></p>

## Features

| | |
| --- | --- |
| ⬇ **Exact downloads** | `dl <url>` counts bytes against `Content-Length`: percent, speed, ETA. Writes to `file.part`, renames when complete. |
| ▶ **Any command** | `dl run -- <cmd>` runs it in a pseudo terminal, so installers still draw their bars, and parses them: `12 MB / 50 MB`, `45%`, `[====> ] 120/480`, curl's meter, rustup, winget, brew. |
| 📡 **Estimates when there is nothing to parse** | Network bytes received (by the process tree on macOS, by the machine on Windows/Linux) and, with `--watch <dir>`, how much a folder grew. `--total 6GB` turns that into percent and ETA. Always marked as an estimate. |
| 🪟 **Transparent** | Exit code, stdin (typed or piped) and output pass through. `--no-pty` passes stdout and stderr byte for byte. |
| 🖥 **Tray / menu bar** | `dl tray`: a ring icon that fills with the progress, a tooltip, a menu of running and recent tasks (click to reveal the file), system notifications. Windows tray, macOS menu bar (with the percent beside the icon). |
| ⏱ **Stall watch** | A download that gets no data for 30 s fails with a clear error instead of hanging. `--stall 0` waits forever, `--retries 3` resumes where it stopped. Stalled tasks show orange in the panel and tray. |
| 🔔 **Toasts** | `✓ ubuntu.iso finished · 5.0 GB · 3 min` / `✕ npm install failed · exit code 1`. |
| 🧹 **Self-cleaning** | Atomic writes, finished tasks expire after 24 h, a killed wrapper is marked failed. |
| 🔒 **Local only** | Nothing leaves your machine. No daemon, no network calls besides the download itself. |
| 📄 **Open format** | One JSON file per task, [documented](docs/FORMAT.md), ready for a tray or phone widget. |

## How it works

```mermaid
flowchart LR
  A["dl &lt;url&gt;<br>dl run -- winget …"] -->|every 0.5 s, atomic| B[("tasks/&lt;id&gt;.json<br>%LOCALAPPDATA%\progress<br>~/Library/Application Support/progress")]
  B -->|polls every 1 s| C["Claude mod<br>progress-panel"]
  C --> D[Pane]
  C --> E[Status line]
  C --> F[Toast on finish / fail]
  B -->|polls every 1 s| G["dl tray<br>Windows tray · macOS menu bar"]
```

## Install

### 1. `dl`

**Windows** (PowerShell)

```powershell
git clone https://github.com/anarchangeldev/cc-progress-widget $env:USERPROFILE\cc-progress-widget
powershell -ExecutionPolicy Bypass -File $env:USERPROFILE\cc-progress-widget\scripts\install.ps1
```

Puts `dl.exe` in `%LOCALAPPDATA%\Programs\dl` and adds it to your user PATH.

**macOS / Linux**

```sh
git clone https://github.com/anarchangeldev/cc-progress-widget ~/cc-progress-widget
sh ~/cc-progress-widget/scripts/install.sh
```

Puts `dl` in `~/.local/bin`. It prints the PATH line to add if needed; it does not edit your shell profile.

Both scripts download the binary of the latest release and fall back to
`cargo build --release` (`-FromSource` / `DL_FROM_SOURCE=1` forces a build).

### 2. Tray / menu bar (optional)

```sh
dl tray              # start it in the background
dl tray --autostart  # and start it at every login (--no-autostart undoes it)
dl tray --stop
```

Autostart writes one entry: `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\dl-tray`
on Windows, `~/Library/LaunchAgents/com.github.anarchangeldev.dl-tray.plist` on macOS.
On Windows 11 a new tray icon starts in the overflow (^): drag it to the taskbar to keep it in view.

### 3. The Claude panel

In the **Claude desktop app**: click **+** next to the prompt box → **Plugins** →
**Add marketplace** `anarchangeldev/cc-progress-widget` → **Add plugin** `progress-panel`.

In a **Claude Code terminal session**:

```
/plugin install progress-panel --marketplace anarchangeldev/cc-progress-widget
```

or from a shell: `claude plugin install progress-panel --marketplace anarchangeldev/cc-progress-widget`.

A new session (or `/reload-plugins`) loads it. Installing adds the plugin and the
marketplace to `~/.claude/settings.json`. The plugin only reads the status folder.

## Use

```sh
dl https://fsn1-speed.hetzner.com/100MB.bin                 # exact progress
dl https://example.com/big.iso -o ~/Downloads/big.iso
dl --limit 5MB --retries 3 https://example.com/big.iso   # cap the speed, resume after drops
dl --stall 0 https://slow.example.com/file               # never give up on a quiet server

dl run -- winget install --id Git.Git -e                     # installers
dl run -- brew install ffmpeg
dl run -- cargo install ripgrep

dl run --label "VS Build Tools" --watch "C:\Program Files (x86)\Microsoft Visual Studio" --total 6GB -- vs_buildtools.exe --passive

dl list        # tasks on this device
dl dir         # where the status files are
dl clean       # remove old finished tasks now
```

<details>
<summary><b>Is <code>dl run</code> transparent?</b></summary>

With a terminal, yes: you see exactly what the command draws, and you can type
into it. The exit code is always the command's, and piped input reaches it
(`echo y | dl run -- …`).

Two things differ when the output goes to a pipe or a file: a pseudo terminal
merges stderr into stdout, and progress redraws are thinned to one line per 5 s
so logs stay readable. When a script needs the exact output, use
`dl run --no-pty -- …`: stdout and stderr are passed byte for byte to their own
streams. (Progress is then read only from what the command prints when it is not
on a terminal.)
</details>

<details>
<summary><b>Tip: let Claude use it</b></summary>

Add a line like this to your `CLAUDE.md`:

> Run long downloads and installs through `dl` (`dl <url>`, `dl run -- <command>`) so their progress shows in the Progress pane.
</details>

<details>
<summary><b>Settings</b></summary>

| Variable | Default | Meaning |
| --- | --- | --- |
| `PROGRESS_DIR` | per-OS folder, see [FORMAT.md](docs/FORMAT.md) | Where status files go (set it for both `dl` and Claude). |
| `PROGRESS_KEEP_HOURS` | `24` | Finished task files older than this are removed. |
</details>

<details>
<summary><b>Uninstall</b></summary>

- `dl`: delete `%LOCALAPPDATA%\Programs\dl` (and its PATH entry) or `~/.local/bin/dl`.
- Status files: `dl dir` shows the folder; delete it.
- Tray: `dl tray --no-autostart` and `dl tray --stop`.
- Panel: `/plugin uninstall progress-panel`, or remove it under **+** → **Plugins**.
</details>

## Status format

Any program can read the progress: one small JSON file per task, written atomically.
See **[docs/FORMAT.md](docs/FORMAT.md)**.

## Roadmap

- [x] `dl` wrapper for Windows, macOS, Linux
- [x] Claude panel, status line, toasts
- [x] Tray (Windows) / menu bar (macOS) widget
- [ ] Phone widget, opt-in and private

## Build

```sh
cd dl
cargo test
cargo build --release   # target/release/dl(.exe)
```

## License

[MIT](LICENSE)
