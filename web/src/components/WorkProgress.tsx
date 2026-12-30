import type { NodeWork } from '@/api/client';
import { bytes, cls } from '@/lib/format';

/** What each stage is called; '' is before the first one. */
const STAGES: Record<string, string> = {
  '': 'Starting',
  archiving: 'Packing the files',
  checksum: 'Checking the archive',
  uploading: 'Uploading to the backup storage',
  stopping: 'Stopping the server',
  deleting: 'Deleting the old files',
  restoring: 'Restoring the files',
  sending: 'Sending the files',
  finishing: 'The new node is unpacking the rest',
};

/** How far a backup, a restore or a move to another node is. */
export function WorkProgress({ work, label }: { work: NodeWork; label: string }) {
  const known = work.progress;
  const percent = known === null ? null : Math.floor(known * 100);
  return (
    <div class="work-progress">
      <div class="spread xs">
        <span class="faint">{STAGES[work.stage || ''] ?? 'Working'}</span>
        {percent !== null ? (
          <span class="nowrap tabular">
            {percent}% <span class="faint">of {bytes(work.total)}</span>
          </span>
        ) : null}
      </div>
      <div class={cls('meter', known === null && 'busy')} role="progressbar" aria-label={label} aria-valuemin={0} aria-valuemax={100} aria-valuenow={percent ?? undefined}>
        <span style={known === null ? undefined : { transform: `scaleX(${known})` }} />
      </div>
    </div>
  );
}
