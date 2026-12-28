import { useEffect, useState } from 'preact/hooks';
import { Link, useLocation, useSearch } from 'wouter-preact';
import { ChevronLeft, Save } from 'lucide-preact';
import { files as api } from '@/api/client';
import { useServer } from './context';
import { useTitle, invalidate } from '@/lib/hooks';
import { toast } from '@/lib/toast';
import { basename, dirname, normalize } from '@/lib/files';
import { Button, ErrorBlock, Loading, Select, Badge } from '@/components/ui';
import { CodeEditor, LANGUAGES, detectLanguage } from '@/components/CodeEditor';

export default function FileEditor() {
  const { id, can } = useServer();
  const [, navigate] = useLocation();
  const params = new URLSearchParams(useSearch());
  const path = normalize(params.get('file') || '/');
  const isNew = params.get('new') === '1';
  const name = basename(path);
  useTitle(`Edit ${name}`);
  const [content, setContent] = useState<string | null>(isNew ? '' : null);
  const [original, setOriginal] = useState('');
  const [lang, setLang] = useState(() => detectLanguage(name));
  const [error, setError] = useState<unknown>(null);
  const [saving, setSaving] = useState(false);
  const draft = { value: content ?? '' };

  useEffect(() => {
    setLang(detectLanguage(name));
    if (isNew) {
      setContent('');
      setOriginal('');
      return;
    }
    setContent(null);
    setError(null);
    api
      .contents(id, path)
      .then((c) => {
        const text = typeof c === 'string' ? c : JSON.stringify(c, null, 2);
        setContent(text);
        setOriginal(text);
      })
      .catch(setError);
  }, [id, path, isNew]);

  const dirty = content !== null && content !== original;
  useEffect(() => {
    if (!dirty) return;
    const h = (e: BeforeUnloadEvent) => {
      e.preventDefault();
    };
    window.addEventListener('beforeunload', h);
    return () => window.removeEventListener('beforeunload', h);
  }, [dirty]);

  const save = async () => {
    if (content === null || saving) return;
    if (!can(isNew ? 'file.create' : 'file.update')) return toast('You do not have permission to save this file.', 'danger');
    setSaving(true);
    try {
      await api.write(id, path, draft.value);
      setOriginal(draft.value);
      invalidate(`files:${id}:${dirname(path)}`);
      toast(`Saved ${name}.`);
      if (isNew) navigate(`/server/${id}/files/edit?file=${encodeURIComponent(path)}`, { replace: true });
    } catch (e) {
      toast.error(e);
    } finally {
      setSaving(false);
    }
  };

  const back = `/server/${id}/files${dirname(path) === '/' ? '' : `?dir=${encodeURIComponent(dirname(path))}`}`;

  return (
    <div class="editor-page">
      <div class="page-head">
        <div style={{ minWidth: 0 }}>
          <Link href={back} class="back-link">
            <ChevronLeft /> Files
          </Link>
          <h1 class="row">
            <span class="truncate mono" style={{ fontSize: 'var(--fs-md)' }}>
              {path}
            </span>
            {isNew ? <Badge kind="accent">New</Badge> : dirty ? <Badge kind="warn">Unsaved</Badge> : null}
          </h1>
        </div>
        <div class="actions">
          <Select size="sm" aria-label="Language" value={lang} onValue={setLang} options={LANGUAGES} />
          <Button variant="primary" onClick={save} loading={saving} disabled={content === null || (!dirty && !isNew)} title="Save (Ctrl+S)">
            <Save /> Save
          </Button>
        </div>
      </div>
      <ErrorBlock error={error} />
      {content === null && !error ? (
        <Loading label="Opening file" />
      ) : content !== null ? (
        <div class="panel editor-panel">
          <CodeEditor value={content} language={lang} onChange={(v) => ((draft.value = v), setContent(v))} onSave={save} readOnly={!can(isNew ? 'file.create' : 'file.update')} />
        </div>
      ) : null}
      <p class="faint xs mt-sm">
        <span class="kbd">Ctrl</span> <span class="kbd">S</span> to save · <span class="kbd">Ctrl</span> <span class="kbd">F</span> to search
      </p>
    </div>
  );
}
