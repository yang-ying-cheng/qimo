// Keep the Cocoa window and Finder launch tests separate. Run one headless
// WebKit at a time so a full regression run doesn't compete with the desktop.
import { execFileSync } from 'node:child_process'

const suites = [
  'workspace', 'shortcuts', 'search', 'discovery', 'tabs', 'references', 'batch',
  'publication', 'editor-switch', 'folders', 'book-home', 'updates', 'autosave',
  'lake-editor', 'image-tools', 'blocks', 'import-ui', 'offline',
]
const env = { ...process.env }
delete env.PWDEBUG
for (const suite of suites) {
  console.log('Testing', suite)
  execFileSync(process.execPath, ['tests/' + suite + '.mjs'], { env, stdio: 'inherit' })
}
