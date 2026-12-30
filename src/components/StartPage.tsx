import React, { useState } from 'react'
import { ArrowRight, BookOpen, FileInput, FolderInput, FolderOpen, History } from 'lucide-react'
import './StartPage.css'

interface Props {
  onCreate: (name: string) => void
  onImportLakebook: () => void
  onPickFolder: () => void
  onImportFolder: () => void
  onRecover: () => void
}

export default function StartPage({ onCreate, onImportLakebook, onPickFolder, onImportFolder, onRecover }: Props) {
  const [name, setName] = useState('个人知识库')

  function create(event: React.FormEvent<HTMLFormElement>) {
    event.preventDefault()
    if (name.trim()) onCreate(name.trim())
  }

  return (
    <main className="start">
      <form onSubmit={create}>
        <img className="symbol" src="/icon.png" width="96" height="96" alt="" draggable={false} />
        <h1>欢迎使用栖墨</h1>
        <p>创建知识库，或直接打开这台 Mac 上的 Markdown 文件夹。</p>
        <label htmlFor="book-name">知识库名称</label>
        <div className="field">
          <BookOpen size={17} />
          <input
            id="book-name"
            value={name}
            onInput={(event) => setName(event.currentTarget.value)}
            placeholder="输入知识库名称"
            maxLength={200}
            required
            onFocus={(event) => event.currentTarget.select()}
          />
        </div>
        <button className="primary" disabled={!name.trim()}>
          新建知识库
          <ArrowRight size={16} />
        </button>
        <div className="sources">
          <button type="button" className="small-button" onClick={() => onImportLakebook()}>
            <FileInput />
            导入语雀 Lakebook
          </button>
          <button type="button" className="small-button" onClick={onPickFolder}>
            <FolderOpen />
            打开文件夹
          </button>
          <button type="button" className="small-button" onClick={() => onImportFolder()}>
            <FolderInput />
            导入文件夹
          </button>
          <button type="button" className="small-button" onClick={() => onRecover()}>
            <History />
            从备份恢复
          </button>
        </div>
      </form>
    </main>
  )
}
