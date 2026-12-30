import React, { useCallback, useEffect, useRef, useState } from 'react'
import { ListChecks, X } from 'lucide-react'
import { batchRequest, manageSelection, type BatchAction, type BatchOptions, type BatchScope } from '../batch'
import { noteKey, type Note } from '../note'

type Selection = { all: boolean; items: Map<string, Note> }
type RangeReader = (start: number, end: number) => Promise<Note[]>
const empty = (all = false): Selection => ({ all, items: new Map() })

export function useBatchSelection(scope: BatchScope, read: RangeReader, fail: (reason: unknown) => void) {
  const [state, setState] = useState<Selection>()
  const anchor = useRef<number>()
  const generation = useRef(0)
  const active = !!state
  const hasItems = !!(state?.all || state?.items.size)

  const reset = useCallback(() => {
    generation.current++
    anchor.current = undefined
    setState(undefined)
  }, [])

  useEffect(() => {
    reset()
    window.addEventListener('qimo-batch-changed', reset)
    return () => {
      generation.current++
      window.removeEventListener('qimo-batch-changed', reset)
    }
  }, [scope.baseId, scope.folderId, reset])

  const all = useCallback((value = true) => {
    generation.current++
    anchor.current = undefined
    setState(empty(value))
  }, [])

  useEffect(() => {
    if (!active) return
    // Entering multi-select replaces its toolbar button, so focus can be on
    // the body until the first row click.
    function keyboard(event: KeyboardEvent) {
      if (event.target !== document.body || batchRequest.get()) return
      if (event.key === 'Escape') reset()
      else if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === 'a') {
        event.preventDefault()
        all()
      }
    }
    window.addEventListener('keydown', keyboard)
    return () => window.removeEventListener('keydown', keyboard)
  }, [active, reset, all])

  const choose = useCallback(async (note: Note, index: number, shift = false) => {
    const current = ++generation.current
    const from = anchor.current
    if (shift && from !== undefined) {
      try {
        const range = await read(Math.min(from, index), Math.max(from, index))
        if (generation.current !== current) return
        setState((previous) => {
          const items = new Map(previous?.items)
          for (const part of range) {
            if (previous?.all) items.delete(noteKey(part))
            else items.set(noteKey(part), part)
          }
          return { all: !!previous?.all, items }
        })
      } catch (e) { fail(e) }
      return
    }
    anchor.current = index
    setState((previous) => {
      const items = new Map(previous?.items)
      if (!items.delete(noteKey(note))) items.set(noteKey(note), note)
      return { all: !!previous?.all, items }
    })
  }, [read, fail])

  function show(action?: BatchAction, options?: BatchOptions, destination?: string) {
    if (!state || !hasItems) return
    manageSelection({ ...scope, all: state.all, notes: [...state.items.values()] }, action, options, destination)
  }

  function key(event: React.KeyboardEvent) {
    if (batchRequest.get()) return
    if (event.key === 'Escape' && active) {
      event.preventDefault()
      event.stopPropagation()
      reset()
    } else if (event.key.toLowerCase() === 'a' && (event.metaKey || event.ctrlKey)) {
      event.preventDefault()
      all()
    } else if (event.key === 'Enter' && active && hasItems && event.target === event.currentTarget) {
      event.preventDefault()
      show()
    }
  }

  const controls = active ? (
    <>
      <button className="batch-all" title="包括尚未加载的文档" aria-pressed={state.all} onClick={() => all(!state.all)}>
        {state.all ? '取消全选' : '全选'}
      </button>
      <button className="batch-manage" aria-label="管理选中文档" disabled={!hasItems} onClick={() => show()}>
        管理{state.all ? state.items.size ? '（全部 − ' + state.items.size + '）' : '（全部）' : '（' + state.items.size + '）'}
      </button>
      <button className="small-button" title="退出多选" aria-label="退出多选" onClick={reset}><X size={15} /></button>
    </>
  ) : (
    <button className="small-button batch-enter" title="批量管理" aria-label="批量管理" onClick={() => all(false)}>
      <ListChecks size={16} />
    </button>
  )
  const checked = (key: string) => state && state.all !== state.items.has(key)
  return { active, checked, choose, reset, controls, key, show, hasItems }
}
