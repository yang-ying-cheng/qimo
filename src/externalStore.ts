import { useSyncExternalStore } from 'react'

// Native events and Lake callbacks can update these values outside the React tree.
export function externalStore<T>(initial: T) {
  let value = initial
  const listeners = new Set<() => void>()
  const get = () => value

  function subscribe(listener: () => void) {
    listeners.add(listener)
    return () => {
      listeners.delete(listener)
    }
  }

  function set(next: T) {
    if (Object.is(value, next)) return
    value = next
    listeners.forEach((listener) => listener())
  }

  return { get, set, subscribe, useValue: () => useSyncExternalStore(subscribe, get) }
}
