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
/** ...and after this long its wrapper is taken to be gone. */
const LOST_MS = 5 * 60 * 1000
const RECENT_MAX = 8
/** A running task whose figures have not moved for this long shows as stalled. */
const NO_DATA_MS = 20 * 1000

const tasks = atom({ plugin: 'progress-panel', key: 'tasks' } as const, [], { shape: 'tasks-2' })
const clearedBefore = atom({ plugin: 'progress-panel', key: 'clearedBefore' } as const, 0)
const dirAtom = atom({ plugin: 'progress-panel', key: 'dir' } as const, '')

type Raw = Record<string, unknown>
type Phase = 'running' | 'stalled' | 'lost' | 'done' | 'failed'

const short = (s: string, n = 48) => (s.length > n ? `${s.slice(0, n - 1)}…` : s)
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
    progressMs: num(r.progress_ms),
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

/** How long the figures of a running task have not moved, by its own clock. */
function noData(t: Task): number {
  if (t.progressMs === null || t.source === 'none') return 0
  return Math.max(0, t.updatedMs - t.progressMs)
}

function phase(t: Task, now: number): Phase {
  if (t.state === 'done') return 'done'
  if (t.state !== 'running') return 'failed'
  const quiet = now - t.updatedMs
  if (quiet > LOST_MS) return 'lost'
  if (quiet > STALE_MS) return 'stalled'
  if (noData(t) > NO_DATA_MS) return 'stalled'
  return 'running'
}

// ---------- formatting ----------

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

/** 0:42, 12:05, 1:02:33 */
function clock(s: number): string {
  const t = Math.max(0, Math.round(s))
  const h = Math.floor(t / 3600)
  const m = Math.floor((t % 3600) / 60)
  const sec = t % 60
  const pad = (n: number) => String(n).padStart(2, '0')
  return h > 0 ? `${h}:${pad(m)}:${pad(sec)}` : `${m}:${pad(sec)}`
}

/** 12 s, 4 min, 2 h 5 min */
function span(s: number): string {
  const t = Math.max(0, Math.round(s))
  if (t < 60) return `${t} s`
  if (t < 3600) return `${Math.round(t / 60)} min`
  const h = Math.floor(t / 3600)
  const m = Math.round((t % 3600) / 60)
  return m > 0 ? `${h} h ${m} min` : `${h} h`
}

function ago(ms: number): string {
  return ms < 45_000 ? 'just now' : `${span(ms / 1000)} ago`
}

function sizeText(t: Task): string | null {
  if (t.bytesDone !== null && t.bytesTotal !== null) return `${human(t.bytesDone)} of ${human(t.bytesTotal)}`
  if (t.bytesDone !== null) return human(t.bytesDone)
  return null
}

/** The reason a task failed, in words. */
function failure(t: Task): string {
  const code = t.exitCode
  if (code === 130 || code === -1073741510 || t.error === 'interrupted') return 'interrupted (Ctrl+C)'
  if (t.error && !/^exit code /.test(t.error)) return t.error
  if (code === null) return 'failed'
  if (code < 0) return `exit code 0x${(code >>> 0).toString(16).toUpperCase()}`
  return `exit code ${code}`
}

function sourceNote(t: Task): string {
  if (t.source === 'estimate') {
    return t.netScope === 'system' ? 'estimate · whole-machine network traffic' : 'estimate · network traffic of the command'
  }
  if (t.source === 'output') return 'read from the command output'
  if (t.source === 'exact') return 'exact'
  return 'waiting for figures'
}

function statusFigures(t: Task, now: number): string {
  const parts: string[] = []
  if (t.percent !== null) parts.push(`${Math.floor(t.percent)}%`)
  if (t.percent === null && t.bytesDone !== null) parts.push(human(t.bytesDone))
  if (t.speedBps !== null) parts.push(`${human(t.speedBps)}/s`)
  parts.push(t.etaS !== null ? `${clock(t.etaS)} left` : clock((now - t.startedMs) / 1000))
  return parts.join(' · ')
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
              const size = t.bytesTotal ?? t.bytesDone
              const took = span((t.updatedMs - t.startedMs) / 1000)
              if (t.state === 'done') {
                $.ui.toast(`✓ ${short(t.label)} finished${size !== null ? ` · ${human(size)}` : ''} · ${took}`, { timeoutMs: 8000 })
              } else {
                $.ui.toast(`✕ ${short(t.label)} failed · ${failure(t)}`, { timeoutMs: 12000 })
              }
            }
          }
          seen.set(t.id, t.state)
        }
        isFirstPoll = false

        const cut = await read($, clearedBefore)
        const shown = list.filter(t => {
          const p = phase(t, now)
          if (p === 'running' || p === 'stalled') return true
          return now - t.updatedMs < KEEP_FINISHED_MS && t.updatedMs > cut
        })
        const prev = await read($, tasks)
        if (JSON.stringify(prev) !== JSON.stringify(shown)) {
          await update($, tasks, () => shown)
        }

        const running = list.filter(t => phase(t, now) === 'running')
        if (running.length === 0) {
          $.ui.status(undefined)
        } else {
          const t = running[running.length - 1] as Task
          const more = running.length > 1 ? ` (+${running.length - 1})` : ''
          $.ui.status(`${t.kind === 'download' ? '⬇' : '▶'} ${short(t.label, 32)} ${statusFigures(t, now)}${more}`)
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
    return { text: `Progress pane opened (${running} running, ${list.length - running} recent).` }
  })

  on('ui.render', { component: 'Pane', requestId: PANE }, async ($, e) => {
    const { Box, Text, Button } = $.ui.resolve(e)
    const list = await read($, tasks)
    const dir = await read($, dirAtom)
    const now = await $.clock.now()

    const active = list.filter(t => {
      const p = phase(t, now)
      return p === 'running' || p === 'stalled'
    })
    const recent = list
      .filter(t => !active.includes(t))
      .sort((a, b) => b.updatedMs - a.updatedMs)
      .slice(0, RECENT_MAX)
    const totalSpeed = active.reduce((s, t) => s + (phase(t, now) === 'running' ? (t.speedBps ?? 0) : 0), 0)
    const hosts = new Set(list.map(t => t.host).filter(h => h !== ''))
    const showHost = hosts.size > 1

    const card = (t: Task) => {
      const p = phase(t, now)
      const isStalled = p === 'stalled'
      const icon = t.kind === 'download' ? '⬇' : '▶'
      const pct = t.percent
      const left =
        t.etaS !== null ? `${clock(t.etaS)} left` : `${clock((now - t.startedMs) / 1000)} elapsed`
      const right = isStalled
        ? now - t.updatedMs > STALE_MS
          ? `no update for ${span((now - t.updatedMs) / 1000)}`
          : `no data for ${span(noData(t) / 1000)}`
        : [t.speedBps !== null ? `${human(t.speedBps)}/s` : null, left].filter(Boolean).join('  ·  ')
      const meta = [t.kind === 'download' ? 'Download' : 'Command', showHost ? t.host : null, sourceNote(t)]
        .filter(Boolean)
        .join('  ·  ')
      return (
        <Box
          key={t.id}
          flexDirection="column"
          gap="sm"
          padding="md"
          borderStyle="round"
          borderColor={isStalled ? 'warning' : 'promptBorder'}
        >
          <Box flexDirection="row" justifyContent="space-between" alignItems="center" gap="md">
            <Box flexShrink={1}>
              <Text weight="semibold" wrap="truncate-end">
                {icon} {t.label}
              </Text>
            </Box>
            {pct !== null && (
              <Text size="heading" weight="bold" tabular color={isStalled ? 'warning' : undefined}>
                {`${Math.floor(pct)}%`}
              </Text>
            )}
          </Box>
          <Box width="100%" height={0.3} backgroundColor="promptBorder">
            {pct !== null && (
              <Box width={`${Math.max(1, Math.min(100, Math.round(pct)))}%`} height={0.3} backgroundColor={isStalled ? 'warning' : 'suggestion'} />
            )}
          </Box>
          <Box flexDirection="row" justifyContent="space-between" gap="md">
            <Text tabular dimColor={t.source === 'estimate'}>
              {t.source === 'estimate' && t.bytesTotal === null && t.bytesDone !== null
                ? `≈ ${human(t.bytesDone)} received`
                : (sizeText(t) ?? (t.source === 'none' ? 'starting…' : ' '))}
            </Text>
            <Text tabular dimColor={!isStalled} color={isStalled ? 'warning' : undefined}>
              {right}
            </Text>
          </Box>
          <Text size="caption" dimColor>
            {meta}
          </Text>
          {t.lastLine !== null && t.kind === 'command' && (
            <Text size="caption" mono dimColor wrap="truncate-end" maxLines={1}>
              {t.lastLine}
            </Text>
          )}
        </Box>
      )
    }

    const row = (t: Task) => {
      const p = phase(t, now)
      const isOk = p === 'done'
      const icon = isOk ? '✓' : p === 'lost' ? '⚠' : '✕'
      const color = isOk ? 'success' : p === 'lost' ? 'warning' : 'error'
      const size = t.bytesTotal ?? t.bytesDone
      const detail = isOk
        ? [size !== null && size > 0 ? human(size) : null, span((t.updatedMs - t.startedMs) / 1000), ago(now - t.updatedMs)]
            .filter(Boolean)
            .join('  ·  ')
        : p === 'lost'
          ? `stopped reporting ${ago(now - t.updatedMs)}`
          : `${failure(t)}  ·  ${ago(now - t.updatedMs)}`
      return (
        <Box key={t.id} flexDirection="row" justifyContent="space-between" alignItems="center" gap="md" paddingY="xs">
          <Box flexDirection="row" gap="sm" flexShrink={1}>
            <Text color={color} weight="bold">
              {icon}
            </Text>
            <Text wrap="truncate-end">
              {t.label}
              {showHost ? ` · ${t.host}` : ''}
            </Text>
          </Box>
          <Text size="footnote" tabular dimColor={isOk} color={isOk ? undefined : color} wrap="truncate-end">
            {detail}
          </Text>
        </Box>
      )
    }

    return (
      <Box flexDirection="column" gap="lg" padding="sm">
        <Box flexDirection="row" justifyContent="space-between" alignItems="center">
          <Text size="title" weight="bold">
            {active.length > 0 ? `${active.length} running` : 'All quiet'}
          </Text>
          {totalSpeed > 0 && (
            <Text size="body" tabular dimColor>
              {human(totalSpeed)}/s
            </Text>
          )}
        </Box>

        {active.length === 0 && (
          <Box flexDirection="column" gap="sm" padding="md" borderStyle="round" borderColor="promptBorder">
            <Text dimColor>Nothing is downloading right now. Wrap a long job with dl and it shows up here:</Text>
            <Box mono flexDirection="column">
              <Text size="footnote">dl https://example.com/big.iso</Text>
              <Text size="footnote">dl run -- winget install Git.Git</Text>
            </Box>
            {dir !== '' && (
              <Text size="caption" dimColor>
                Watching {dir}
              </Text>
            )}
          </Box>
        )}

        {active.map(card)}

        {recent.length > 0 && (
          <Box flexDirection="column" gap="xs">
            <Box flexDirection="row" justifyContent="space-between" alignItems="center">
              <Text size="footnote" weight="semibold" dimColor>
                RECENT
              </Text>
              <Button
                key="clear"
                label="Clear"
                variant="secondary"
                onPress={async () => {
                  const at = await $.clock.now()
                  await update($, clearedBefore, () => at)
                  await update($, tasks, l => l.filter(t => t.state === 'running' && at - t.updatedMs <= LOST_MS))
                }}
              />
            </Box>
            {recent.map(row)}
          </Box>
        )}
      </Box>
    )
  })
}
