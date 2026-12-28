import { createContext } from 'preact';
import { useContext } from 'preact/hooks';
import type { ServerWithMeta } from '@/api/client';
import type { ServerSocket } from '@/lib/socket';

export interface ServerCtx {
  id: string;
  data: ServerWithMeta;
  reload: () => Promise<void>;
  mutate: (fn: (prev: ServerWithMeta) => ServerWithMeta) => void;
  socket: ServerSocket;
  can: (perm: string | string[]) => boolean;
}

export const ServerContext = createContext<ServerCtx | null>(null);

export function useServer(): ServerCtx {
  const c = useContext(ServerContext);
  if (!c) throw new Error('useServer outside of a server page');
  return c;
}

export function makeCan(perms: string[]) {
  return (perm: string | string[]): boolean => {
    if (perms.includes('*')) return true;
    const list = Array.isArray(perm) ? perm : [perm];
    return list.some((p) => {
      if (p.endsWith('.*')) {
        const prefix = p.slice(0, -1);
        return perms.some((x) => x.startsWith(prefix));
      }
      return perms.includes(p);
    });
  };
}
