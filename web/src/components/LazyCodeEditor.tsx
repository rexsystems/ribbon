import { lazy } from '@/lib/lazy';
import type { CodeEditorProps } from './CodeEditor';

/** CodeMirror is only fetched when an editor is actually shown. */
export const LazyCodeEditor = lazy<CodeEditorProps>(() => import('./CodeEditor'));
