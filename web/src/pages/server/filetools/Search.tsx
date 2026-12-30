import { useEffect, useRef, useState } from 'preact/hooks';
import { signal } from '@preact/signals';
import { useLocation } from 'wouter-preact';
import { File as FileIcon, FileText, Folder, Search } from 'lucide-preact';
import { FileSearch, files as api, FoundFile } from '@/api/client';
import { useServer } from '../context';
import { bytes, cls, plural } from '@/lib/format';
import { basename, dirname, isImageName } from '@/lib/files';
import { Button, Checkbox, Empty, ErrorBlock, Loading, Modal } from '@/components/ui';

interface Last {
  directory: string;
  query: string;
  found: FileSearch;
}
/** The last search of each server, so going back to the results doesn't search again. */
const last = signal<Record<string, Last>>({});

export function SearchModal({ open, onClose, dir, onPicture }: { open: boolean; onClose: () => void; dir: string; onPicture: (path: string) => void }) {
  const { id, can } = useServer();
  const [, navigate] = useLocation();
  const mayRead = can('file.read-content');
  const [query, setQuery] = useState('');
  const [names, setNames] = useState(!mayRead);
  const [matchCase, setMatchCase] = useState(false);
  const [everywhere, setEverywhere] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<unknown>(null);
  const running = useRef<AbortController | null>(null);
  const shown = last.value[id];
  const stop = () => running.current?.abort();

  useEffect(() => {
    if (open) setQuery(last.peek()[id]?.query ?? '');
    else stop();
  }, [open, id]);
  useEffect(() => stop, []);

  const go = async (e: Event) => {
    e.preventDefault();
    const q = query.trim();
    if (!q) return;
    stop();
    const ctrl = (running.current = new AbortController());
    setBusy(true);
    setError(null);
    const directory = everywhere ? '/' : dir;
    try {
      const found = await api.search(id, { directory, query: q, case_sensitive: matchCase, text: !names && mayRead }, ctrl.signal);
      if (!ctrl.signal.aborted) last.value = { ...last.value, [id]: { directory, query: q, found } };
    } catch (err) {
      if (!ctrl.signal.aborted) setError(err);
    } finally {
      if (running.current === ctrl) setBusy(false);
    }
  };

  const openFile = (f: FoundFile, line?: number) => {
    onClose();
    if (f.directory) return navigate(`/server/${id}/files?dir=${encodeURIComponent(f.path)}`);
    if (mayRead && isImageName(f.path)) return onPicture(f.path);
    if (mayRead && f.lines.length) return navigate(`/server/${id}/files/edit?file=${encodeURIComponent(f.path)}${line ? `&line=${line}` : ''}`);
    // Only its name is known, and that can be anything: show it where it is.
    navigate(`/server/${id}/files?dir=${encodeURIComponent(dirname(f.path))}&show=${encodeURIComponent(basename(f.path))}`);
  };

  const found = shown?.found;
  return (
    <Modal open={open} onClose={onClose} title="Search in files" size="wide">
      <form class="stack-sm" onSubmit={go}>
        <div class="row">
          <div class="search-input grow">
            <Search aria-hidden="true" />
            <input class="input" type="search" data-autofocus maxLength={200} value={query} placeholder={names ? 'File or folder name' : 'Text or file name'} aria-label="Search for" onInput={(e) => setQuery((e.target as HTMLInputElement).value)} />
          </div>
          <Button type="submit" variant="primary" loading={busy} disabled={!query.trim()}>
            Search
          </Button>
        </div>
        <div class="row-wrap search-options">
          {dir !== '/' ? <Checkbox checked={!everywhere} onChange={(v) => setEverywhere(!v)} label={<>Only in <span class="mono">{dir}</span></>} /> : null}
          <Checkbox checked={names} onChange={setNames} disabled={!mayRead} label="Only names" />
          <Checkbox checked={matchCase} onChange={setMatchCase} label="Match case" />
        </div>
      </form>
      <div class="search-results" aria-live="polite">
        {error ? (
          <ErrorBlock error={error} />
        ) : busy ? (
          <Loading label="Searching" />
        ) : !found ? null : !found.files.length ? (
          <Empty title={`Nothing found for "${shown.query}"`}>{note(found)}</Empty>
        ) : (
          <>
            <p class="xs faint">
              {plural(found.files.length, 'result')} for "{shown.query}" in {shown.directory}. {note(found)}
            </p>
            <ul>
              {found.files.map((f) => {
                const Icon = f.directory ? Folder : f.lines.length ? FileText : FileIcon;
                return (
                  <li key={f.path}>
                    <button type="button" class={cls('file-name linklike', f.directory && 'dir')} title={f.path} onClick={() => openFile(f, f.lines[0]?.line)}>
                      <Icon aria-hidden="true" />
                      <span class="truncate">
                        <strong>{basename(f.path)}</strong> <span class="faint small">{dirname(f.path)}</span>
                      </span>
                      {f.directory ? null : <span class="faint xs nowrap">{bytes(f.size)}</span>}
                    </button>
                    {f.lines.map((l) => {
                      const chars = Array.from(l.text);
                      return (
                        <button type="button" key={l.line} class="search-line mono" onClick={() => openFile(f, l.line)}>
                          <span class="faint">{l.line}</span>
                          <span class="truncate">
                            {chars.slice(0, l.start).join('')}
                            <mark>{chars.slice(l.start, l.end).join('')}</mark>
                            {chars.slice(l.end).join('')}
                          </span>
                        </button>
                      );
                    })}
                    {f.more_lines ? <div class="xs faint search-more">More lines in this file match.</div> : null}
                  </li>
                );
              })}
            </ul>
          </>
        )}
      </div>
    </Modal>
  );
}

function note(f: FileSearch): string {
  const out: string[] = [];
  if (f.stopped === 'time') out.push('The search took too long and stopped early. Search in a smaller folder to see everything.');
  if (f.stopped === 'results') out.push('There are more. Search for something longer, or in a smaller folder.');
  if (f.too_big) out.push(`${plural(f.too_big, 'file')} over 16 MiB ${f.too_big === 1 ? 'was' : 'were'} not looked into.`);
  return out.join(' ');
}
