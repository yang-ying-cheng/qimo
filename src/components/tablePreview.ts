// When a long table begins above the viewport, pick up the rows under the
// grip. Avoid walking every row between the start of the table and the grip.
function firstVisibleRow(body: HTMLTableSectionElement, top: number) {
  let low = 0
  let high = body.rows.length
  while (low < high) {
    const middle = (low + high) >>> 1
    if (body.rows[middle].getBoundingClientRect().bottom <= top) low = middle + 1
    else high = middle
  }
  return low
}

// Copy the table once per drag, without Lake's interactive resize handles,
// toolbars or per-row SVG controls.
export function fillTablePreview(preview: HTMLElement, block: HTMLElement, top: number) {
  const viewport = block.querySelector<HTMLElement>('ne-table-inner-wrap')
  const table = viewport?.querySelector('table')
  if (!viewport || !table) return

  const rect = table.getBoundingClientRect()
  const visible = viewport.getBoundingClientRect()
  const edge = 13
  preview.inert = true
  preview.style.left = `${visible.left - edge}px`
  preview.style.top = `${Math.max(top, rect.top - edge)}px`
  preview.style.width = `${Math.min(visible.width, rect.width) + edge}px`
  preview.style.fontSize = getComputedStyle(table).fontSize

  const wrap = document.createElement('ne-table-wrap')
  const inner = document.createElement('ne-table-inner-wrap')
  const box = document.createElement('ne-table-box')
  const copy = table.cloneNode(false) as HTMLTableElement
  copy.removeAttribute('id')
  const columns = table.querySelector('colgroup')
  if (columns) copy.append(columns.cloneNode(true))
  const body = table.tBodies[0]
  if (body) {
    const rows = body.cloneNode(false) as HTMLTableSectionElement
    // A Lake row is at least 33px tall. More rows cannot enter the preview.
    const first = rect.top < top ? firstVisibleRow(body, top) : 0
    const limit = Math.min(body.rows.length, first + Math.ceil(window.innerHeight / 33) + 1)
    for (let i = first; i < limit; i++) rows.append(body.rows[i].cloneNode(true))
    copy.append(rows)
  }
  for (const node of copy.querySelectorAll('[id]')) node.removeAttribute('id')
  box.append(copy)
  inner.append(box)
  wrap.append(inner)
  preview.append(wrap)
  inner.scrollLeft = viewport.scrollLeft
}
