import { useEffect, useState } from 'preact/hooks';
import { ChevronLeft, ChevronRight, Download, X } from 'lucide-preact';
import { files as api } from '@/api/client';
import { useServer } from '../context';
import { errorMessage } from '@/lib/http';
import { toast } from '@/lib/toast';
import { basename } from '@/lib/files';
import { Button, Loading } from '@/components/ui';

// Only an <img> ever gets the file, from the node's download address, which says
// "download" to everything else. So nothing in it can run as a page of the panel.
// SVG isn't shown here for the same reason: it opens as text in the editor.

/** A picture over the page, with the others of the folder next to it. */
export function PictureViewer({ path, others, onChange, onClose }: { path: string; others: string[]; onChange: (path: string) => void; onClose: () => void }) {
  const { id } = useServer();
  const [url, setUrl] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [size, setSize] = useState('');
  const i = others.indexOf(path);
  const go = (by: number) => {
    if (i >= 0 && others.length > 1) onChange(others[(i + by + others.length) % others.length]);
  };

  useEffect(() => {
    let alive = true;
    setUrl(null);
    setError(null);
    setSize('');
    api.download(id, path, true).then(
      (u) => alive && setUrl(u),
      (e) => alive && setError(errorMessage(e))
    );
    return () => {
      alive = false;
    };
  }, [id, path]);
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onClose();
      else if (e.key === 'ArrowLeft') go(-1);
      else if (e.key === 'ArrowRight') go(1);
      else return;
      e.preventDefault();
    };
    document.addEventListener('keydown', onKey);
    return () => document.removeEventListener('keydown', onKey);
  });

  return (
    <div class="picture" role="dialog" aria-modal="true" aria-label={basename(path)} onClick={(e) => e.target === e.currentTarget && onClose()}>
      <div class="picture-head">
        <span class="truncate">{basename(path)}</span>
        <span class="faint small nowrap">
          {size}
          {others.length > 1 && i >= 0 ? ` · ${i + 1} of ${others.length}` : ''}
        </span>
        <span class="right row">
          <Button
            size="sm"
            variant="ghost"
            icon
            aria-label="Download"
            title="Download"
            onClick={async () => {
              try {
                window.location.href = await api.download(id, path);
              } catch (e) {
                toast.error(e);
              }
            }}
          >
            <Download />
          </Button>
          <Button size="sm" variant="ghost" icon aria-label="Close" title="Close" onClick={onClose}>
            <X />
          </Button>
        </span>
      </div>
      <div class="picture-body" onClick={(e) => e.target === e.currentTarget && onClose()}>
        {error ? (
          <p>{error}</p>
        ) : !url ? (
          <Loading label="Opening the picture" />
        ) : (
          <img
            key={url}
            src={url}
            alt={basename(path)}
            crossOrigin="anonymous"
            onLoad={(e) => {
              const el = e.target as HTMLImageElement;
              setSize(`${el.naturalWidth} × ${el.naturalHeight}`);
            }}
            onError={() => setError("The browser can't show this picture. Download it to open it.")}
          />
        )}
      </div>
      {others.length > 1 && i >= 0 ? (
        <>
          <button type="button" class="picture-nav left" aria-label="Previous picture" onClick={() => go(-1)}>
            <ChevronLeft />
          </button>
          <button type="button" class="picture-nav right" aria-label="Next picture" onClick={() => go(1)}>
            <ChevronRight />
          </button>
        </>
      ) : null}
    </div>
  );
}
