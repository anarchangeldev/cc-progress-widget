import { atom, read, update } from 'claude-code'
import type { EngineInterface, Register, Timer } from 'claude-code'

import type { Task } from '../types'

// Reads the status files the `dl` wrapper writes (docs/FORMAT.md) and shows
// them in a pane beside the chat, in the status line, and as toasts when a
// task finishes or fails.

const PANE = 'progress'
const TITLE = 'Progress'
const POLL_MS = 1000
/** Finished tasks stay listed this long. */
const KEEP_FINISHED_MS = 30 * 60 * 1000
/** A running task whose file has not changed for this long is shown as stalled. */
const STALE_MS = 30 * 1000

const tasks = atom({ plugin: 'progress-panel', key: 'tasks' } as const, [], { shape: 'tasks-1' })
const clearedBefore = atom({ plugin: 'progress-panel', key: 'clearedBefore' } as const, 0)
const dirAtom = atom({ plugin: 'progress-panel', key: 'dir' } as const, '')

type Raw = Record<string, unknown>

const num = (v: unknown): number | null => (typeof v === 'number' && Number.isFinite(v) ? v : null)
const str = (v: unknown): string | null => (typeof v === 'string' ? v : null)

function toTask(r: Raw): Task | null {
  const id = str(r.id)
  if (!id) return null
  const est = (r.estimate ?? null) as Raw | null
  return {
    id,
    label: str(r.label) ?? id,
    kind: str(r.kind) ?? 'command',
    host: str(r.host) ?? '',
    state: str(r.state) ?? 'running',
    startedMs: num(r.started_ms) ?? 0,
    updatedMs: num(r.updated_ms) ?? 0,
    bytesTotal: num(r.bytes_total),
    bytesDone: num(r.bytes_done),
    speedBps: num(r.speed_bps),
    etaS: num(r.eta_s),
    percent: num(r.percent),
    source: str(r.source) ?? 'none',
    netScope: est ? str(est.net_scope) : null,
    lastLine: str(r.last_line),
    exitCode: num(r.exit_code),
    error: str(r.error),
  }
}

function human(b: number): string {
  const u = ['B', 'KB', 'MB', 'GB', 'TB']
  let v = b
  let i = 0
  while (v >= 1000 && i < u.length - 1) {
    v /= 1000
    i += 1
  }
  return i === 0 ? `${Math.round(v)} B` : `${v.toFixed(v >= 100 ? 0 : 1)} ${u[i]}`
}

function dur(s: number): string {
  const t = Math.max(0, Math.round(s))
  const h = Math.floor(t / 3600)
  const m = Math.floor((t % 3600) / 60)
  const sec = t % 60
  const pad = (n: number) => String(n).padStart(2, '0')
  return h > 0 ? `${h}:${pad(m)}:${pad(sec)}` : `${m}:${pad(sec)}`
}

function sizeText(t: Task): string | null {
  if (t.bytesDone !== null && t.bytesTotal !== null) return `${human(t.bytesDone)} / ${human(t.bytesTotal)}`
  if (t.bytesDone !== null) return human(t.bytesDone)
  return null
}

function figures(t: Task, now: number): string {
  const parts: string[] = []
  if (t.percent !== null) parts.push(`${Math.floor(t.percent)}%`)
  const size = sizeText(t)
  if (size) parts.push(size)
  if (t.state === 'running') {
    if (t.speedBps !== null) parts.push(`${human(t.speedBps)}/s`)
    if (t.etaS !== null) parts.push(`ETA ${dur(t.etaS)}`)
    else parts.push(`${dur((now - t.startedMs) / 1000)} elapsed`)
  } else {
    parts.push(`took ${dur((t.updatedMs - t.startedMs) / 1000)}`)
  }
  return parts.join(' · ')
}

function sourceNote(t: Task): string | null {
  if (t.source === 'estimate') {
    return t.netScope === 'system' ? 'estimate: network traffic of the whole machine' : 'estimate: network traffic of the command'
  }
  if (t.source === 'output') return 'from the command output'
  return null
}

async function stateDir($: EngineInterface): Promise<string> {
  const override = await $.env.get('PROGRESS_DIR')
  if (override) return override
  const { platform } = await $.session.info()
  if (platform === 'windows') {
    const local = await $.env.get('LOCALAPPDATA')
    if (local) return `${local}\\progress`
    const profile = await $.env.get('USERPROFILE')
    return `${profile ?? 'C:'}\\AppData\\Local\\progress`
  }
  const home = (await $.env.get('HOME')) ?? ''
  if (platform === 'macos') return `${home}/Library/Application Support/progress`
  const xdg = await $.env.get('XDG_STATE_HOME')
  return `${xdg || `${home}/.local/state`}/progress`
}

export const register: Register = on => {
  // module variables start over on a reload: the first poll after one only
  // learns what exists, so no old task raises a toast
  const seen = new Map<string, string>()
  let isFirstPoll = true
  let isPolling = false
  let timer: Timer | null = null

  on('session.start', async ($, e, next) => {
    await $.command.register({
      name: 'progress',
      description: 'Show downloads and long commands tracked by dl',
    })
    const dir = await stateDir($)
    await update($, dirAtom, () => dir)
    const sep = dir.includes('\\') ? '\\' : '/'
    const tasksDir = `${dir}${sep}tasks`

    const poll = async () => {
      if (isPolling) return
      isPolling = true
      try {
        const now = await $.clock.now()
        let entries: { name: string; kind: string }[] = []
        try {
          entries = await $.fs.list(tasksDir)
        } catch {
          entries = []
        }
        const list: Task[] = []
        for (const ent of entries) {
          if (ent.kind !== 'file' || !ent.name.endsWith('.json') || ent.name.startsWith('.')) continue
          try {
            const text = await $.fs.read(`${tasksDir}${sep}${ent.name}`)
            const t = toTask(JSON.parse(text) as Raw)
            if (t) list.push(t)
          } catch {
            // being replaced right now: next poll
          }
        }
        list.sort((a, b) => a.startedMs - b.startedMs)

        let hasNewRunning = false
        for (const t of list) {
          const before = seen.get(t.id)
          if (!isFirstPoll) {
            if (before === undefined && t.state === 'running') hasNewRunning = true
            if ((before === 'running' || before === undefined) && t.state !== 'running' && now - t.updatedMs < 60_000) {
              if (t.state === 'done') {
                $.ui.toast(`✅ Done: ${t.label}${sizeText(t) ? ` (${sizeText(t)})` : ''}`, { timeoutMs: 8000 })
              } else {
                $.ui.toast(`❌ Failed: ${t.label}${t.error ? ` — ${t.error}` : ''}`, { timeoutMs: 12000 })
              }
            }
          }
          seen.set(t.id, t.state)
        }
        isFirstPoll = false

        const cut = await read($, clearedBefore)
        const shown = list.filter(
          t => t.state === 'running' || (now - t.updatedMs < KEEP_FINISHED_MS && t.updatedMs > cut),
        )
        const prev = await read($, tasks)
        if (JSON.stringify(prev) !== JSON.stringify(shown)) {
          await update($, tasks, () => shown)
        }

        const running = list.filter(t => t.state === 'running' && now - t.updatedMs < STALE_MS * 4)
        if (running.length === 0) {
          $.ui.status(undefined)
        } else {
          const t = running[running.length - 1] as Task
          const more = running.length > 1 ? ` (+${running.length - 1})` : ''
          $.ui.status(`⬇ ${t.label}: ${figures(t, now)}${more}`)
        }
        if (hasNewRunning) void $.ui.open({ id: PANE, title: TITLE })
      } finally {
        isPolling = false
      }
    }

    if (timer) timer.cancel()
    timer = $.clock.every(POLL_MS, () => {
      void poll()
    })
    void poll()

    return next(e)
  })

  on('command.run', { command: 'progress' }, async $ => {
    await $.ui.open({ id: PANE, title: TITLE })
    const list = await read($, tasks)
    const running = list.filter(t => t.state === 'running').length
    return { text: `Progress pane opened (${running} running, ${list.length - running} finished).` }
  })

  on('ui.render', { component: 'Pane', requestId: PANE }, async ($, e) => {
    const { Box, Text, Progress, Button } = $.ui.resolve(e)
    const list = await read($, tasks)
    const dir = await read($, dirAtom)
    const now = await $.clock.now()
    const ordered = [...list.filter(t => t.state === 'running'), ...list.filter(t => t.state !== 'running').reverse()]
    const finished = list.filter(t => t.state !== 'running').length

    return (
      <Box flexDirection="column" gap="md">
        {ordered.length === 0 && (
          <Box flexDirection="column" gap="sm">
            <Text dimColor>Nothing running.</Text>
            <Text dimColor>Start a download with `dl &lt;url&gt;` or wrap an installer with `dl run -- &lt;command&gt;`.</Text>
            {dir !== '' && <Text dimColor>Watching {dir}</Text>}
          </Box>
        )}
        {ordered.map(t => {
          const isStale = t.state === 'running' && now - t.updatedMs > STALE_MS
          const mark = t.state === 'done' ? '✅' : t.state === 'failed' ? '❌' : isStale ? '⏸' : '⬇'
          const note = sourceNote(t)
          const pct = t.state === 'done' && t.percent === null ? 100 : t.percent
          return (
            <Box key={t.id} flexDirection="column" gap="xs">
              <Box flexDirection="row" gap="sm">
                <Text bold>
                  {mark} {t.label}
                </Text>
                <Text dimColor>
                  {t.kind === 'download' ? 'download' : 'command'}
                  {t.host ? ` · ${t.host}` : ''}
                  {isStale ? ' · no update for ' + dur((now - t.updatedMs) / 1000) : ''}
                </Text>
              </Box>
              <Progress
                label={t.label}
                value={pct === null ? undefined : pct}
                max={100}
                valueText={figures(t, now)}
                color={t.state === 'failed' ? 'error' : t.state === 'done' ? 'success' : undefined}
              />
              {note !== null && t.state === 'running' && <Text dimColor>{note}</Text>}
              {t.state === 'failed' && (
                <Text color="error">{t.error ?? `exit code ${t.exitCode ?? '?'}`}</Text>
              )}
              {t.lastLine !== null && t.state === 'running' && <Text dimColor>{t.lastLine.slice(0, 160)}</Text>}
            </Box>
          )
        })}
        {finished > 0 && (
          <Box flexDirection="row" justifyContent="flex-end">
            <Button
              key="clear"
              label="Clear finished"
              onPress={async () => {
                const at = await $.clock.now()
                await update($, clearedBefore, () => at)
                await update($, tasks, l => l.filter(t => t.state === 'running'))
              }}
            />
          </Box>
        )}
      </Box>
    )
  })
}
