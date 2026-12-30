import { Channel, invoke } from '@tauri-apps/api/core'
import { externalStore } from './externalStore'
import type { DocumentOutput, ExportFormat, ExportProgress, ResourceLayout } from './types'

type Options =
  | { id: number; format: DocumentOutput }
  | { id: number; format: ExportFormat; layout: ResourceLayout }

interface Status {
  progress: ExportProgress
  mode: 'running' | 'confirm' | 'stopping'
  error?: string
}

export type ExportTask = ReturnType<typeof createTask>

function createTask(taskId: number, name: string, options: Options, progress: ExportProgress) {
  const status = externalStore<Status>({ progress, mode: 'running' })

  function toggleConfirmation() {
    const { mode, progress } = status.get()
    if (mode === 'stopping') return
    status.set({ progress, mode: mode === 'running' ? 'confirm' : 'running' })
  }

  async function stop() {
    const current = status.get()
    if (current.mode !== 'confirm') return
    status.set({ ...current, mode: 'stopping' })
    try {
      // The original export command owns cleanup and closes the dialog.
      await invoke('cancel_export', { taskId })
    } catch (error) {
      status.set({ progress: status.get().progress, mode: 'running', error: String(error) })
    }
  }

  return {
    name,
    format: options.format,
    book: 'layout' in options,
    useStatus: status.useValue,
    update: (progress: ExportProgress) => status.set({ ...status.get(), progress }),
    toggleConfirmation,
    stop,
  }
}

let nextTaskId = 0

export async function runExport<T>(
  name: string,
  options: Options,
  onStart: (task: ExportTask) => void,
) {
  const taskId = ++nextTaskId
  let task: ExportTask | undefined
  const onProgress = new Channel<ExportProgress>((progress) => {
    if (options.format === 'print') return
    if (task) return task.update(progress)
    // A dismissed file picker never starts a worker or opens a progress dialog.
    task = createTask(taskId, name, options, progress)
    onStart(task)
  })
  try {
    const command = 'layout' in options ? 'export_book' : 'export_document'
    return await invoke<T>(command, { ...options, taskId, onProgress })
  } finally {
    onProgress.onmessage = () => {}
  }
}
