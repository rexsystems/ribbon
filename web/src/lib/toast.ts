import { signal } from '@preact/signals';
import { errorMessage } from './http';

export interface Toast {
  id: number;
  kind: 'ok' | 'danger' | 'info';
  text: string;
}

export const toasts = signal<Toast[]>([]);
let seq = 0;

export function toast(text: string, kind: Toast['kind'] = 'ok', ms = 4200) {
  const id = ++seq;
  toasts.value = [...toasts.value.slice(-4), { id, kind, text }];
  setTimeout(() => dismiss(id), ms);
}
toast.error = (e: unknown) => toast(errorMessage(e), 'danger', 6500);
toast.info = (text: string) => toast(text, 'info');

export function dismiss(id: number) {
  toasts.value = toasts.value.filter((t) => t.id !== id);
}
