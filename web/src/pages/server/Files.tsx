import { useEffect, useMemo, useRef, useState } from 'preact/hooks';
import { useLocation, useSearch } from 'wouter-preact';
import { Fragment } from 'preact';
import {
  File as FileIcon, FileArchive, FileText, Folder, FolderPlus, FilePlus, Upload, Download, MoreHorizontal, Pencil, Copy, Trash2, Lock,
  Archive, PackageOpen, Link2, X, ArrowUp, RefreshCw, Image, FileCode, FolderUp, Search,
} from 'lucide-preact';
import { files as api, FileObject, FileOperationKind } from '@/api/client';
import { useServer } from './context';
import { invalidate, useApi, useTitle } from '@/lib/hooks';
import { uploadWithProgress, errorMessage } from '@/lib/http';
import { toast } from '@/lib/toast';
import { bytes, ago, dateTime, cls, plural } from '@/lib/format';
import { dismissTask, FileTask, followTask, startTask, taskName, useFileTasks } from '@/lib/filetasks';
import { isArchive, isEditable, isPicture, MAX_PICTURE, join, normalize, sortFiles, octal, dirname, basename } from '@/lib/files';
import { dropped, Folder as UploadFolder, MAX_FOLDER_FILES, pickedFolders, uploadFolder } from '@/lib/upload';
import { TrashModal } from './filetools/Trash';
import { SearchModal } from './filetools/Search';
import { PictureViewer } from './filetools/Picture';
import { Button, Checkbox, ConfirmModal, Empty, ErrorBlock, FormModal, Input, Loading, Menu, SearchInput, Alert } from '@/components/ui';

interface UploadItem {
  id: number;
  name: string;
  loaded: number;
  total: number;
  error?: string;
  done?: boolean;
  /** a folder: how many files, and how many of them are there */
  files?: number;
  sent?: number;
  abort: AbortController;
}

function iconFor(f: FileObject) {
  if (!f.is_file) return Folder;
  if (isArchive(f)) return FileArchive;
  if (/^image\//.test(f.mimetype)) return Image;
  if (/\.(json|ya?ml|toml|js|ts|py|sh|lua|xml|properties|cfg|conf|ini)$/i.test(f.name)) return FileCode;
  if (/^text\//.test(f.mimetype)) return FileText;
  return FileIcon;
}

let uploadSeq = 0;

export default function Files() {
  const { id, data, can } = useServer();
  useTitle(`${data.server.name} · Files`);
  const [, navigate] = useLocation();
  const params = new URLSearchParams(useSearch());
  const dir = normalize(params.get('dir') || '/');
  // A search result that is shown where it is.
  const show = params.get('show');
  const { data: list, error, loading, reload, mutate } = useApi(`files:${id}:${dir}`, () => api.list(id, dir).then(sortFiles));
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [filter, setFilter] = useState('');
  const [modal, setModal] = useState<null | { kind: 'folder' | 'file' | 'rename' | 'chmod' | 'pull' | 'move'; file?: FileObject }>(null);
  const [confirmDelete, setConfirmDelete] = useState<string[] | null>(null);
  const [forGood, setForGood] = useState(false);
  const { data: trash, error: trashError, reload: reloadTrash } = useApi(`trash:${id}`, () => api.trash(id));
  const [trashOpen, setTrashOpen] = useState(false);
  const [searching, setSearching] = useState(false);
  const [picture, setPicture] = useState<string | null>(null);
  const folderInput = useRef<HTMLInputElement>(null);
  const [uploads, setUploads] = useState<UploadItem[]>([]);
  const [dragging, setDragging] = useState(false);
  const { tasks, supported } = useFileTasks(id);
  const fileInput = useRef<HTMLInputElement>(null);
  const dragDepth = useRef(0);

  useEffect(() => {
    setSelected(new Set());
    setFilter(show || '');
  }, [dir, show]);

  const shown = useMemo(() => {
    const q = filter.trim().toLowerCase();
    return (list || []).filter((f) => !q || f.name.toLowerCase().includes(q));
  }, [list, filter]);

  const goDir = (d: string) => navigate(`/server/${id}/files${d === '/' ? '' : `?dir=${encodeURIComponent(d)}`}`);
  const openFile = (f: FileObject) => {
    if (!f.is_file) return goDir(join(dir, f.name));
    if (isPicture(f) && f.size <= MAX_PICTURE && can('file.read-content')) return setPicture(join(dir, f.name));
    if (isEditable(f) && can('file.read-content')) return navigate(`/server/${id}/files/edit?file=${encodeURIComponent(join(dir, f.name))}`);
    download(f);
  };
  const download = async (f: FileObject) => {
    try {
      const url = await api.download(id, join(dir, f.name));
      window.location.href = url;
    } catch (e) {
      toast.error(e);
    }
  };
  const toggle = (name: string) =>
    setSelected((prev) => {
      const n = new Set(prev);
      n.has(name) ? n.delete(name) : n.add(name);
      return n;
    });
  const allSelected = shown.length > 0 && shown.every((f) => selected.has(f.name));

  const compress = (names: string[]) => {
    setSelected(new Set());
    startTask(id, { kind: 'compress', directory: dir, files: names }, () => api.compress(id, dir, names));
  };
  const extract = (name: string) => startTask(id, { kind: 'decompress', directory: dir, files: [name] }, () => api.decompress(id, dir, name));

  const copy = (name: string) => startTask(id, { kind: 'copy', directory: dir, files: [name] }, () => api.copy(id, join(dir, name)));

  // ---------- uploads ----------
  const startUploads = async (fl: FileList | File[]) => {
    const arr = Array.from(fl).filter((f) => f.size > 0 || f.type !== '');
    if (!arr.length) return;
    if (!can('file.create')) return toast('You do not have permission to upload files.', 'danger');
    const items: UploadItem[] = arr.map((f) => ({ id: ++uploadSeq, name: f.name, loaded: 0, total: f.size, abort: new AbortController() }));
    setUploads((u) => [...u, ...items]);
    const target = dir;
    await Promise.all(
      arr.map(async (file, i) => {
        const item = items[i];
        try {
          const url = await api.uploadUrl(id);
          const form = new FormData();
          form.append('files', file);
          const full = `${url}${url.includes('?') ? '&' : '?'}directory=${encodeURIComponent(target)}`;
          await uploadWithProgress(full, form, (loaded, total) => setUploads((u) => u.map((x) => (x.id === item.id ? { ...x, loaded, total } : x))), item.abort.signal);
          setUploads((u) => u.map((x) => (x.id === item.id ? { ...x, done: true, loaded: x.total } : x)));
        } catch (e) {
          setUploads((u) => u.map((x) => (x.id === item.id ? { ...x, error: errorMessage(e) } : x)));
        }
      })
    );
    reload();
    setTimeout(() => setUploads((u) => u.filter((x) => !x.done)), 2500);
  };

  const startFolders = async (folders: UploadFolder[]) => {
    if (!folders.length) return;
    if (!can('file.create')) return toast('You do not have permission to upload files.', 'danger');
    const target = dir;
    const paths = trash?.supported === true;
    for (const folder of folders) {
      if (folder.files.length > MAX_FOLDER_FILES) {
        toast(`${folder.name} has more than ${MAX_FOLDER_FILES} files. Upload it as a .zip and extract it here.`, 'danger', 9000);
        continue;
      }
      const total = folder.files.reduce((n, f) => n + f.file.size, 0);
      const item: UploadItem = { id: ++uploadSeq, name: `${folder.name}/`, loaded: 0, total, files: folder.files.length, sent: 0, abort: new AbortController() };
      const change = (next: Partial<UploadItem>) => setUploads((u) => u.map((x) => (x.id === item.id ? { ...x, ...next } : x)));
      setUploads((u) => [...u, item]);
      const failed = await uploadFolder(id, target, folder, paths, (p) => change({ loaded: p.loaded, sent: p.files }), item.abort.signal);
      if (failed.length) {
        const names = failed.slice(0, 3).map((f) => f.path).join(', ');
        change({ error: `${plural(failed.length, 'file')} not uploaded: ${names}${failed.length > 3 ? ' and others' : ''}. ${failed[0].why}` });
      } else {
        change({ done: true, loaded: total });
        setTimeout(() => setUploads((u) => u.filter((x) => x.id !== item.id)), 2500);
      }
      invalidate(`files:${id}:`);
    }
  };

  const onDragEnter = (e: DragEvent) => {
    if (!e.dataTransfer?.types.includes('Files')) return;
    e.preventDefault();
    dragDepth.current++;
    setDragging(true);
  };
  const onDragLeave = () => {
    dragDepth.current = Math.max(0, dragDepth.current - 1);
    if (!dragDepth.current) setDragging(false);
  };
  const onDrop = (e: DragEvent) => {
    e.preventDefault();
    dragDepth.current = 0;
    setDragging(false);
    if (!e.dataTransfer?.types.includes('Files')) return;
    dropped(e.dataTransfer).then(
      (d) => {
        if (d.files.length) startUploads(d.files);
        startFolders(d.folders);
      },
      () => toast('The browser could not read what was dropped.', 'danger')
    );
  };

  const parts = dir.split('/').filter(Boolean);
  const sel = [...selected];

  return (
    <div class="files-page" onDragEnter={onDragEnter} onDragOver={(e) => e.preventDefault()} onDragLeave={onDragLeave} onDrop={onDrop}>
      <div class="page-head">
        <div style={{ minWidth: 0 }}>
          <h1>Files</h1>
          <nav class="crumbs mt-sm" aria-label="Path">
            <button onClick={() => goDir('/')} class="mono">
              /home/container
            </button>
            {parts.map((p, i) => {
              const path = '/' + parts.slice(0, i + 1).join('/');
              return (
                <Fragment key={path}>
                  <span>/</span>
                  {i === parts.length - 1 ? (
                    <span class="cur">{p}</span>
                  ) : (
                    <button onClick={() => goDir(path)}>{p}</button>
                  )}
                </Fragment>
              );
            })}
          </nav>
        </div>
        <div class="actions">
          <SearchInput value={filter} onValue={setFilter} placeholder="Filter this folder" />
          <Button icon aria-label="Search in files" title="Search in files and subfolders" onClick={() => setSearching(true)}>
            <Search />
          </Button>
          {trash?.supported ? (
            <Button icon aria-label={trash.entries.length ? `Trash, ${plural(trash.entries.length, 'item')}` : 'Trash'} title={trash.entries.length ? `Trash: ${plural(trash.entries.length, 'item')}, ${bytes(trash.size)}` : 'Trash'} onClick={() => (reloadTrash(), setTrashOpen(true))}>
              <Trash2 />
            </Button>
          ) : null}
          <Button icon aria-label="Refresh" title="Refresh" onClick={reload}>
            <RefreshCw />
          </Button>
          {can('file.create') ? (
            <>
              <Menu
                trigger={({ toggle }) => (
                  <Button onClick={toggle} aria-haspopup="menu">
                    <FilePlus /> New
                  </Button>
                )}
              >
                {(close) => (
                  <>
                    <button onClick={() => (close(), setModal({ kind: 'file' }))}>
                      <FilePlus /> File
                    </button>
                    <button onClick={() => (close(), setModal({ kind: 'folder' }))}>
                      <FolderPlus /> Folder
                    </button>
                    <button onClick={() => (close(), setModal({ kind: 'pull' }))}>
                      <Link2 /> Download from URL
                    </button>
                  </>
                )}
              </Menu>
              <Button icon aria-label="Upload a folder" title="Upload a folder" onClick={() => folderInput.current?.click()}>
                <FolderUp />
              </Button>
              <Button variant="primary" onClick={() => fileInput.current?.click()}>
                <Upload /> Upload
              </Button>
              <input
                ref={folderInput}
                type="file"
                multiple
                hidden
                {...({ webkitdirectory: true } as object)}
                onChange={(e) => {
                  const t = e.target as HTMLInputElement;
                  if (t.files) startFolders(pickedFolders(t.files));
                  t.value = '';
                }}
              />
              <input
                ref={fileInput}
                type="file"
                multiple
                hidden
                onChange={(e) => {
                  const t = e.target as HTMLInputElement;
                  if (t.files) startUploads(t.files);
                  t.value = '';
                }}
              />
            </>
          ) : null}
        </div>
      </div>

      {uploads.length || tasks.length ? (
        <div class="panel mb uploads">
          {tasks.map((t) => (
            <TaskRow key={t.key} t={t} dir={dir} supported={supported} onDismiss={() => dismissTask(id, t.key)} />
          ))}
          {uploads.map((u) => (
            <div class="upload-row" key={u.id}>
              <Upload aria-hidden="true" />
              <div class="grow">
                <div class="spread small">
                  <span class="truncate">{u.name}</span>
                  <span class={cls('xs', u.error ? 'danger' : 'faint')}>{u.error ? u.error : u.done ? 'Done' : `${u.files !== undefined ? `${u.sent} of ${plural(u.files, 'file')}, ` : ''}${bytes(u.loaded)} / ${bytes(u.total)}`}</span>
                </div>
                <div class={cls('meter', u.error && 'danger')}>
                  <span style={{ width: `${u.total ? (u.loaded / u.total) * 100 : 0}%` }} />
                </div>
              </div>
              <Button
                size="sm"
                variant="ghost"
                icon
                aria-label={u.done || u.error ? 'Dismiss' : 'Cancel upload'}
                onClick={() => {
                  u.abort.abort();
                  setUploads((x) => x.filter((y) => y.id !== u.id));
                }}
              >
                <X />
              </Button>
            </div>
          ))}
        </div>
      ) : null}

      <ErrorBlock error={error} retry={reload} />

      <div class={cls('panel files-panel', dragging && 'dragging')}>
        {sel.length ? (
          <div class="panel-head selection-bar" ref={watchStuck} role="toolbar" aria-label="Selected files">
            <span class="small selection-count">{plural(sel.length, 'item')} selected</span>
            <div class="row right">
              {can('file.update') ? (
                <Button size="sm" variant="ghost" onClick={() => setModal({ kind: 'move' })}>
                  <Pencil /> Move
                </Button>
              ) : null}
              {can('file.archive') ? (
                <Button size="sm" variant="ghost" onClick={() => compress(sel)}>
                  <Archive /> Compress
                </Button>
              ) : null}
              {can('file.delete') ? (
                <Button size="sm" variant="danger" onClick={() => setConfirmDelete(sel)}>
                  <Trash2 /> Delete
                </Button>
              ) : null}
              <Button size="sm" variant="ghost" icon aria-label="Clear selection" onClick={() => setSelected(new Set())}>
                <X />
              </Button>
            </div>
          </div>
        ) : null}
        {loading && !list ? (
          <Loading label="Loading files" />
        ) : (
          <div class="table-wrap">
            <table class="table files-table">
              <thead>
                <tr>
                  <th class="shrink">
                    <input type="checkbox" aria-label="Select all" checked={allSelected} onChange={() => setSelected(allSelected ? new Set() : new Set(shown.map((f) => f.name)))} />
                  </th>
                  <th>Name</th>
                  <th class="num hide-sm">Size</th>
                  <th class="hide-sm">Modified</th>
                  <th class="shrink" />
                </tr>
              </thead>
              <tbody>
                {dir !== '/' ? (
                  <tr class="clickable" onClick={() => goDir(dirname(dir))}>
                    <td />
                    <td colSpan={4}>
                      <span class="file-name faint">
                        <ArrowUp /> ..
                      </span>
                    </td>
                  </tr>
                ) : null}
                {shown.map((f) => {
                  const Icon = iconFor(f);
                  return (
                    <tr key={f.name} class={cls('clickable', selected.has(f.name) && 'selected')} onClick={() => openFile(f)}>
                      <td class="shrink" onClick={(e) => e.stopPropagation()}>
                        <input type="checkbox" aria-label={`Select ${f.name}`} checked={selected.has(f.name)} onChange={() => toggle(f.name)} />
                      </td>
                      <td>
                        <button
                          type="button"
                          class={cls('file-name linklike', !f.is_file && 'dir')}
                          onClick={(e) => {
                            e.stopPropagation();
                            openFile(f);
                          }}
                          title={f.is_file ? (isPicture(f) ? 'View' : isEditable(f) ? 'Open in editor' : 'Download') : 'Open folder'}
                        >
                          <Icon aria-hidden="true" />
                          <span class="truncate">{f.name}</span>
                          {f.is_symlink ? <span class="badge">link</span> : null}
                        </button>
                      </td>
                      <td class="num hide-sm faint">{f.is_file ? bytes(f.size) : ''}</td>
                      <td class="hide-sm faint nowrap" title={dateTime(f.modified_at)}>
                        {ago(f.modified_at)}
                      </td>
                      <td class="shrink" onClick={(e) => e.stopPropagation()}>
                        <FileMenu
                          f={f}
                          can={can}
                          onRename={() => setModal({ kind: 'rename', file: f })}
                          onChmod={() => setModal({ kind: 'chmod', file: f })}
                          onCopy={() => copy(f.name)}
                          onDownload={() => download(f)}
                          onCompress={() => compress([f.name])}
                          onDecompress={() => extract(f.name)}
                          onDelete={() => setConfirmDelete([f.name])}
                        />
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
            {list && !shown.length ? <Empty title={filter ? 'No files match the filter' : 'This folder is empty'}>{can('file.create') && !filter ? 'Drop files here to upload them.' : null}</Empty> : null}
          </div>
        )}
        {dragging ? (
          <div class="drop-overlay">
            <Upload /> Drop to upload to <span class="mono">{dir}</span>
          </div>
        ) : null}
      </div>

      <NameModal
        open={modal?.kind === 'folder'}
        title="New folder"
        label="Folder name"
        onClose={() => setModal(null)}
        onSubmit={async (name) => {
          await api.createFolder(id, dir, name);
          reload();
        }}
      />
      <NameModal
        open={modal?.kind === 'file'}
        title="New file"
        label="File name"
        submitLabel="Create and edit"
        onClose={() => setModal(null)}
        onSubmit={async (name) => {
          navigate(`/server/${id}/files/edit?file=${encodeURIComponent(join(dir, name))}&new=1`);
        }}
      />
      <NameModal
        open={modal?.kind === 'rename'}
        title="Rename or move"
        label="New name or path"
        help="Use a relative path such as ../backup/file.txt to move the file."
        initial={modal?.file?.name}
        submitLabel="Rename"
        onClose={() => setModal(null)}
        onSubmit={async (to) => {
          await api.rename(id, dir, [{ from: modal!.file!.name, to }]);
          reload();
        }}
      />
      <NameModal
        open={modal?.kind === 'move'}
        title={`Move ${plural(sel.length, 'item')}`}
        label="Destination folder"
        help="Relative to the current folder, for example ../ or plugins/old."
        initial=""
        submitLabel="Move"
        onClose={() => setModal(null)}
        onSubmit={async (dest) => {
          const d = dest.replace(/\/+$/, '');
          await api.rename(
            id,
            dir,
            sel.map((name) => ({ from: name, to: `${d ? d + '/' : ''}${name}` }))
          );
          setSelected(new Set());
          reload();
        }}
      />
      <NameModal
        open={modal?.kind === 'chmod'}
        title="Permissions"
        label="Mode (octal)"
        help="For example 644 for files or 755 for folders and scripts."
        initial={modal?.file ? octal(modal.file) : ''}
        pattern="^[0-7]{3,4}$"
        submitLabel="Apply"
        onClose={() => setModal(null)}
        onSubmit={async (mode) => {
          await api.chmod(id, dir, [{ file: modal!.file!.name, mode }]);
          reload();
        }}
      />
      <PullModal open={modal?.kind === 'pull'} onClose={() => setModal(null)} dir={dir} />
      <ConfirmModal
        open={!!confirmDelete}
        onClose={() => (setConfirmDelete(null), setForGood(false))}
        title={confirmDelete && confirmDelete.length > 1 ? `Delete ${confirmDelete.length} items` : 'Delete file'}
        confirmLabel={!trash?.supported || forGood ? 'Delete permanently' : 'Move to trash'}
        onConfirm={async () => {
          // Not known yet: better to ask again than to delete for good by mistake.
          if (!trash && !trashError) throw new Error('Still asking the node whether it keeps deleted files. Try again in a moment.');
          const kept = trash?.supported && !forGood;
          if (kept) await api.moveToTrash(id, dir, confirmDelete!);
          else await api.remove(id, dir, confirmDelete!);
          reloadTrash();
          mutate((prev) => (prev || []).filter((f) => !confirmDelete!.includes(f.name)));
          setSelected(new Set());
          toast(kept ? 'Moved to the trash.' : confirmDelete!.length > 1 ? 'Files deleted.' : 'File deleted.');
        }}
      >
        {confirmDelete && confirmDelete.length === 1 ? <span class="mono">{confirmDelete[0]}</span> : 'The selected files and folders'}{' '}
        {!trash?.supported || forGood ? 'will be deleted permanently.' : `will be in the trash for ${trash.days} days.`}
        {trash?.supported ? (
          <div class="mt-sm">
            <Checkbox checked={forGood} onChange={setForGood} label="Delete permanently" />
          </div>
        ) : null}
      </ConfirmModal>
      {trash ? <TrashModal open={trashOpen} onClose={() => setTrashOpen(false)} trash={trash} /> : null}
      <SearchModal open={searching} onClose={() => setSearching(false)} dir={dir} onPicture={setPicture} />
      {picture ? (
        <PictureViewer path={picture} others={(list || []).filter((f) => isPicture(f) && f.size <= MAX_PICTURE).map((f) => join(dir, f.name))} onChange={setPicture} onClose={() => setPicture(null)} />
      ) : null}
    </div>
  );
}

function FileMenu(p: {
  f: FileObject;
  can: (x: string) => boolean;
  onRename: () => void;
  onChmod: () => void;
  onCopy: () => void;
  onDownload: () => void;
  onCompress: () => void;
  onDecompress: () => void;
  onDelete: () => void;
}) {
  const { f, can } = p;
  return (
    <Menu
      trigger={({ toggle, open }) => (
        <Button size="sm" variant="ghost" icon aria-label={`Actions for ${f.name}`} aria-haspopup="menu" aria-expanded={open} onClick={toggle}>
          <MoreHorizontal />
        </Button>
      )}
    >
      {(close) => {
        const act = (fn: () => void) => () => {
          close();
          fn();
        };
        return (
          <>
            {can('file.update') ? (
              <button onClick={act(p.onRename)}>
                <Pencil /> Rename or move
              </button>
            ) : null}
            {can('file.update') ? (
              <button onClick={act(p.onChmod)}>
                <Lock /> Permissions
              </button>
            ) : null}
            {f.is_file && can('file.create') ? (
              <button onClick={act(p.onCopy)}>
                <Copy /> Copy
              </button>
            ) : null}
            {f.is_file && can('file.read-content') ? (
              <button onClick={act(p.onDownload)}>
                <Download /> Download
              </button>
            ) : null}
            {isArchive(f) && can('file.archive') ? (
              <button onClick={act(p.onDecompress)}>
                <PackageOpen /> Extract
              </button>
            ) : can('file.archive') ? (
              <button onClick={act(p.onCompress)}>
                <Archive /> Compress
              </button>
            ) : null}
            {can('file.delete') ? (
              <>
                <hr />
                <button class="danger" onClick={act(p.onDelete)}>
                  <Trash2 /> Delete
                </button>
              </>
            ) : null}
          </>
        );
      }}
    </Menu>
  );
}

function NameModal({ open, onClose, title, label, help, initial = '', submitLabel = 'Create', pattern, onSubmit }: { open: boolean; onClose: () => void; title: string; label: string; help?: string; initial?: string; submitLabel?: string; pattern?: string; onSubmit: (v: string) => Promise<unknown> }) {
  const [v, setV] = useState(initial);
  useEffect(() => {
    if (open) setV(initial);
  }, [open, initial]);
  return (
    <FormModal open={open} onClose={onClose} title={title} submitLabel={submitLabel} onSubmit={() => onSubmit(v.trim())} disabled={!v.trim()}>
      <Input label={label} value={v} onValue={setV} help={help} required mono pattern={pattern} autoComplete="off" />
    </FormModal>
  );
}

const TASK: Record<FileOperationKind, { icon: any; doing: string; done: string; failed: string }> = {
  compress: { icon: Archive, doing: 'Compressing', done: 'Compressed', failed: 'Could not compress' },
  decompress: { icon: PackageOpen, doing: 'Extracting', done: 'Extracted', failed: 'Could not extract' },
  pull: { icon: Link2, doing: 'Downloading', done: 'Downloaded', failed: 'Could not download' },
  copy: { icon: Copy, doing: 'Copying', done: 'Copied', failed: 'Could not copy' },
};

/** Something the node works on: what, where, and how far it is. */
function TaskRow({ t, dir, supported, onDismiss }: { t: FileTask; dir: string; supported: boolean; onDismiss: () => void }) {
  const { icon: Icon, doing, done, failed } = TASK[t.kind];
  const ended = t.state === 'done' || t.state === 'failed';
  const known = t.state === 'done' ? 1 : t.progress;
  const percent = known === null ? null : Math.floor(known * 100);
  let side = '';
  if (t.state === 'done') side = 'Done';
  else if (t.state === 'failed') side = 'Failed';
  else if (percent !== null) side = `${t.checking ? 'Checking the size, ' : ''}${percent}%${t.total && !t.checking ? ` of ${bytes(t.total)}` : ''}`;
  else if (!supported) side = 'Working';
  else if (t.state === 'starting') side = 'Starting';
  else side = t.kind === 'compress' ? 'Counting files' : 'Starting';
  return (
    <div class="upload-row task-row">
      <Icon aria-hidden="true" />
      <div class="grow">
        <div class="spread small">
          <span class="truncate" title={`${t.directory === '/' ? '' : t.directory}/${taskName(t)}`}>
            {t.state === 'done' ? done : t.state === 'failed' ? failed : doing} <strong>{taskName(t)}</strong>
            {t.directory !== dir ? <span class="faint"> in {t.directory}</span> : null}
          </span>
          <span class={cls('xs nowrap', t.state === 'failed' ? 'danger' : 'faint')}>{side}</span>
        </div>
        {t.error ? <div class="xs danger task-error">{t.error.charAt(0).toUpperCase() + t.error.slice(1)}</div> : null}
        {!ended && percent === null && !supported ? <div class="xs faint">This node can't tell how far it is.</div> : null}
        {t.state !== 'failed' ? (
          <div
            class={cls('meter', known === null && 'busy')}
            role="progressbar"
            aria-label={`${doing} ${taskName(t)}`}
            aria-valuemin={0}
            aria-valuemax={100}
            aria-valuenow={percent ?? undefined}
          >
            <span style={known === null ? undefined : { transform: `scaleX(${known})` }} />
          </div>
        ) : null}
      </div>
      {ended ? (
        <Button size="sm" variant="ghost" icon aria-label="Dismiss" onClick={onDismiss}>
          <X />
        </Button>
      ) : null}
    </div>
  );
}

function PullModal({ open, onClose, dir }: { open: boolean; onClose: () => void; dir: string }) {
  const { id } = useServer();
  const [url, setUrl] = useState('');
  const [name, setName] = useState('');
  useEffect(() => {
    if (open) {
      setUrl('');
      setName('');
    }
  }, [open]);
  return (
    <FormModal
      open={open}
      onClose={onClose}
      title="Download from URL"
      submitLabel="Start download"
      onSubmit={async () => {
        const started = await api.pull(id, { url: url.trim(), directory: dir, filename: name.trim() || undefined, use_header: !name.trim() });
        const file = name.trim() || basename(new URL(url.trim()).pathname);
        if (started) followTask(id, { kind: 'pull', directory: dir, files: [file] }, started);
        else toast('Download started on the node.');
      }}
    >
      <Alert kind="info">The node downloads the file directly into <span class="mono">{dir}</span>.</Alert>
      <Input label="URL" type="url" value={url} onValue={setUrl} required mono placeholder="https://example.com/file.jar" />
      <Input label="File name" value={name} onValue={setName} mono help="Optional. Defaults to the name the server sends." />
    </FormModal>
  );
}

// The selection bar follows the page once it reaches the top bar; `stuck` gives it
// a shadow and square corners there.
let stuckObserver: IntersectionObserver | null = null;
function watchStuck(el: HTMLElement | null) {
  stuckObserver?.disconnect();
  stuckObserver = null;
  if (!el) return;
  const top = parseInt(getComputedStyle(el).top, 10) || 0;
  stuckObserver = new IntersectionObserver(([e]) => el.classList.toggle('stuck', e.intersectionRatio < 1 && e.boundingClientRect.top <= top), { rootMargin: `-${top + 1}px 0px 0px 0px`, threshold: [1] });
  stuckObserver.observe(el);
}
