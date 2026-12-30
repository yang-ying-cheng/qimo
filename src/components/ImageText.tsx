import React, { useEffect, useLayoutEffect, useRef, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { Copy, X } from 'lucide-react'
import './ImageText.css'

interface Props {
  id: number
  onClose(): void
}

export default function ImageText({ id, onClose }: Props) {
  const dialog = useRef<HTMLDialogElement>(null)
  const field = useRef<HTMLTextAreaElement>(null)
  const [text, setText] = useState('')
  const [status, setStatus] = useState('')
  const [failed, setFailed] = useState(false)
  const [attempt, setAttempt] = useState(0)

  useLayoutEffect(() => {
    const element = dialog.current!
    element.showModal()
    return () => element.close()
  }, [])

  useEffect(() => {
    let cancelled = false
    setFailed(false)
    setStatus('正在本机识别原图…')
    invoke<string>('recognize_image_text', { id }).then(
      (result) => {
        if (cancelled) return
        setText(result)
        setStatus(result.trim() ? '' : '没有识别到文字')
      },
      (error) => {
        if (cancelled) return
        setStatus(String(error))
        setFailed(true)
      },
    )
    return () => {
      cancelled = true
    }
  }, [id, attempt])

  function copy() {
    field.current?.select()
    setStatus(document.execCommand('copy') ? '已复制' : '请按 ⌘C 复制选中文字')
  }

  return (
    <dialog
      ref={dialog}
      className="image-text"
      aria-label="提取图片文字"
      onCancel={(event) => {
        event.preventDefault()
        onClose()
      }}
    >
      <header>
        <strong>提取图片文字</strong>
        <button className="small-button" aria-label="关闭文字识别" onClick={onClose}>
          <X />
        </button>
      </header>
      {text && <textarea ref={field} value={text} aria-label="识别结果" readOnly />}
      <footer>
        <span role="status">{status}</span>
        {failed && (
          <button className="small-button" onClick={() => setAttempt(attempt + 1)}>
            重试
          </button>
        )}
        {text && (
          <button className="primary" onClick={copy}>
            <Copy size={15} />
            复制全部
          </button>
        )}
      </footer>
    </dialog>
  )
}
