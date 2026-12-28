# cc-progress-widget

See how far long downloads and installs have got: what is running, how big it
is, how much is done, the speed and the ETA. Works on Windows, macOS and Linux.

Two parts:

- **`dl`**: one small Rust binary that wraps a download or a command and writes
  its progress to a JSON status file ([format](docs/FORMAT.md)).
- **`progress-panel`**: a Claude Code mod that shows those files live in a pane
  beside the chat, in the status line, and as a toast when a task finishes or
  fails. It works in the Claude desktop app on Windows and macOS (and in the
  terminal).

![panel](docs/panel.png)

## Use

```sh
dl https://fsn1-speed.hetzner.com/100MB.bin                               # exact progress
dl run -- winget install --id Git.Git -e                                  # wrapped installer
dl run --label "VS Build Tools" --watch "C:\Program Files (x86)\Microsoft Visual Studio" --total 6GB -- vs_buildtools.exe --passive
dl run -- brew install ffmpeg
dl run -- cargo install ripgrep
dl list            # tasks on this device
dl dir             # where the status files are
```

`dl run` starts the command in a pseudo terminal, so installers still draw their
progress bars, and reads them: `12 MB / 50 MB`, `45%`, `[=====>  ] 120/480`,
curl's meter. When a command prints nothing usable, `dl` falls back to an
**estimate**: the network bytes received (by the command's process tree on
macOS, by the whole machine on Windows/Linux, where per-process counters need
admin rights) and, with `--watch`, how much a folder grew. `--total` gives an
estimate a percent and an ETA. The panel marks estimates as such.

The command's output still shows in your terminal. When `dl` runs without a
terminal (a background command, a log file), it writes clean lines instead and
repeats a progress line at most every 5 s, so logs stay readable.

The exit code is the command's. Ctrl-C ends the command and marks the task failed.
Input reaches the command too, typed or piped (`echo y | dl run -- …`).

**Is it transparent?** With a terminal, yes: you see exactly what the command
draws. Two things differ when output goes to a pipe or a file: a pseudo terminal
merges stderr into stdout, and progress redraws are thinned to one line per 5 s.
When a script needs the command's exact output, use `dl run --no-pty -- …`:
stdout and stderr are passed byte for byte to their own streams (progress is
then read only from what the command prints when it is not on a terminal).

## Install on a new device

The repo is private: the device needs `gh` signed in (`gh auth login`) and a git
credential for github.com (`gh auth setup-git`, or an SSH key).

### 1. `dl`

**Windows** (PowerShell):

```powershell
gh repo clone anarchangeldev/cc-progress-widget $env:USERPROFILE\cc-progress-widget
powershell -ExecutionPolicy Bypass -File $env:USERPROFILE\cc-progress-widget\scripts\install.ps1
```

Puts `dl.exe` in `%LOCALAPPDATA%\Programs\dl` and adds that folder to your user PATH.

**macOS / Linux**:

```sh
gh repo clone anarchangeldev/cc-progress-widget ~/cc-progress-widget
sh ~/cc-progress-widget/scripts/install.sh
```

Puts `dl` in `~/.local/bin` (it prints the PATH line to add if that folder is not
on PATH yet; it does not edit your shell profile).

Both scripts download the prebuilt binary from the latest GitHub release and
fall back to `cargo build --release` when there is none (`-FromSource` /
`DL_FROM_SOURCE=1` forces a build).

### 2. The Claude panel

At the prompt of a Claude Code terminal session:

```
/plugin install progress-panel --marketplace anarchangeldev/cc-progress-widget
```

Answer `y` to add the marketplace, then pick the user scope. From a shell:
`claude plugin install progress-panel --marketplace anarchangeldev/cc-progress-widget`.

In the desktop app, where `/plugin` does not run: click **+** next to the prompt
box, then **Plugins**, **Add marketplace** with `anarchangeldev/cc-progress-widget`,
then **Add plugin**.

The pane opens by itself when a new task starts; `/progress` opens it any time.
Installing adds the plugin and the marketplace to `~/.claude/settings.json`
(`enabledPlugins`, `extraKnownMarketplaces`). The plugin only reads the status
folder; it sends nothing anywhere. A new session (or `/reload-plugins`) loads it.

### Uninstall

- `dl`: delete `%LOCALAPPDATA%\Programs\dl` (and its PATH entry) or `~/.local/bin/dl`.
- status files: `dl dir` shows the folder; delete it.
- panel: `/plugin uninstall progress-panel`.

## Settings

| Variable | Default | Meaning |
| --- | --- | --- |
| `PROGRESS_DIR` | per-OS folder, see [FORMAT.md](docs/FORMAT.md) | Where status files go (set it for both `dl` and Claude). |
| `PROGRESS_KEEP_HOURS` | `24` | Finished task files older than this are removed. |

## Later

The status format is meant for more readers: a tray / menu bar widget and an
iPhone widget with push on finish. See the end of [FORMAT.md](docs/FORMAT.md).

## License

MIT
