# Progress status format (v1)

Every task tracked by `dl` is one JSON file. Anything that wants to show
progress (the Claude desktop panel, a tray/menu bar widget, a phone widget)
only needs to read these files. No daemon, no socket.

## Where

| OS      | Folder                                              |
| ------- | --------------------------------------------------- |
| Windows | `%LOCALAPPDATA%\progress\tasks\`                    |
| macOS   | `~/Library/Application Support/progress/tasks/`     |
| Linux   | `$XDG_STATE_HOME/progress/tasks/` or `~/.local/state/progress/tasks/` |

`PROGRESS_DIR` overrides the base folder (the files then go to `$PROGRESS_DIR/tasks/`).
`dl dir` prints the base folder.

File name: `<id>.json`. Files starting with `.` and ending in `.tmp` are
writes in progress: ignore them.

## Writing rules

- The writer updates the file every **0.5 s** while the task runs, and once more
  when it ends.
- Each write goes to `.<id>.json.tmp` in the same folder and is then renamed over
  `<id>.json`, so a reader never sees half a file. (On Windows a rename can fail
  for a moment while a reader holds the file open; the writer retries.)
- Readers should still tolerate a parse error (skip the file until the next poll).
- `dl` removes task files whose `updated_ms` is older than `PROGRESS_KEEP_HOURS`
  (default 24) every time it starts, and on `dl clean`.

## Fields

| Field | Type | Meaning |
| --- | --- | --- |
| `v` | number | Format version, `1`. |
| `id` | string | Unique, sortable by start time: `YYYYMMDDhhmmssmmm-<pid hex>`. |
| `label` | string | Human name (file name, or the command line, or `--label`). |
| `kind` | `"download"` \| `"command"` | Plain download or wrapped command. |
| `command` | string[] \| null | argv of a wrapped command. |
| `url` | string \| null | URL of a download. |
| `output_path` | string \| null | Where a download is saved. |
| `cwd` | string \| null | Working directory of the wrapper. |
| `host` | string | Device name (hostname). |
| `os` | string | `windows`, `macos`, `linux`. |
| `pid` | number | PID of the `dl` process. |
| `started_at` / `updated_at` / `finished_at` | string (RFC 3339, UTC) | Times; `finished_at` is null while running. |
| `started_ms` / `updated_ms` | number | The same as Unix milliseconds (easier to compare). |
| `progress_ms` | number \| null | When `bytes_done` or `percent` last changed. A running task whose `updated_ms - progress_ms` grows is **stalled**: the wrapper lives, but no data comes. (Added in 0.1.3; absent in older files.) |
| `state` | `"running"` \| `"done"` \| `"failed"` | `failed` includes non-zero exit, network errors and Ctrl-C. |
| `bytes_total` | number \| null | Size when known. |
| `bytes_done` | number \| null | Bytes so far (see `source`). |
| `speed_bps` | number \| null | Bytes per second, smoothed. |
| `eta_s` | number \| null | Seconds left, when it can be computed. |
| `percent` | number \| null | 0–100. |
| `source` | string | Where the figures come from, see below. |
| `estimate` | object \| null | Raw estimates for wrapped commands, see below. |
| `last_line` | string \| null | Last line the command printed (control codes removed, max 300 chars). |
| `exit_code` | number \| null | Exit code when finished (`130` for Ctrl-C). |
| `error` | string \| null | Error text when `failed`. |

### `source`

| Value | Meaning |
| --- | --- |
| `exact` | A plain download: bytes counted by `dl` itself against `Content-Length`. |
| `output` | Parsed from the command's own progress output (`12 MB / 50 MB`, `45%`, `[====>  ] 120/480`, curl's meter, …). For multi-step installers this is the *current step*. |
| `estimate` | Nothing usable was printed; `bytes_done` is the watched-folder growth or the network bytes received, `speed_bps` the network rate. Show it as an estimate. `percent`/`eta_s` exist only if `--total` was given. |
| `none` | Nothing known yet. |

### `estimate`

| Field | Meaning |
| --- | --- |
| `net_bytes` | Bytes received since the task started. |
| `net_bps` | Current receive rate. |
| `net_scope` | `process-tree` (macOS, via `nettop`: only the command and its children) or `system` (all interfaces of the machine: Windows and Linux, where per-process counters need admin rights). |
| `watch_path` | Path given with `--watch`. |
| `watch_bytes` | Growth of that path since start. |

## Staleness

- `state: "running"` and `updated_ms` more than ~30 s old: the wrapper is paused
  or was killed. `dl` marks such tasks `failed` ("dl stopped before the task
  ended") once their `pid` is gone, the next time any `dl` starts.
- `state: "running"`, fresh `updated_ms`, but `updated_ms - progress_ms` over
  ~20 s: the transfer is stalled. Downloads fail after `--stall` seconds
  (default 30) with `error: "stalled: no data for 30 s"`; wrapped commands are
  never killed for being quiet.

## Example

```json
{
  "v": 1,
  "id": "20261228185718000-604",
  "label": "cf100.bin",
  "kind": "download",
  "url": "https://speed.cloudflare.com/__down?bytes=100000000",
  "output_path": "C:\\Users\\me\\Downloads\\cf100.bin",
  "host": "my-pc",
  "os": "windows",
  "pid": 1540,
  "started_at": "2026-12-28T18:57:18.000Z",
  "updated_at": "2026-12-28T18:57:30.509Z",
  "finished_at": null,
  "started_ms": 1798484238000,
  "updated_ms": 1798484250509,
  "state": "running",
  "bytes_total": 100000000,
  "bytes_done": 41200000,
  "speed_bps": 3400000.0,
  "eta_s": 17.3,
  "percent": 41.2,
  "source": "exact",
  "estimate": null,
  "last_line": null,
  "exit_code": null,
  "error": null
}
```

## For later consumers

- **Tray / menu bar widget**: poll the folder every 1–2 s (or watch it), show the
  newest running task, notify on a `running` → `done`/`failed` change.
- **iPhone widget / push**: the files are per device. A small uploader can push
  each changed file (they are small and self-contained, with `host`) to a shared
  store; the phone side then needs nothing but this format.
