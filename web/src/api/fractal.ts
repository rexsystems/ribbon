export interface FractalItem<T = any> {
  object: string;
  attributes: T & { relationships?: Record<string, any> };
  meta?: Record<string, any>;
}
export interface Pagination {
  total: number;
  count: number;
  per_page: number;
  current_page: number;
  total_pages: number;
}
export interface FractalList<T = any> {
  object: 'list';
  data: FractalItem<T>[];
  meta?: { pagination?: Pagination; [k: string]: any };
}
export interface Paginated<T> {
  items: T[];
  pagination: Pagination;
  meta: Record<string, any>;
}

export function items<T>(res: FractalList<T>): T[] {
  return (res?.data || []).map((d) => d.attributes);
}

export function paginated<T>(res: FractalList<T>): Paginated<T> {
  const list = items(res);
  return {
    items: list,
    meta: res?.meta || {},
    pagination: res?.meta?.pagination || { total: list.length, count: list.length, per_page: list.length, current_page: 1, total_pages: 1 },
  };
}

/** Get an included relationship list as plain attribute objects. */
export function rel<T = any>(obj: any, name: string): T[] {
  const r = obj?.relationships?.[name];
  if (!r) return [];
  if (Array.isArray(r.data)) return r.data.map((d: any) => d.attributes);
  return [];
}
export function relOne<T = any>(obj: any, name: string): T | null {
  const r = obj?.relationships?.[name];
  if (!r || r.object === 'null_resource') return null;
  return (r.attributes as T) ?? null;
}
