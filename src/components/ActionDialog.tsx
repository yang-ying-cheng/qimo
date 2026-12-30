import React, { useLayoutEffect, useRef, useState } from 'react'

interface Props {
  label: string
  name?: string
  text?: string
  danger?: boolean
  onCancel: () => void
  onConfirm: (name: string) => void
}

export default function ActionDialog({ label, name, text, danger, onCancel, onConfirm }: Props) {
  const input = useRef<HTMLInputElement>(null)
  const cancel = useRef<HTMLButtonElement>(null)
  const [answer, setAnswer] = useState(name ?? '')

  useLayoutEffect(() => {
    if (input.current) {
      input.current.focus()
      input.current.select()
    } else cancel.current?.focus()
  }, [])

  return (
    <div
      className="scrim"
      onClick={(event) => {
        if (event.target === event.currentTarget) onCancel()
      }}
    >
      <form
        className="confirm"
        role="dialog"
        aria-modal="true"
        aria-labelledby="dialog-title"
        onSubmit={(event) => {
          event.preventDefault()
          onConfirm(answer.trim())
        }}
      >
        <h3 id="dialog-title">{label}</h3>
        {name !== undefined ? (
          <input
            ref={input}
            value={answer}
            onInput={(event) => setAnswer(event.currentTarget.value)}
            aria-label="名称"
            maxLength={200}
            required
          />
        ) : (
          <p>{text}</p>
        )}
        <footer>
          <button ref={cancel} type="button" className="small-button" onClick={() => onCancel()}>
            取消
          </button>
          <button
            className={danger ? 'primary destructive' : 'primary'}
            disabled={name !== undefined && !answer.trim()}
          >
            {danger ? label : '确定'}
          </button>
        </footer>
      </form>
    </div>
  )
}
