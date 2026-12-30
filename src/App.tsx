import React, { useState, useCallback, useEffect, useMemo, useRef } from 'react'
import {
  ArrowLeft,
  CheckCircle2,
  ExternalLink,
  FilePenLine,
  FileText,
  FolderOpen,
  ListTree,
  PanelLeft,
  Settings2,
  X,
} from 'lucide-react'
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
import type { ImageView } from './lakeImages'

export default function App() {
  const [iconId, setIconId] = useState<number>()
  const [preview, setPreview] = useState<ImageView>()
  const [docSide, setDocSide] = useState<{ id: number; panel: DocumentPanel }>()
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
  const showDoc = active && !home && !folder
  const previewing = file ? !file.editing : !!showDoc && reading
  const side = showDoc && reading && docSide?.id === active.id ? docSide.panel : undefined
  useEffect(() => {
    if (docSide && !side) setDocSide(undefined)
  }, [docSide, side])
  const iconBook = iconId === undefined ? undefined : workspace.books.find((b) => b.id === iconId)
  const url = pageUrl.useValue()
  // Let the outgoing editor receive a late composition commit while navigating.
  const blocked =
    (busy && !navigating) || panel || updates.modal || question || preview || url || importStatus || exportRequest || iconBook || moving
  const { theme, setTheme, outline, setOutline, sidebar, setSidebar } = useWindow(
    command,
    actions.close,
    notify,
    actions.setProgress,
    previewing && !blocked && !navigating,
  )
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
    setOutline(true)
  }
  function toggleOutline() {
    if (side) showOutline()
    else setOutline((value) => !value)
  }
  function toggleDocumentPanel(next: DocumentPanel) {
    if (!showDoc || !reading || busy) return
    if (side === next) showOutline()
    else setDocSide({ id: active.id, panel: next })
  }
  function command(id: string) {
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
    if (id === 'escape') {
      if (question) actions.cancelAction()
      else if (preview) setPreview(undefined)
      else if (panel) actions.closePanel()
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
      case 'new-document':
        if (folder) return notify('请在访达中新建 .md 文件，栖墨会自动更新目录')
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
      <div className="workspace" inert={blocked ? '' : undefined}>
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
                visible={sidebar}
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
                  {!sidebar && (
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
              {folder ? (
                <MarkdownPage
                  folder={folder}
                  file={file}
                  outline={outline}
                  editor={actions.markdownEditor}
                  onInput={actions.editMarkdown}
                  onComposition={actions.composeMarkdown}
                  onResolve={actions.resolveDraft}
                  onOpen={actions.openFile}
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
          onOpen={actions.openResult}
          onSetTheme={setTheme}
          onRestore={actions.restore}
          onPurge={(doc) => actions.removeDoc(doc, true)}
          onBackup={actions.backup}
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
