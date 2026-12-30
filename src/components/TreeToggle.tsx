import React from 'react'
import { ChevronDown, ChevronRight, ChevronsDownUp, ChevronsUpDown } from 'lucide-react'
import type { Directory } from './useDocumentTree'

export function BranchIcon({ expanded }: { expanded: boolean }) {
  return expanded ? <ChevronDown size={14} /> : <ChevronRight size={14} />
}

export default function TreeToggle({ tree }: { tree: Directory }) {
  const { expanded, expandable } = tree
  const label = expanded ? '收起全部' : '展开全部'
  return (
    <button
      className="small-button tree-toggle"
      title={label}
      aria-label={label}
      aria-expanded={expanded}
      disabled={!expandable}
      onClick={() => tree.setAll(!expanded)}
    >
      {expanded ? <ChevronsDownUp size={16} /> : <ChevronsUpDown size={16} />}
    </button>
  )
}
