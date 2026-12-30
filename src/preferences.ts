import { externalStore } from './externalStore'

export const defaults = {
  width: 750,
  widthMode: 'standard',
  font: 'default',
  size: 16,
  lineHeight: 1.75,
  spacing: 0,
  codeFont: 'default',
  codeSize: 14,
  wrap: true,
  images: 'fit',
  tables: 'scroll',
  showSingle: false,
  restoreTabs: true,
  focusToolbar: false,
  focusOutline: false,
}

const storage = 'reading-preferences'
function initial(): typeof defaults {
  try {
    const saved = JSON.parse(localStorage.getItem(storage) || '{}')
    return { ...defaults, ...saved }
  } catch {
    return defaults
  }
}

export const preferences = externalStore(initial())
export function configure(values: Partial<typeof defaults>) {
  const next = { ...preferences.get(), ...values }
  preferences.set(next)
  localStorage.setItem(storage, JSON.stringify(next))
  if (!next.restoreTabs) localStorage.removeItem('tabs.v1')
}

const fonts: Record<string, string> = {
  system: "-apple-system, BlinkMacSystemFont, 'PingFang SC', sans-serif",
  serif: "'Songti SC', 'STSong', Georgia, serif",
  kai: "'Kaiti SC', 'STKaiti', serif",
  mono: 'ui-monospace, Menlo, monospace',
  menlo: 'Menlo, monospace',
  courier: "'Courier New', monospace",
}

export function displayProps(options: typeof defaults) {
  const width = options.widthMode === 'full' ? '100%' : options.width + 'px'
  return {
    'data-width': options.widthMode,
    'data-images': options.images,
    'data-tables': options.tables,
    'data-wrap': String(options.wrap),
    'data-spacing': options.spacing || undefined,
    'data-reading-font': fonts[options.font] ? true : undefined,
    'data-reading-size': options.size !== defaults.size || undefined,
    'data-reading-line': options.lineHeight !== defaults.lineHeight || undefined,
    'data-code': options.codeFont !== 'default' || options.codeSize !== defaults.codeSize || undefined,
    style: {
      '--column-width': width,
      '--body-font': fonts[options.font],
      '--body-size': options.size + 'px',
      '--body-leading': String(options.lineHeight),
      '--body-gap': options.spacing + 'px',
      '--mono-font': fonts[options.codeFont] || fonts.mono,
      '--mono-size': options.codeSize + 'px',
    } as React.CSSProperties,
  }
}
