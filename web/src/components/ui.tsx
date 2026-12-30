import { ComponentChildren, Fragment, toChildArray } from 'preact';
import type { ButtonHTMLAttributes, InputHTMLAttributes, TextareaHTMLAttributes } from 'preact';
import { useEffect, useLayoutEffect, useRef, useState } from 'preact/hooks';
import { Link, useLocation, useRoute } from 'wouter-preact';
import { AlertTriangle, Check, ChevronLeft, ChevronRight, CircleAlert, Copy, Info, Search, X, CheckCircle2, Inbox } from 'lucide-preact';
import { ApiError, errorMessage } from '@/lib/http';
import { cls } from '@/lib/format';
import { useClickOutside } from '@/lib/hooks';

// ---------- buttons ----------
type BtnProps = Omit<ButtonHTMLAttributes<HTMLButtonElement>, 'type' | 'size'> & {
  variant?: 'primary' | 'danger' | 'ghost' | 'default';
  size?: 'sm' | 'md';
  icon?: boolean;
  loading?: boolean;
  block?: boolean;
  solid?: boolean;
  type?: 'button' | 'submit';
  disabled?: boolean;
};
export function Button({ variant = 'default', size = 'md', icon, loading, block, solid, class: c, className, children, disabled, type = 'button', ...rest }: BtnProps) {
  return (
    <button
      type={type}
      class={cls('btn', variant !== 'default' && variant, size === 'sm' && 'sm', icon && 'icon', block && 'block', solid && 'solid', c as string, className as string)}
      disabled={disabled || loading}
      aria-busy={loading || undefined}
      {...rest}
    >
      {loading ? <span class="spin" aria-hidden="true" /> : null}
      {children}
    </button>
  );
}

export function LinkButton({ href, variant = 'default', size = 'md', children, class: c }: { href: string; variant?: string; size?: string; children: ComponentChildren; class?: string }) {
  return (
    <Link href={href} class={cls('btn', variant !== 'default' && variant, size === 'sm' && 'sm', c)}>
      {children}
    </Link>
  );
}

// ---------- form fields ----------
let fieldSeq = 0;
function useId(prefix = 'f') {
  const ref = useRef<string | undefined>(undefined);
  if (!ref.current) ref.current = `${prefix}${++fieldSeq}`;
  return ref.current;
}

/** The caption above a text field. It names the field for screen readers, but a
 *  click on it isn't a click in the field. */
export function FieldLabel({ for: id, children }: { for: string; children: ComponentChildren }) {
  return (
    <label
      for={id}
      onClick={(e) => {
        if (!(e.target as Element).closest('a, button')) e.preventDefault();
      }}
    >
      {children}
    </label>
  );
}

interface FieldProps {
  label?: ComponentChildren;
  help?: ComponentChildren;
  error?: string | null;
  class?: string;
  children: (id: string) => ComponentChildren;
}
export function Field({ label, help, error, class: c, children }: FieldProps) {
  const id = useId();
  return (
    <div class={cls('field', c)}>
      {label ? <FieldLabel for={id}>{label}</FieldLabel> : null}
      {children(id)}
      {error ? <div class="err" role="alert">{error}</div> : help ? <div class="help">{help}</div> : null}
    </div>
  );
}

type InputProps = Omit<InputHTMLAttributes<HTMLInputElement>, 'label' | 'onInput' | 'value' | 'prefix'> & {
  label?: ComponentChildren;
  help?: ComponentChildren;
  error?: string | null;
  value?: string | number;
  onValue?: (v: string) => void;
  mono?: boolean;
  fieldClass?: string;
  addon?: ComponentChildren;
  lead?: ComponentChildren;
};
export function Input({ label, help, error, onValue, mono, fieldClass, addon, lead, class: c, ...rest }: InputProps) {
  return (
    <Field label={label} help={help} error={error} class={fieldClass}>
      {(id) => {
        const el = (
          <input
            id={id}
            class={cls('input', mono && 'mono', error && 'invalid', c as string)}
            aria-invalid={error ? true : undefined}
            onInput={(e) => onValue?.((e.target as HTMLInputElement).value)}
            {...(rest as any)}
          />
        );
        if (!addon && !lead) return el;
        return (
          <div class="input-group">
            {lead ? <span class="input-addon">{lead}</span> : null}
            {el}
            {addon ? <span class="input-addon">{addon}</span> : null}
          </div>
        );
      }}
    </Field>
  );
}

type TextareaProps = Omit<TextareaHTMLAttributes<HTMLTextAreaElement>, 'label' | 'onInput' | 'value'> & {
  label?: ComponentChildren;
  help?: ComponentChildren;
  error?: string | null;
  value?: string;
  onValue?: (v: string) => void;
  mono?: boolean;
  fieldClass?: string;
};
export function Textarea({ label, help, error, onValue, mono, fieldClass, class: c, ...rest }: TextareaProps) {
  return (
    <Field label={label} help={help} error={error} class={fieldClass}>
      {(id) => (
        <textarea
          id={id}
          class={cls('textarea', mono && 'mono', error && 'invalid', c as string)}
          onInput={(e) => onValue?.((e.target as HTMLTextAreaElement).value)}
          {...(rest as any)}
        />
      )}
    </Field>
  );
}

export interface Option {
  value: string | number;
  label: string;
  disabled?: boolean;
}
type SelectProps = {
  label?: ComponentChildren;
  help?: ComponentChildren;
  error?: string | null;
  value: string | number | undefined | null;
  onValue: (v: string) => void;
  options: (Option | { group: string; options: Option[] })[];
  placeholder?: string;
  fieldClass?: string;
  disabled?: boolean;
  class?: string;
  size?: 'sm';
  'aria-label'?: string;
};
type Row = Option & { group?: string };

/** The panel's own dropdown. Behaves like a native select (arrows, Home/End,
 *  typing to find, Enter, Escape, Tab) but the list is ours. The list is a
 *  popover, so panels and dialogs that scroll or clip don't cut it off. */
export function Select({ label, help, error, value, onValue, options, placeholder, fieldClass, disabled, class: c, size, ...rest }: SelectProps) {
  const rows: Row[] = [];
  if (placeholder !== undefined) rows.push({ value: '', label: placeholder });
  for (const o of options) {
    if ('group' in o) for (const x of o.options) rows.push({ ...x, group: o.group });
    else rows.push(o);
  }
  const current = value === null || value === undefined ? '' : String(value);
  const selected = rows.findIndex((r) => String(r.value) === current);

  const btn = useRef<HTMLButtonElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const [open, setOpen] = useState(false);
  const [active, setActive] = useState(-1);
  const typed = useRef({ text: '', at: 0 });

  const show = () => {
    if (disabled || open) return;
    btn.current?.focus(); // Safari doesn't focus a clicked button
    setActive(selected >= 0 ? selected : rows.findIndex((r) => !r.disabled));
    setOpen(true);
  };
  const pick = (i: number) => {
    const r = rows[i];
    if (!r || r.disabled) return;
    setOpen(false);
    if (String(r.value) !== current) onValue(String(r.value));
  };
  /** The nearest enabled row from `from`, walking in `step` direction. */
  const next = (from: number, step: 1 | -1) => {
    for (let i = from; i >= 0 && i < rows.length; i += step) if (!rows[i].disabled) return i;
    return active;
  };

  // Place the list under the button, or above it when there is more room there.
  useLayoutEffect(() => {
    const b = btn.current;
    const l = list.current;
    if (!open || !b || !l) return;
    if (l.showPopover && !l.matches(':popover-open')) l.showPopover();
    const place = () => {
      const r = b.getBoundingClientRect();
      if (r.bottom < 0 || r.top > innerHeight) return setOpen(false);
      const gap = 6;
      const below = innerHeight - r.bottom - gap - 8;
      const above = r.top - gap - 8;
      const want = Math.min(320, l.scrollHeight + 2);
      const up = below < want && above > below;
      l.style.minWidth = `${r.width}px`;
      l.style.maxWidth = `${Math.max(r.width, Math.min(460, innerWidth - 16))}px`;
      l.style.maxHeight = `${Math.max(80, Math.min(320, up ? above : below))}px`;
      l.style.left = `${Math.max(8, Math.min(r.left, innerWidth - l.offsetWidth - 8))}px`;
      l.style.top = up ? 'auto' : `${r.bottom + gap}px`;
      l.style.bottom = up ? `${innerHeight - r.top + gap}px` : 'auto';
      l.classList.toggle('up', up);
    };
    const onScroll = (e: Event) => {
      if (e.target !== l) place();
    };
    const onDown = (e: Event) => {
      const t = e.target as Element;
      // The button and its label toggle the list themselves. Pressing the
      // label must not blur the button first: that would close, then reopen it.
      if (t.closest?.('label')?.htmlFor === b.id) return e.preventDefault();
      if (l.contains(t) || b.contains(t)) return;
      setOpen(false);
    };
    place();
    addEventListener('resize', place);
    document.addEventListener('scroll', onScroll, true);
    document.addEventListener('mousedown', onDown, true);
    return () => {
      removeEventListener('resize', place);
      document.removeEventListener('scroll', onScroll, true);
      document.removeEventListener('mousedown', onDown, true);
    };
  }, [open, rows.length]);

  useLayoutEffect(() => {
    if (open) list.current?.querySelector('.active')?.scrollIntoView({ block: 'nearest' });
  }, [open, active]);

  const onKeyDown = (e: KeyboardEvent) => {
    if (e.ctrlKey || e.metaKey) return;
    const k = e.key;
    const last = rows.length - 1;
    // A space continues a search ("Read & write") and otherwise picks.
    const searching = Date.now() - typed.current.at < 700;
    if (k.length === 1 && (k !== ' ' || (open && searching))) {
      e.preventDefault();
      const text = (searching ? typed.current.text : '') + k.toLowerCase();
      typed.current = { text, at: Date.now() };
      // The same letter again steps through the matches.
      const same = [...text].every((x) => x === text[0]);
      const find = same ? text[0] : text;
      const base = open ? active : selected;
      const start = same ? base + 1 : Math.max(0, base);
      for (let n = 0; n < rows.length; n++) {
        const i = (start + n) % rows.length;
        if (!rows[i].disabled && rows[i].label.toLowerCase().startsWith(find)) {
          show();
          setActive(i);
          return;
        }
      }
      return;
    }
    if (!open) {
      if (k === 'ArrowDown' || k === 'ArrowUp' || k === 'Enter' || k === ' ') {
        e.preventDefault();
        show();
      }
      return;
    }
    if (k === 'Tab') return pick(active);
    const to: Record<string, () => void> = {
      ArrowDown: () => setActive(next(active + 1, 1)),
      ArrowUp: () => setActive(next(active - 1, -1)),
      Home: () => setActive(next(0, 1)),
      End: () => setActive(next(last, -1)),
      PageDown: () => setActive(next(Math.min(last, active + 8), 1)),
      PageUp: () => setActive(next(Math.max(0, active - 8), -1)),
      Enter: () => pick(active),
      ' ': () => pick(active),
      Escape: () => setOpen(false),
    };
    if (to[k]) {
      e.preventDefault();
      e.stopPropagation();
      to[k]();
    }
  };

  const shown = rows[selected];
  return (
    <Field label={label} help={help} error={error} class={fieldClass}>
      {(id) => (
        <>
          <button
            type="button"
            id={id}
            ref={btn}
            role="combobox"
            aria-haspopup="listbox"
            aria-expanded={open}
            aria-controls={open ? `${id}-list` : undefined}
            aria-activedescendant={open && active >= 0 ? `${id}-${active}` : undefined}
            aria-invalid={error ? true : undefined}
            class={cls('select', size === 'sm' && 'sm', error && 'invalid', c)}
            disabled={disabled}
            onClick={() => (open ? setOpen(false) : show())}
            onKeyDown={onKeyDown}
            onBlur={() => setOpen(false)}
            {...rest}
          >
            <span class={cls('select-value', (!shown || shown.value === '') && 'faint')}>{shown?.label ?? 'Select'}</span>
          </button>
          {open ? (
            // Keeping the mouse press from moving focus leaves the keyboard on the button.
            <div id={`${id}-list`} ref={list} class="select-list" role="listbox" popover="manual" onMouseDown={(e) => e.preventDefault()}>
              {rows.map((r, i) => (
                <Fragment key={`${r.group ?? ''}/${r.value}`}>
                  {r.group && r.group !== rows[i - 1]?.group ? <div class="select-group">{r.group}</div> : null}
                  <div
                    id={`${id}-${i}`}
                    role="option"
                    class={cls('select-option', i === active && 'active')}
                    aria-selected={i === selected}
                    aria-disabled={r.disabled || undefined}
                    onMouseMove={() => !r.disabled && i !== active && setActive(i)}
                    onClick={() => pick(i)}
                  >
                    <span>{r.label}</span>
                    {i === selected ? <Check aria-hidden="true" /> : null}
                  </div>
                </Fragment>
              ))}
              {rows.length ? null : <div class="select-group">Nothing to choose from</div>}
            </div>
          ) : null}
        </>
      )}
    </Field>
  );
}

export function Checkbox({ checked, onChange, label, desc, disabled }: { checked: boolean; onChange: (v: boolean) => void; label: ComponentChildren; desc?: ComponentChildren; disabled?: boolean }) {
  return (
    <label class="check">
      <input type="checkbox" checked={checked} disabled={disabled} onChange={(e) => onChange((e.target as HTMLInputElement).checked)} />
      <span>
        {label}
        {desc ? <span class="desc">{desc}</span> : null}
      </span>
    </label>
  );
}

export function Switch({ checked, onChange, label, disabled }: { checked: boolean; onChange: (v: boolean) => void; label?: ComponentChildren; disabled?: boolean }) {
  return (
    <label class="switch">
      <input type="checkbox" role="switch" checked={checked} disabled={disabled} onChange={(e) => onChange((e.target as HTMLInputElement).checked)} />
      <span class="track" aria-hidden="true" />
      {label ? <span>{label}</span> : null}
    </label>
  );
}

export function SearchInput({ value, onValue, placeholder = 'Search', class: c }: { value: string; onValue: (v: string) => void; placeholder?: string; class?: string }) {
  return (
    <div class={cls('search-input', c)}>
      <Search aria-hidden="true" />
      <input class="input" type="search" value={value} placeholder={placeholder} aria-label={placeholder} onInput={(e) => onValue((e.target as HTMLInputElement).value)} />
    </div>
  );
}

// ---------- layout bits ----------
export function Panel({ title, sub, actions, children, footer, class: c, flush }: { title?: ComponentChildren; sub?: ComponentChildren; actions?: ComponentChildren; children?: ComponentChildren; footer?: ComponentChildren; class?: string; flush?: boolean }) {
  return (
    <section class={cls('panel', c)}>
      {title || actions ? (
        <div class="panel-head">
          <div class="grow">
            {title ? <h3>{title}</h3> : null}
            {sub ? <div class="sub">{sub}</div> : null}
          </div>
          {actions}
        </div>
      ) : null}
      {flush ? children : <div class="panel-body">{children}</div>}
      {footer ? <div class="panel-foot">{footer}</div> : null}
    </section>
  );
}

export function PageHead({ title, sub, actions, back }: { title: ComponentChildren; sub?: ComponentChildren; actions?: ComponentChildren; back?: { href: string; label: string } }) {
  return (
    <div class="page-head">
      <div style={{ minWidth: 0 }}>
        {back ? (
          <Link href={back.href} class="back-link">
            <ChevronLeft /> {back.label}
          </Link>
        ) : null}
        <h1>{title}</h1>
        {sub ? <p>{sub}</p> : null}
      </div>
      {actions ? <div class="actions">{actions}</div> : null}
    </div>
  );
}

export function Tabs({ items, base }: { items: { href: string; label: ComponentChildren; exact?: boolean }[]; base?: string }) {
  const ref = useRef<HTMLElement>(null);
  const [loc] = useLocation();
  // A single indicator that glides to the active tab (transform only).
  useLayoutEffect(() => {
    const nav = ref.current;
    if (!nav) return;
    const place = () => {
      const a = nav.querySelector<HTMLElement>('a.active');
      const ind = nav.querySelector<HTMLElement>('.tabs-ind');
      if (!ind) return;
      if (!a) return void (ind.style.opacity = '0');
      ind.style.opacity = '1';
      ind.style.transform = `translateX(${a.offsetLeft + 8}px) scaleX(${Math.max(0, a.offsetWidth - 16)})`;
      if (!nav.dataset.ready) requestAnimationFrame(() => (nav.dataset.ready = '1'));
    };
    place();
    const ro = new ResizeObserver(place);
    ro.observe(nav);
    return () => ro.disconnect();
  }, [loc, items.length]);
  return (
    <nav class="tabs" aria-label="Sections" ref={ref}>
      {items.map((t) => (
        <TabLink key={t.href} href={(base || '') + t.href} exact={t.exact}>
          {t.label}
        </TabLink>
      ))}
      <span class="tabs-ind" aria-hidden="true" />
    </nav>
  );
}
function TabLink({ href, exact, children }: { href: string; exact?: boolean; children: ComponentChildren }) {
  const [match] = useRoute(exact ? href : `${href}/*?`);
  return (
    <Link href={href} class={match ? 'active' : ''} aria-current={match ? 'page' : undefined}>
      {children}
    </Link>
  );
}

export function Spinner({ label }: { label?: string }) {
  return <span class="spin" role="status" aria-label={label || 'Loading'} />;
}
export function Loading({ label = 'Loading' }: { label?: string }) {
  return (
    <div class="loading-block" role="status">
      <span class="spin" aria-hidden="true" /> {label}
    </div>
  );
}
/** Shimmering placeholder rows while a list loads. */
export function SkeletonRows({ rows = 4, height = 18 }: { rows?: number; height?: number }) {
  return (
    <div class="skeleton-rows" aria-busy="true" aria-label="Loading">
      {Array.from({ length: rows }, (_, i) => (
        <div class="skeleton-row" key={i}>
          <div class="skeleton" style={{ height, width: `${38 - ((i * 7) % 14)}%` }} />
          <div class="skeleton" style={{ height, width: '14%' }} />
          <div class="skeleton grow" style={{ height }} />
        </div>
      ))}
    </div>
  );
}

export function Empty({ title, children, icon }: { title: ComponentChildren; children?: ComponentChildren; icon?: ComponentChildren }) {
  return (
    <div class="empty">
      {icon ?? <Inbox aria-hidden="true" />}
      <strong>{title}</strong>
      {children ? <div>{children}</div> : null}
    </div>
  );
}

export function Alert({ kind = 'info', children, title, action }: { kind?: 'info' | 'danger' | 'warn' | 'ok'; children: ComponentChildren; title?: ComponentChildren; action?: ComponentChildren }) {
  const Icon = kind === 'danger' ? CircleAlert : kind === 'warn' ? AlertTriangle : kind === 'ok' ? CheckCircle2 : Info;
  return (
    <div class={`alert ${kind}`} role={kind === 'danger' ? 'alert' : undefined}>
      <span class="alert-icon" aria-hidden="true">
        <Icon />
      </span>
      <div class="alert-text">
        {title ? <div class="alert-title">{title}</div> : null}
        {children}
      </div>
      {action ? <div class="alert-action">{action}</div> : null}
    </div>
  );
}

export function ErrorBlock({ error, retry }: { error: unknown; retry?: () => void }) {
  if (!error) return null;
  const notAvailable = error instanceof ApiError && (error.status === 404 || error.status === 405);
  return (
    <Alert kind={notAvailable ? 'warn' : 'danger'} title={notAvailable ? 'Not available on this backend' : undefined}>
      <div class="spread">
        <span>{notAvailable ? 'This panel API does not provide this endpoint yet.' : errorMessage(error)}</span>
        {retry ? (
          <Button size="sm" onClick={retry}>
            Retry
          </Button>
        ) : null}
      </div>
    </Alert>
  );
}

export function Badge({ kind, children, dot }: { kind?: 'ok' | 'warn' | 'danger' | 'accent'; children: ComponentChildren; dot?: boolean }) {
  return (
    <span class={cls('badge', kind)}>
      {dot ? <span class={cls('dot', kind)} /> : null}
      {children}
    </span>
  );
}

export function Meter({ value, max }: { value: number; max: number }) {
  const p = max > 0 ? Math.min(100, (value / max) * 100) : 0;
  return (
    <div class={cls('meter', p > 90 ? 'danger' : p > 75 && 'warn')} role="meter" aria-valuenow={Math.round(p)} aria-valuemin={0} aria-valuemax={100}>
      <span style={{ transform: `scaleX(${max > 0 ? p / 100 : 0})` }} />
    </div>
  );
}

// ---------- copy ----------
export async function copyText(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    const ta = document.createElement('textarea');
    ta.value = text;
    ta.style.position = 'fixed';
    ta.style.opacity = '0';
    document.body.appendChild(ta);
    ta.select();
    const ok = document.execCommand('copy');
    ta.remove();
    return ok;
  }
}
export function CopyButton({ text, label = 'Copy' }: { text: string; label?: string }) {
  const [done, setDone] = useState(false);
  return (
    <Button
      size="sm"
      variant="ghost"
      icon
      aria-label={label}
      title={label}
      onClick={async () => {
        if (await copyText(text)) {
          setDone(true);
          setTimeout(() => setDone(false), 1400);
        }
      }}
    >
      {done ? <Check /> : <Copy />}
    </Button>
  );
}
/** Text that copies itself when clicked, also inside a row that is a link. */
export function CopyText({ text, title = 'Copy address', children }: { text: string; title?: string; children?: ComponentChildren }) {
  const [done, setDone] = useState(false);
  const copy = async (e: Event) => {
    e.preventDefault();
    e.stopPropagation();
    if (!(await copyText(text))) return;
    setDone(true);
    setTimeout(() => setDone(false), 1400);
  };
  return (
    <span
      class={cls('copy-text mono', done && 'done')}
      role="button"
      tabIndex={0}
      title={done ? 'Copied' : title}
      aria-label={`${title}: ${text}`}
      onClick={copy}
      onKeyDown={(e) => {
        if (e.key === 'Enter' || e.key === ' ') copy(e);
      }}
    >
      {children ?? text}
      {done ? <Check aria-hidden="true" /> : <Copy aria-hidden="true" />}
      <span class="sr-only" role="status">{done ? 'Copied' : ''}</span>
    </span>
  );
}
export function CodeBox({ text, mask }: { text: string; mask?: boolean }) {
  const [show, setShow] = useState(!mask);
  return (
    <div class="codebox">
      <span>{show ? text : '•'.repeat(Math.min(text.length, 24))}</span>
      {mask ? (
        <Button size="sm" variant="ghost" onClick={() => setShow(!show)}>
          {show ? 'Hide' : 'Show'}
        </Button>
      ) : null}
      <CopyButton text={text} />
    </div>
  );
}

// ---------- modal ----------
export function Modal({ open, onClose, title, children, footer, size, dismissable = true }: { open: boolean; onClose: () => void; title: ComponentChildren; children?: ComponentChildren; footer?: ComponentChildren; size?: 'wide' | 'xwide'; dismissable?: boolean }) {
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!open) return;
    const prev = document.activeElement as HTMLElement | null;
    const t = setTimeout(() => {
      const el = ref.current?.querySelector<HTMLElement>('[data-autofocus], input:not([type=hidden]):not([disabled]), textarea, select, .modal-foot button.primary, button');
      el?.focus();
    }, 20);
    const onKey = (e: KeyboardEvent) => {
      // Escape closes an open dropdown first, then the dialog.
      if (e.key === 'Escape' && ref.current?.querySelector('.select-list')) return;
      if (e.key === 'Escape' && dismissable) {
        e.stopPropagation();
        onClose();
      }
      if (e.key === 'Tab' && ref.current) {
        const f = ref.current.querySelectorAll<HTMLElement>('a[href],button:not([disabled]),input:not([disabled]),select:not([disabled]),textarea:not([disabled]),[tabindex]:not([tabindex="-1"])');
        if (!f.length) return;
        const first = f[0];
        const last = f[f.length - 1];
        if (e.shiftKey && document.activeElement === first) {
          e.preventDefault();
          last.focus();
        } else if (!e.shiftKey && document.activeElement === last) {
          e.preventDefault();
          first.focus();
        }
      }
    };
    document.addEventListener('keydown', onKey, true);
    const ov = document.body.style.overflow;
    document.body.style.overflow = 'hidden';
    return () => {
      clearTimeout(t);
      document.removeEventListener('keydown', onKey, true);
      document.body.style.overflow = ov;
      prev?.focus?.();
    };
  }, [open]);
  if (!open) return null;
  return (
    <div
      class="modal-backdrop"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget && dismissable) onClose();
      }}
    >
      <div class={cls('modal', size)} role="dialog" aria-modal="true" ref={ref}>
        <div class="modal-head">
          <h2>{title}</h2>
          {dismissable ? (
            <Button variant="ghost" size="sm" icon aria-label="Close" onClick={onClose}>
              <X />
            </Button>
          ) : null}
        </div>
        <div class="modal-body">{children}</div>
        {footer ? <div class="modal-foot">{footer}</div> : null}
      </div>
    </div>
  );
}

/** Modal that wraps a form; submit runs onSubmit and closes on success. */
export function FormModal({ open, onClose, title, submitLabel = 'Save', onSubmit, children, danger, size, disabled }: { open: boolean; onClose: () => void; title: ComponentChildren; submitLabel?: string; onSubmit: () => Promise<unknown>; children: ComponentChildren; danger?: boolean; size?: 'wide' | 'xwide'; disabled?: boolean }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<unknown>(null);
  useEffect(() => {
    if (open) setError(null);
  }, [open]);
  const submit = async (e: Event) => {
    e.preventDefault();
    setBusy(true);
    setError(null);
    try {
      await onSubmit();
      onClose();
    } catch (err) {
      setError(err);
    } finally {
      setBusy(false);
    }
  };
  return (
    <Modal open={open} onClose={busy ? () => {} : onClose} title={title} size={size}>
      <form onSubmit={submit} class="stack">
        {error ? <ErrorBlock error={error} /> : null}
        {toChildArray(children)}
        <div class="modal-foot" style={{ margin: '20px -20px -16px' }}>
          <Button onClick={onClose} disabled={busy}>
            Cancel
          </Button>
          <Button type="submit" variant={danger ? 'danger' : 'primary'} solid={danger} loading={busy} disabled={disabled}>
            {submitLabel}
          </Button>
        </div>
      </form>
    </Modal>
  );
}

export function ConfirmModal({ open, onClose, title, children, confirmLabel = 'Confirm', onConfirm, danger = true, requireText }: { open: boolean; onClose: () => void; title: ComponentChildren; children?: ComponentChildren; confirmLabel?: string; onConfirm: () => Promise<unknown> | void; danger?: boolean; requireText?: string }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<unknown>(null);
  const [typed, setTyped] = useState('');
  useEffect(() => {
    if (open) {
      setError(null);
      setTyped('');
    }
  }, [open]);
  const go = async () => {
    setBusy(true);
    setError(null);
    try {
      await onConfirm();
      onClose();
    } catch (e) {
      setError(e);
    } finally {
      setBusy(false);
    }
  };
  return (
    <Modal
      open={open}
      onClose={busy ? () => {} : onClose}
      title={title}
      footer={
        <>
          <Button onClick={onClose} disabled={busy}>
            Cancel
          </Button>
          <Button variant={danger ? 'danger' : 'primary'} solid={danger} loading={busy} disabled={!!requireText && typed !== requireText} onClick={go} data-autofocus={!requireText || undefined}>
            {confirmLabel}
          </Button>
        </>
      }
    >
      <div class="stack-sm">
        {error ? <ErrorBlock error={error} /> : null}
        <div class="muted">{children}</div>
        {requireText ? <Input label={<>Type <code>{requireText}</code> to confirm</>} value={typed} onValue={setTyped} autoComplete="off" /> : null}
      </div>
    </Modal>
  );
}

// ---------- menu ----------
/** A button that opens a panel. The panel is a popover, like the list of a
 *  Select, so tables and cards that scroll or clip don't cut it off. */
export function Menu({ trigger, children, align = 'right', panelClass }: { trigger: (p: { open: boolean; toggle: () => void }) => ComponentChildren; children: (close: () => void) => ComponentChildren; align?: 'left' | 'right'; panelClass?: string }) {
  const [open, setOpen] = useState(false);
  const wrap = useRef<HTMLDivElement>(null);
  const panel = useRef<HTMLDivElement>(null);
  useClickOutside(wrap, () => setOpen(false), open);

  // Under the button, or above it when there is more room there.
  const place = () => {
    const p = panel.current;
    if (!p || !wrap.current) return;
    const r = wrap.current.getBoundingClientRect();
    if (!r.width || r.bottom < 0 || r.top > innerHeight) return setOpen(false);
    const edge = 8;
    // The bar at the side of the window opens its menus next to it (look.css).
    const side = getComputedStyle(p).getPropertyValue('--menu-at').trim() === 'side';
    const from = side ? r.top : r.bottom + 6;
    const to = side ? r.bottom : r.top - 6;
    const below = innerHeight - edge - from;
    const above = to - edge;
    const full = p.scrollHeight + 2;
    const up = below < full && above > below;
    const room = Math.min(innerHeight - 2 * edge, Math.max(120, up ? above : below));
    const height = Math.min(full, room);
    p.style.maxHeight = `${room}px`;
    const x = side ? r.right + 12 : align === 'left' ? r.left : r.right - p.offsetWidth;
    p.style.left = `${Math.max(edge, Math.min(x, document.documentElement.clientWidth - p.offsetWidth - edge))}px`;
    p.style.top = `${Math.max(edge, Math.min(up ? to - height : from, innerHeight - height - edge))}px`;
    p.classList.toggle('up', up);
  };
  // After every render, since the row the button is in may have moved.
  useLayoutEffect(() => {
    const p = panel.current;
    if (!open || !p) return;
    if (p.showPopover && !p.matches(':popover-open')) p.showPopover();
    place();
  });
  useLayoutEffect(() => {
    const p = panel.current;
    if (!open || !p) return;
    const onScroll = (e: Event) => {
      if (!p.contains(e.target as Node)) place();
    };
    // What it lists may still be loading when it opens.
    const size = new ResizeObserver(place);
    size.observe(p);
    addEventListener('resize', place);
    document.addEventListener('scroll', onScroll, true);
    return () => {
      size.disconnect();
      removeEventListener('resize', place);
      document.removeEventListener('scroll', onScroll, true);
    };
  }, [open]);

  return (
    <div class="menu-wrap" ref={wrap}>
      {trigger({ open, toggle: () => setOpen((o) => !o) })}
      {open ? (
        <div class={cls('menu', align === 'left' && 'left', panelClass)} role="menu" ref={panel} popover="manual">
          {children(() => setOpen(false))}
        </div>
      ) : null}
    </div>
  );
}

// ---------- pagination ----------
export function Pager({ page, totalPages, total, onPage }: { page: number; totalPages: number; total?: number; onPage: (p: number) => void }) {
  if (totalPages <= 1 && !total) return null;
  return (
    <div class="pagination">
      <span>
        Page {page} of {Math.max(1, totalPages)}
        {total !== undefined ? ` · ${total} total` : ''}
      </span>
      <div class="row">
        <Button size="sm" icon aria-label="Previous page" disabled={page <= 1} onClick={() => onPage(page - 1)}>
          <ChevronLeft />
        </Button>
        <Button size="sm" icon aria-label="Next page" disabled={page >= totalPages} onClick={() => onPage(page + 1)}>
          <ChevronRight />
        </Button>
      </div>
    </div>
  );
}

// ---------- form state ----------
export function useForm<T extends Record<string, any>>(initial: T) {
  const [values, setValues] = useState<T>(initial);
  const [errors, setErrors] = useState<Record<string, string>>({});
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<unknown>(null);
  const set = <K extends keyof T>(k: K) => (v: T[K]) => {
    setValues((prev) => ({ ...prev, [k]: v }));
    if (errors[k as string]) setErrors((e) => ({ ...e, [k as string]: '' }));
  };
  const submit = (fn: (v: T) => Promise<unknown>) => async (e?: Event) => {
    e?.preventDefault();
    setBusy(true);
    setError(null);
    setErrors({});
    try {
      await fn(values);
    } catch (err) {
      setError(err);
      if (err instanceof ApiError) setErrors(err.fields);
    } finally {
      setBusy(false);
    }
  };
  return { values, setValues, set, errors, setErrors, busy, error, setError, submit, reset: () => setValues(initial) };
}
