/** One task as the panel keeps it: a subset of docs/FORMAT.md. */
export type Task = {
  id: string
  label: string
  kind: string
  host: string
  state: string
  startedMs: number
  updatedMs: number
  progressMs: number | null
  bytesTotal: number | null
  bytesDone: number | null
  speedBps: number | null
  etaS: number | null
  percent: number | null
  source: string
  netScope: string | null
  lastLine: string | null
  exitCode: number | null
  error: string | null
}

declare module 'claude-code' {
  interface PluginState {
    'progress-panel': {
      tasks: Shaped<Task[]>
      clearedBefore: number
      dir: string
    }
  }
}
