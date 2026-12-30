import React from 'react'
import { configure, defaults, displayProps, preferences } from '../preferences'
import './ReadingSettings.css'

function Range({ label, field, min, max, step = 1, suffix = ' px' }: {
  label: string
  field: 'width' | 'size' | 'codeSize' | 'lineHeight' | 'spacing'
  min: number
  max: number
  step?: number
  suffix?: string
}) {
  const value = preferences.useValue()[field]
  return (
    <label>
      {label}
      <input type="range" aria-label={label} min={min} max={max} step={step} value={value}
        onChange={(e) => configure({ [field]: e.currentTarget.valueAsNumber })} />
      <output>{value}{suffix}</output>
    </label>
  )
}

export function WindowSettings() {
  const values = preferences.useValue()
  return (
    <div className="reading-options">
      <h3>标签页</h3>
      <label>只有一个标签页时也显示标签栏
        <input type="checkbox" checked={values.showSingle} onChange={() => configure({ showSingle: !values.showSingle })} />
      </label>
      <label>启动时恢复上次打开的标签页
        <input type="checkbox" checked={values.restoreTabs} onChange={() => configure({ restoreTabs: !values.restoreTabs })} />
      </label>
      <h3>专注模式</h3>
      <label>保留编辑工具栏
        <input type="checkbox" checked={values.focusToolbar} onChange={() => configure({ focusToolbar: !values.focusToolbar })} />
      </label>
      <label>保留已打开的大纲
        <input type="checkbox" checked={values.focusOutline} onChange={() => configure({ focusOutline: !values.focusOutline })} />
      </label>
    </div>
  )
}

export default function ReadingSettings() {
  const values = preferences.useValue()
  function reset() {
    const { showSingle, restoreTabs, focusToolbar, focusOutline } = values
    configure({ ...defaults, showSingle, restoreTabs, focusToolbar, focusOutline })
  }
  return (
    <div className="reading-options">
      <label>正文宽度
        <select aria-label="正文宽度" value={values.widthMode} onChange={(e) => {
          const widthMode = e.target.value
          configure({ widthMode, width: ({ narrow: 680, standard: 750, wide: 900, roomy: 1080, large: 1280 } as Record<string, number>)[widthMode] || values.width })
        }}>
          <option value="narrow">窄 · 680 px</option>
          <option value="standard">标准 · 750 px</option>
          <option value="wide">宽 · 900 px</option>
          <option value="roomy">宽 · 1080 px</option>
          <option value="large">宽 · 1280 px</option>
          <option value="full">自适应窗口</option>
          <option value="custom">自定义</option>
        </select>
      </label>
      {values.widthMode === 'custom' && <Range field="width" min={600} max={1600} step={10} label="自定义宽度" />}
      <label>正文字体
        <select value={values.font} onChange={(e) => configure({ font: e.target.value })}>
          <option value="default">文档默认</option>
          <option value="system">系统字体</option>
          <option value="serif">宋体</option>
          <option value="kai">楷体</option>
          <option value="mono">等宽字体</option>
        </select>
      </label>
      <Range label="正文字号" field="size" min={14} max={24} />
      <Range label="行高" field="lineHeight" min={1.2} max={2.4} step={0.05} suffix=" 倍" />
      <Range label="额外段间距" field="spacing" min={0} max={32} />
      <label>代码字体
        <select value={values.codeFont} onChange={(e) => configure({ codeFont: e.target.value })}>
          <option value="default">文档默认</option>
          <option value="mono">系统等宽</option>
          <option value="menlo">Menlo</option>
          <option value="courier">Courier New</option>
        </select>
      </label>
      <Range label="代码字号" field="codeSize" min={12} max={22} />
      <label>Markdown 源码自动换行
        <input type="checkbox" checked={values.wrap} onChange={() => configure({ wrap: !values.wrap })} />
      </label>
      <label>图片显示
        <select value={values.images} onChange={(e) => configure({ images: e.target.value })}>
          <option value="fit">适应正文宽度</option>
          <option value="original">原始尺寸，可横向滚动</option>
        </select>
      </label>
      <label>宽表格
        <select value={values.tables} onChange={(e) => configure({ tables: e.target.value })}>
          <option value="scroll">横向滚动</option>
          <option value="fit">适应正文宽度</option>
        </select>
      </label>
      <div className="reading-sample" {...displayProps(values)}>
        <div>在栖墨里，找到适合自己的阅读节奏。</div>
        <div>段落之间留一点空白，内容更容易浏览。</div>
        <code>const width = {values.width}</code>
      </div>
      <p>应用到所有知识库和文件夹，仅改变本机显示。文档中单独设置的格式会保留。</p>
      <button onClick={reset}>恢复默认排版</button>
    </div>
  )
}
