import React, { useState, useCallback, useEffect, useMemo, useRef } from 'react'
import {
  ArrowLeft,
  CheckCircle2,
  ExternalLink,
  FilePenLine,
  FileText,
  FolderOpen,
  ListTree,
  Focus,
  Link2,
  Search,
  History,
  PanelLeft,
  Settings2,
  X,
} from 'lucide-react'
import { currentNote } from './note'
import { newFile, batchRequest } from './batch'
import { useSearchIndex } from './search'
import { preferences, displayProps } from './preferences'
import TabStrip from './components/TabStrip'
import { ReferenceTools } from './components/References'
import KnowledgeNetwork from './components/KnowledgeNetwork'
import BatchDialog from './components/BatchDialog'
import './focus.css'
import LibrarySidebar from './components/LibrarySidebar'
import BookHome from './components/BookHome'
import BookIcon, { BookIconDialog } from './components/BookIcon'
import { useDocumentTrees } from './components/useDocumentTree'
import WorkspacePanel from './components/WorkspacePanel'
import { UpdateDialog } from './components/UpdateSettings'
import DocumentStage from './components/DocumentStage'
import DocumentActions, { DocumentActionButtons, type DocumentPanel } from './components/DocumentActions'
import MoveDocument from './components/MoveDocument'
import MarkdownPage from './components/MarkdownPage'
import ImagePreview from './components/ImagePreview'
import StartPage from './components/StartPage'
import ActionDialog from './components/ActionDialog'
import ImportDialog from './components/ImportDialog'
import { ExportDialog } from './components/BookExport'
import ExportProgressDialog from './components/ExportProgressDialog'
import { useWorkspace } from './useWorkspace'
import { hint, useBindings } from './shortcuts'
import { useWindow } from './useWindow'
import { pageUrl, returnToNote, visitPage } from './pageLinks'
import type { ImageGallery } from './lakeImages'

export default function App() {
  const [iconId, setIconId] = useState<number>()
  const [preview, setPreview] = useState<ImageGallery>()
  const [docSide, setDocSide] = useState<{ id: number; panel: DocumentPanel }>()
  const [focusMode, setFocusMode] = useState(false)
  const [network, setNetwork] = useState<{ returnFocus: HTMLElement | null }>()
  const config = preferences.useValue()
  const batch = batchRequest.useValue()
  const [notice, setNotice] = useState('')
  const notifyTimer = useRef(0)
  const notify = useCallback((message: unknown) => {
    setNotice(message instanceof Error ? message.message : String(message))
    window.clearTimeout(notifyTimer.current)
    notifyTimer.current = window.setTimeout(() => setNotice(''), 5500)
  }, [])
  useEffect(() => () => window.clearTimeout(notifyTimer.current), [])

  const {
    workspace,
    home,
    blank,
    homeView,
    book,
    panel,
    panelVersion,
    question,
    importStatus,
    exportRequest,
    exporting,
    importingFolder,
    folders,
    loaded,
    busy,
    progress,
    editorGroup,
    title,
    published,
    hasDraft,
    moving,
    active,
    body,
    reading,
    status,
    state,
    navigating,
    actions,
  } = useWorkspace(notify)
  const updates = actions.updates.useView(busy)
  const { current: folder, file } = folders
  useSearchIndex(folders.roots, folder?.id)
  const note = currentNote.useValue()
  const { active: tabKey } = actions.tabs.state.useValue()
  const showDoc = active && !home && !folder && !blank
  const focused = focusMode && !!(showDoc || file)
  const showLinks = !!network && !!note
  const tab = actions.tabs.find(tabKey)
  useEffect(() => {
    if (loaded && !note && !busy) {
      setFocusMode(false)
      setNetwork(undefined)
    }
  }, [note, loaded, busy])
  const previewing = file ? !file.editing : !!showDoc && reading
  const side = !focused && showDoc && reading && docSide?.id === active.id ? docSide.panel : undefined
  useEffect(() => {
    if (docSide && !side) setDocSide(undefined)
  }, [docSide, side])
  const iconBook = iconId === undefined ? undefined : workspace.books.find((b) => b.id === iconId)
  const url = pageUrl.useValue()
  // Let the outgoing editor receive a late composition commit while navigating.
  const blocked =
    showLinks || batch || (busy && !navigating) || panel || updates.modal || question || preview || url || importStatus || exportRequest || iconBook || moving
  const { theme, setTheme, outline: defaultOutline, setOutline, sidebar, setSidebar } = useWindow(
    command,
    actions.close,
    notify,
    actions.setProgress,
    previewing && !blocked && !navigating,
  )
  const outline = (!focused || config.focusOutline) && (tab?.outline ?? defaultOutline)
  const directories = useDocumentTrees(workspace, notify)
  const folderNav = useMemo(() => ({
    roots: folders.roots,
    current: folder,
    file: file?.path,
    onPick: actions.pickFolder,
    onSelect: actions.selectFolder,
    onRemove: actions.removeFolder,
    onImport: actions.importFolder,
    onOpenFile: actions.openFile,
    onFail: notify,
    subscribe: actions.subscribeFolder,
  }), [folders.roots, folder, file?.path, actions, notify])
  useEffect(() => {
    if (folder) setSidebar(true)
  }, [folder, setSidebar])
  useBindings()

  const tabTitle = (home ? active?.title : title) || '未命名文档'
  const docAction = previewing ? 'edit-document' : file ? 'reading' : 'publish'
  const docLabel = previewing ? '编辑' : file ? '完成' : published ? '更新' : '发布'
  const toggleSidebar = () => setSidebar((value) => !value)
  function showOutline() {
    setDocSide(undefined)
    if (tab) actions.tabs.update(tab.key, { outline: true })
    setOutline(true)
  }
  function toggleOutline() {
    if (side) showOutline()
    else {
      if (tab) actions.tabs.update(tab.key, { outline: !outline })
      setOutline(!outline)
    }
  }
  function toggleDocumentPanel(next: DocumentPanel) {
    if (!showDoc || !reading || busy) return
    if (side === next) showOutline()
    else setDocSide({ id: active.id, panel: next })
  }
  function command(id: string) {
    if (batch) return
    if (updates.modal) {
      if (id === 'escape') updates.onDismiss()
      return
    }
    if (iconBook) return
    if (moving) {
      if (id === 'escape' && !busy) actions.setMoving()
      return
    }
    if (importStatus || exportRequest || exporting) {
      if (id === 'escape') actions.closeTransfer()
      return
    }
    if (url) {
      if (id === 'escape') void returnToNote().catch(notify)
      return
    }
    if (document.querySelector('.reference-picker')) return
    if (showLinks) {
      if (id === 'references' || (id === 'escape' && !document.querySelector('.network-help')))
        setNetwork(undefined)
      return
    }
    if (id === 'escape') {
      if (question) actions.cancelAction()
      else if (preview) setPreview(undefined)
      else if (panel) actions.closePanel()
      else if (document.querySelector('.tab-popup, .search-find, .popup, [aria-modal="true"], .ne-ui-popup, .ne-ui-modal, .ne-ui-search-panel')) return
      else if (focused) setFocusMode(false)
      else if (side) showOutline()
      return
    }
    if (question || preview || busy) return
    if (panel && !['settings', 'shortcuts', 'search'].includes(id)) return
    switch (id) {
      case 'shortcuts':
      case 'settings':
      case 'recent':
      case 'trash':
      case 'search':
        actions.openPanel(id)
        break
      case 'new-tab':
      case 'close-tab':
      case 'restore-tab':
      case 'next-tab':
      case 'previous-tab':
        actions.tabCommand(id)
        break
      case 'focus':
        if (showDoc || file) setFocusMode(!focused)
        break
      case 'references':
        if (note) {
          const field = document.activeElement
          setNetwork({ returnFocus: field instanceof HTMLElement && field !== document.body ? field : null })
        }
        break
      case 'insert-note':
        if (!previewing && note) window.dispatchEvent(new Event('qimo-insert-link'))
        break
      case 'find-note':
        if (note) actions.findText()
        break
      case 'new-document':
        if (folder) return newFile(folder.id, file?.path.split('/').slice(0, -1).join('/') || '')
        actions.createDoc(null)
        break
      case 'open-folder':
        actions.pickFolder()
        break
      case 'import-folder':
        actions.importFolder()
        break
      case 'new-book':
        actions.createBook()
        break
      case 'save':
        if (file?.conflict) return notify('请先处理文件变更，或另存一份草稿')
        if ((showDoc && !reading) || file?.editing)
          void actions
            .flush()
            .then(() => notify(file ? '已保存到原文件' : '草稿已保存'))
            .catch(notify)
        break
      case 'backup':
        actions.backup()
        break
      case 'restore':
        actions.recover()
        break
      case 'sidebar':
        toggleSidebar()
        break
      case 'outline':
        toggleOutline()
        break
      case 'edit-document':
        if (previewing) actions.toggleReading()
        break
      case 'publish':
        if (showDoc && !reading) {
          setNotice('')
          actions.publishDoc()
        }
        break
      case 'reading':
        if (showDoc || file) actions.toggleReading()
    }
  }

  return (
    <>
      <div {...displayProps(config)} className={'workspace' + (focused ? ' focused' : '')}
        data-keep-tools={config.focusToolbar || undefined} inert={blocked ? '' : undefined}>
        {loaded && !book && !folder && !folders.roots.length ? (
          <StartPage
            onCreate={actions.addBook}
            onRecover={actions.recover}
            onImportLakebook={actions.importLakebook}
            onPickFolder={actions.pickFolder}
            onImportFolder={actions.importFolder}
          />
        ) : (
          <>
            {(book || folders.roots.length > 0) && (
              <LibrarySidebar
                hasUpdate={!!updates.release}
                folders={folderNav}
                visible={sidebar && !focused}
                workspace={workspace}
                activeId={active?.id ?? null}
                activeTitle={active?.title ?? ''}
                navigating={navigating}
                onOpen={actions.openDocument}
                onSwitchBook={actions.switchBook}
                onCreateBook={actions.createBook}
                onRenameBook={actions.renameBook}
                onExportBook={actions.exportBook}
                onImportLakebook={actions.importLakebook}
                onDeleteBook={actions.deleteBook}
                onMoveBook={actions.moveBook}
                onCreateDoc={actions.createDoc}
                onRenameDoc={actions.renameDoc}
                onTrashDoc={actions.removeDoc}
                onMoveDoc={actions.moveDoc}
                onPanel={actions.openPanel}
                home={home}
                directory={directories.sidebar}
                onHome={actions.openHome}
                onIcon={setIconId}
              />
            )}
            <main className="desk" inert={busy && (!navigating || progress) ? '' : undefined}>
              {!focused && <TabStrip tabs={actions.tabs}
                title={file ? file.path.split('/').pop() : showDoc ? title : undefined}
                state={file ? file.conflict || file.failed ? 'failed' : file.dirty ? 'dirty' : 'clean' : state}
                onActivate={actions.activate} onClose={actions.closeTabs} onNew={() => command('new-tab')}
                onReveal={async (target) => {
                  setSidebar(true)
                  await actions.goTo(target)
                  window.dispatchEvent(new CustomEvent('qimo-reveal-note', { detail: target }))
                }} notify={notify} />}
              {focused && <div className="focus-reveal" />}
              <header className="topline">
                <button
                  className="small-button"
                  aria-label="切换侧栏"
                  title="切换侧栏"
                  onClick={toggleSidebar}
                >
                  <PanelLeft />
                </button>
                {folder && (
                  <div className="page-tab folder-crumb" title={folder.path}>
                    <FolderOpen size={17} />
                    <span className="crumb">{folder.name}</span>
                  </div>
                )}
                {file && (
                  <div className="page-tab file-crumb" aria-current="page" title={file.path}>
                    <FileText size={15} />
                    <span className="crumb">{file.path.split('/').pop()}</span>
                  </div>
                )}
                {book && !folder && (
                  <button
                    className="page-tab book-tab"
                    aria-current={home || !active ? 'page' : undefined}
                    aria-label="查看知识库首页"
                    title={book.name}
                    onClick={() => actions.openHome(book.id)}
                  >
                    <BookIcon book={book} size={19} />
                    <span className="crumb">{book.name}</span>
                  </button>
                )}
                {active && !folder && (
                  <button
                    className="page-tab doc-tab"
                    aria-current={!home ? 'page' : undefined}
                    aria-label={'返回文档 ' + tabTitle}
                    title={tabTitle}
                    onClick={() => void actions.openDocument(active)}
                  >
                    <FileText size={15} />
                    <span className="crumb">{tabTitle}</span>
                  </button>
                )}
                <div className="actions">
                  {file?.editing && (
                    <button
                      className={'small-button save' + (file.failed || file.conflict ? ' failed' : '')}
                      title={('保存到原文件 ' + hint('save')).trim()}
                      onClick={() => command('save')}
                    >
                      {!file.dirty && !file.conflict && <CheckCircle2 />}
                      {file.conflict ? '磁盘文件已变化' : file.failed ? '保存失败，重试' : file.dirty ? '保存中…' : '已保存到原文件'}
                    </button>
                  )}
                  {showDoc && reading && hasDraft && (
                    <span className="draft-note" title="点击编辑继续上次的草稿">有未发布的修改</span>
                  )}
                  {showDoc && !reading && (
                    <button
                      className={'small-button save' + (state === 'failed' ? ' failed' : '')}
                      title={('保存草稿 ' + hint('save')).trim()}
                      onClick={() => command('save')}
                    >
                      {state === 'clean' && <CheckCircle2 />}
                      {status}
                    </button>
                  )}
                  {file?.editing && (
                    <button
                      className="small-button markdown-mode"
                      title={file.source ? '使用语雀编辑器' : '编辑 Markdown 源码'}
                      onClick={actions.toggleSource}
                    >
                      {file.source ? '富文本' : '源码'}
                    </button>
                  )}
                  {(showDoc || (file && !file.source)) && (
                    <button
                      className={'small-button' + (outline && !side ? ' selected' : '')}
                      aria-pressed={outline && !side}
                      aria-label="切换大纲"
                      title="大纲"
                      onClick={toggleOutline}
                    >
                      <ListTree />
                    </button>
                  )}
                  {(showDoc || file) && <>
                    {!previewing && <button className="small-button" title={'插入文档链接 ' + hint('insert-note')}
                      aria-label="插入文档链接" onMouseDown={(e) => e.preventDefault()} onClick={() => command('insert-note')}>
                      <Link2 />
                    </button>}
                    <button
                      className="small-button knowledge-button"
                      title={'知识网络 ' + hint('references')}
                      aria-label="知识网络"
                      aria-haspopup="dialog"
                      aria-expanded={showLinks}
                      onMouseDown={(event) => event.preventDefault()}
                      onClick={() => command('references')}
                    >
                      <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" aria-hidden="true">
                        <path d="M7 5h10M17 7 7 16m3 2h7" />
                        <circle cx="5" cy="5" r="3" fill="var(--paper)" />
                        <circle cx="19" cy="5" r="3" fill="#ffda70" />
                        <circle cx="6" cy="18" r="4" fill="var(--paper)" />
                        <circle cx="19" cy="18" r="3" fill="var(--paper)" />
                      </svg>
                      <span>知识网络</span>
                    </button>
                    <button className="small-button" aria-pressed={focused}
                      title={(focused ? '退出专注模式 ' : '专注模式 ') + hint('focus')}
                      aria-label={focused ? '退出专注模式' : '专注模式'}
                      onMouseDown={(e) => e.preventDefault()} onClick={() => command('focus')}><Focus /></button>
                  </>}
                  {(!sidebar || focused) && (
                    <button
                      className="small-button"
                      title="设置"
                      aria-label="打开设置"
                      data-update={updates.release ? true : undefined}
                      onClick={() => actions.openPanel('settings')}
                    >
                      <Settings2 />
                    </button>
                  )}
                  {(showDoc || file) && (
                    <button
                      className="primary toggle"
                      title={((showDoc && reading && hasDraft ? '继续编辑草稿' : docLabel) + ' ' + hint(docAction)).trim()}
                      onClick={() => command(docAction)}
                    >
                      {docLabel}
                    </button>
                  )}
                  {showDoc && reading && (
                    <DocumentActionButtons panel={side} onToggle={toggleDocumentPanel} />
                  )}
                </div>
              </header>
              {home && book && !folder && (
                <BookHome
                  key={book.id}
                  book={book}
                  view={homeView}
                  directory={directories.home}
                  onIcon={setIconId}
                  onRename={actions.renameBook}
                  onOpen={actions.openDocument}
                  onCreate={actions.createDoc}
                />
              )}
              {blank ? (
                <section className="empty blank-tab">
                  <button onClick={() => command('search')}><Search size={17} /> 搜索文档 <small>{hint('search')}</small></button>
                  <button onClick={() => command('recent')}><History size={17} /> 最近访问</button>
                  <button onClick={() => command('new-document')}><FilePenLine size={17} /> {folder ? '新建 Markdown 文件' : '新建文档'} <small>{hint('new-document')}</small></button>
                </section>
              ) : folder ? (
                <MarkdownPage
                  folder={folder}
                  file={file}
                  outline={outline}
                  editor={actions.markdownEditor}
                  onInput={actions.editMarkdown}
                  onComposition={actions.composeMarkdown}
                  onResolve={actions.resolveDraft}
                  onOpen={actions.openMarkdownLink}
                  onPreview={setPreview}
                  subscribe={actions.subscribeFolder}
                  onFail={notify}
                />
              ) : active ? (
                <DocumentStage
                  key={editorGroup + '-' + reading}
                  ref={actions.editor}
                  hidden={home}
                  docId={active.id}
                  title={title}
                  body={body}
                  reading={reading}
                  outline={outline && !side}
                  sidePanel={side && (
                    <DocumentActions
                      key={side}
                      panel={side}
                      id={active.id}
                      hasDraft={hasDraft}
                      onClose={showOutline}
                      onExport={actions.exportDoc}
                      onCopy={actions.duplicateDoc}
                      onMove={() => actions.setMoving(active)}
                      onDelete={() => actions.removeDoc(active)}
                    />
                  )}
                  onTitle={actions.editTitle}
                  onChanged={actions.changed}
                  onTasksSaved={actions.tasksSaved}
                  onFail={notify}
                  onPreview={setPreview}
                />
              ) : home ? null : loaded ? (
                <div className="empty">
                  <FilePenLine size={38} />
                  <h2>这个知识库还没有文档</h2>
                  <button className="primary" onClick={() => actions.createDoc(null)}>
                    新建文档
                  </button>
                </div>
              ) : (
                !busy && (
                  <div className="empty">
                    <p>无法打开本地知识库。请使用栖墨桌面应用。</p>
                    <button className="primary" onClick={actions.start}>
                      重新加载
                    </button>
                  </div>
                )
              )}
            </main>
          </>
        )}
      </div>
      {focused && <FocusHint hidden={!!blocked} />}
      {network && note && (
        <KnowledgeNetwork
          source={{ ...note, title: file ? note.title : title || '未命名文档' }}
          returnFocus={network.returnFocus}
          flush={actions.flush}
          navigate={actions.goTo}
          onClose={() => setNetwork(undefined)}
        />
      )}
      <ReferenceTools onCreate={actions.createLinked} flush={actions.flush} />
      <BatchDialog flush={actions.flush} onChanged={actions.afterBatch} />
      {moving && (
        <MoveDocument
          doc={moving}
          books={workspace.books}
          busy={busy}
          onCancel={() => actions.setMoving()}
          onMove={actions.relocateDoc}
          onFail={notify}
        />
      )}
      {iconBook && (
        <BookIconDialog
          book={iconBook}
          onClose={() => setIconId(undefined)}
          onSave={async (png) => {
            await actions.setBookIcon(iconBook.id, png)
            setIconId(undefined)
          }}
        />
      )}
      {panel && (
        <WorkspacePanel
          key={panel + panelVersion}
          panel={panel}
          theme={theme}
          updates={updates}
          inert={busy || !!question || updates.modal}
          onClose={actions.closePanel}
          onSwitchSettings={actions.openPanel}
          onFail={notify}
          books={workspace.books}
          folders={folders.roots}
          baseId={workspace.baseId}
          folderId={folder?.id}
          current={note}
          onOpen={(target, newTab, match) => actions.goTo(target, newTab ? 'new' : 'current', match && {
            query: match.term, draft: match.draft, image: match.image, occurrence: match.occurrence,
          })}
          onSetTheme={setTheme}
          onRestore={actions.restore}
          onPurge={(doc) => actions.removeDoc(doc, true)}
          onBackup={actions.backup}
          onCleanup={actions.cleanupMedia}
          onRecover={actions.recover}
        />
      )}
      {preview && <ImagePreview {...preview} onClose={() => setPreview(undefined)} />}
      {url && (
        <div className="web-page" role="dialog" aria-label="网页" aria-modal="true">
          <nav>
            <button className="small-button" onClick={() => command('escape')}>
              <ArrowLeft />
              返回笔记
            </button>
            <span className="crumb" dir="ltr" title={url}>
              {url}
            </span>
            <button className="small-button" onClick={() => visitPage(url).catch(notify)}>
              <ExternalLink />
              在浏览器打开
            </button>
          </nav>
        </div>
      )}
      {question && (
        <ActionDialog
          label={question.label}
          text={question.text}
          name={question.name}
          danger={question.danger}
          onCancel={actions.cancelAction}
          onConfirm={actions.confirmAction}
        />
      )}
      {updates.modal ? (
        <UpdateDialog updates={updates} />
      ) : exporting ? (
        <ExportProgressDialog task={exporting} />
      ) : exportRequest ? (
        <ExportDialog
          {...exportRequest}
          busy={busy}
          onClose={actions.closeTransfer}
          onStart={actions.startExport}
        />
      ) : importStatus ? (
        <ImportDialog
          status={importStatus}
          folder={importingFolder}
          busy={busy}
          onClose={actions.closeTransfer}
          onRetry={actions.retryOpen}
        />
      ) : (
        (notice || progress) && (
          <div className="notice" role="status">
            {progress || notice}
            {!progress && (
              <button className="small-button" aria-label="关闭提示" onClick={() => setNotice('')}>
                <X />
              </button>
            )}
          </div>
        )
      )}
    </>
  )
}

function FocusHint({ hidden }: { hidden: boolean }) {
  const [visible, setVisible] = useState(true)
  useEffect(() => {
    const timer = window.setTimeout(() => setVisible(false), 3200)
    return () => window.clearTimeout(timer)
  }, [])

  if (hidden || !visible) return null
  return (
    <div className="notice focus-hint" role="status">
      <Focus size={16} aria-hidden="true" />
      <span>按 <kbd>Esc</kbd> 退出专注模式</span>
    </div>
  )
}
