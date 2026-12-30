import type * as React from 'react'
import type * as ReactDOM from 'react-dom'
import type * as ReactClient from 'react-dom/client'

declare global {
  interface Window {
    React: typeof React
    ReactDOM: typeof ReactDOM & typeof ReactClient
  }
}

declare module 'react' {
  interface HTMLAttributes<T> {
    // React 18 forwards inert as a string attribute. Presence means true.
    inert?: ''
  }
}

// index.html loads these two local UMD scripts before Lake and the app entry.
// Re-export the very same functions for the ES module imports in the workspace.
export default window.React
export const {
  createElement,
  createRef,
  forwardRef,
  memo,
  lazy,
  Suspense,
  Fragment,
  useCallback,
  useEffect,
  useImperativeHandle,
  useLayoutEffect,
  useMemo,
  useReducer,
  useRef,
  useState,
  useSyncExternalStore,
} = window.React
