import type { Extension } from '@codemirror/state';
import { json, jsonParseLinter } from '@codemirror/lang-json';
import { linter } from '@codemirror/lint';

const check = jsonParseLinter();

/** JSON with the first syntax error underlined. An empty file isn't an error. */
export function jsonWithErrors(): Extension {
  return [json(), linter((view) => (/\S/.test(view.state.sliceDoc(0, 2000)) ? check(view) : []), { delay: 400 })];
}
