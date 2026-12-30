import { createElement } from 'react'
import App from './App'
import './workspace.css'

const root = window.ReactDOM.createRoot(document.getElementById('app')!)
// Start the first local read in the same turn as the initial mount.
window.ReactDOM.flushSync(() => root.render(createElement(App)))
