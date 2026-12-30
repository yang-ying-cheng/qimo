import { Channel, invoke, isTauri } from '@tauri-apps/api/core'
import { version as buildVersion } from '../package.json'
import { externalStore } from './externalStore'

interface Release {
  version: string
  notes: string
  size: number
}

interface Status {
  version: string
  automatic: boolean
  phase: 'idle' | 'checking' | 'current' | 'unavailable' | 'available' | 'downloading' | 'saving' | 'installing' | 'failed'
  release?: Release
  error: string
  confirmCancel: boolean
}

type Progress = { received: number; total: number }
const project = 'https://github.com/yang-ying-cheng/qimo'
const message = (error: unknown) => error instanceof Error ? error.message : String(error)
const day = 24 * 60 * 60 * 1000

export type Updates = ReturnType<ReturnType<typeof createUpdates>['useView']>

export function createUpdates(
  canUpdate: () => boolean,
  exclusive: (job: () => Promise<void>) => void,
  save: () => Promise<void>,
  notify: (error: unknown) => void,
) {
  const status = externalStore<Status>({
    version: buildVersion,
    automatic: localStorage.getItem('autoUpdate') === 'true',
    phase: 'idle',
    confirmCancel: false,
    error: '',
  })
  // Download ticks only repaint the progress bar, never the active note or tree.
  const progress = externalStore({ received: 0, total: 0, speed: 0 })
  const patch = (change: Partial<Status>) => status.set({ ...status.get(), ...change })
  let requestedVersion = false
  let stopping: Promise<boolean> | undefined
  let resume: (() => void) | undefined

  function openSettings() {
    if (requestedVersion || !isTauri()) return
    requestedVersion = true
    void invoke<string>('current_version')
      .then((version) => patch({ version }))
      .catch(() => { requestedVersion = false })
  }

  async function check(automatic = false) {
    const { phase } = status.get()
    if (!['idle', 'current', 'unavailable'].includes(phase)) return
    if (automatic) {
      const elapsed = Date.now() - Number(localStorage.getItem('lastUpdateCheck'))
      if (!status.get().automatic || (elapsed >= 0 && elapsed < day)) return
    } else if (!canUpdate()) return

    try {
      localStorage.setItem('lastUpdateCheck', String(Date.now()))
    } catch {
      // Do not run an automatic check if the daily limit cannot be persisted.
      if (automatic) return
    }
    patch({ phase: 'checking', error: '' })
    try {
      const release = await invoke<Release | null>('check_update')
      // A late response must never interrupt editing, a backup or another panel.
      const silent = automatic || !canUpdate()
      patch({
        release: release ?? undefined,
        phase: silent ? 'idle' : release ? 'available' : 'current',
      })
    } catch (error) {
      patch(automatic ? { phase: 'idle' } : { phase: 'unavailable', error: message(error) })
    }
  }

  function onDismiss() {
    const { phase, confirmCancel } = status.get()
    if (phase === 'downloading') {
      if (stopping) return
      patch({ confirmCancel: !confirmCancel })
      if (confirmCancel) resume?.()
    } else if (phase === 'available' || phase === 'failed') {
      patch({ phase: 'idle', error: '' })
    }
  }

  function onCancel() {
    if (stopping || !status.get().confirmCancel) return
    stopping = invoke('cancel_update').then(() => true, () => false)
    resume?.()
  }

  async function install(release: Release) {
    stopping = undefined
    patch({ phase: 'downloading', confirmCancel: false, error: '' })
    progress.set({ received: 0, total: release.size, speed: 0 })
    const start = performance.now()
    const onProgress = new Channel<Progress>((event) => {
      if (stopping) return
      progress.set({
        ...event,
        speed: event.received * 1000 / Math.max(1, performance.now() - start),
      })
    })
    const version = release.version
    try {
      await invoke('download_update', { version, onProgress })
      // Completion can race with the confirmation prompt. Never silently accept it.
      if (!stopping && status.get().confirmCancel)
        await new Promise<void>((resolve) => { resume = resolve })
      if (stopping) return
      patch({ phase: 'saving' })
      await save()
      patch({ phase: 'installing' })
      await invoke('install_update', { version })
    } catch (error) {
      if (stopping) return
      if (status.get().phase !== 'downloading') await invoke('cancel_update').catch(notify)
      patch({ phase: 'failed', confirmCancel: false, error: message(error) })
    } finally {
      onProgress.onmessage = () => {}
      resume = undefined
      // Do not release the workspace until both IPC calls have completed.
      if (stopping) {
        if (!(await stopping)) await invoke('cancel_update').catch(notify)
        patch({ phase: 'idle', confirmCancel: false })
      }
    }
  }

  return {
    openSettings,
    leaveSettings: onDismiss,
    start() {
      if (!isTauri() || !status.get().automatic) return
      const timer = window.setTimeout(() => void check(true), 15_000)
      return () => window.clearTimeout(timer)
    },
    interceptClose() {
      const { phase, confirmCancel } = status.get()
      if (phase === 'downloading' && !confirmCancel) onDismiss()
      return phase === 'downloading' || phase === 'saving' || phase === 'installing'
    },
    useView(busy: boolean) {
      const view = status.useValue()
      return {
        ...view,
        busy,
        modal: ['available', 'downloading', 'saving', 'installing', 'failed'].includes(view.phase),
        useProgress: progress.useValue,
        onAutomatic(automatic: boolean) {
          try {
            localStorage.setItem('autoUpdate', String(automatic))
            patch({ automatic })
          } catch {
            notify('无法保存自动检查更新设置，请检查本地存储空间')
          }
        },
        onCheck: () => check(),
        onLink: (path: '' | '/releases') => invoke('open_url', { url: project + path }).catch(notify),
        onInstall() {
          const { release, phase } = status.get()
          if (canUpdate() && release && (phase === 'available' || phase === 'failed'))
            exclusive(() => install(release))
        },
        onDismiss,
        onCancel,
      }
    },
  }
}
