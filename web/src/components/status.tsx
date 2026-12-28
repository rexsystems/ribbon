import { Badge } from './ui';

export type PowerState = 'running' | 'starting' | 'stopping' | 'offline' | string;

export function stateKind(state?: string | null): 'ok' | 'warn' | 'danger' | undefined {
  switch (state) {
    case 'running':
      return 'ok';
    case 'starting':
    case 'stopping':
      return 'warn';
    case 'offline':
      return 'danger';
    default:
      return undefined;
  }
}

export function stateLabel(state?: string | null): string {
  if (!state) return 'Unknown';
  return state.charAt(0).toUpperCase() + state.slice(1);
}

/** Server-level status (installing, suspended, ...) wins over power state. */
export function ServerStatus({ status, state, suspended, transferring }: { status?: string | null; state?: string | null; suspended?: boolean; transferring?: boolean }) {
  if (suspended || status === 'suspended') return <Badge kind="danger">Suspended</Badge>;
  if (transferring) return <Badge kind="warn" dot>Transferring</Badge>;
  if (status === 'installing') return <Badge kind="warn" dot>Installing</Badge>;
  if (status === 'install_failed') return <Badge kind="danger">Install failed</Badge>;
  if (status === 'reinstall_failed') return <Badge kind="danger">Reinstall failed</Badge>;
  if (status === 'restoring_backup') return <Badge kind="warn" dot>Restoring backup</Badge>;
  if (!state) return <Badge>Unknown</Badge>;
  return (
    <Badge kind={stateKind(state)} dot>
      {stateLabel(state)}
    </Badge>
  );
}
