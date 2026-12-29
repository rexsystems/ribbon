import { useEffect, useRef, useState } from 'preact/hooks';
import { files } from '@/api/client';
import { settings } from '@/api/admin';
import { user } from '@/lib/store';
import { toast } from '@/lib/toast';
import { Checkbox, FormModal } from '@/components/ui';
import { useServer } from './context';

const ASKS = /you need to agree to the eula in order to run the server/i;
const ACCEPTED = /^\s*eula\s*=\s*true\s*$/im;

/** Asks to accept the Minecraft EULA when the server stops because of it, then starts it again. */
export function EulaPrompt() {
  const { id, socket, can } = useServer();
  const [open, setOpen] = useState(false);
  const [always, setAlways] = useState(false);
  const busy = useRef(false);
  const quietUntil = useRef(0);
  const allowed = can('file.update') && can('file.create');

  useEffect(() => {
    if (!allowed) return;
    let alive = true;
    const check = async (lines: string[]) => {
      if (busy.current || Date.now() < quietUntil.current || !lines.some((l) => ASKS.test(l))) return;
      busy.current = true;
      // The line stays in the log after accepting, so the file decides.
      const text = await files.contents(id, '/eula.txt').catch(() => '');
      busy.current = false;
      if (alive && !ACCEPTED.test(text)) setOpen(true);
    };
    check(socket.lines);
    const off = socket.on('console output', (...ls) => void check(ls));
    return () => {
      alive = false;
      off();
    };
  }, [socket, id, allowed]);

  const close = () => {
    // The daemon restarts a stopped server once by itself: don't ask again for that.
    quietUntil.current = Date.now() + 60_000;
    setOpen(false);
  };
  const accept = async () => {
    await files.write(id, '/eula.txt', 'eula=true\n');
    if (always) await settings.update({ eula_auto_accept: true });
    const start = socket.state.value === 'offline';
    if (can(start ? 'control.start' : 'control.restart')) {
      socket.power(start ? 'start' : 'restart');
      toast('EULA accepted, starting the server.');
    } else toast('EULA accepted. Start the server to continue.');
  };

  return (
    <FormModal open={open} onClose={close} title="Accept the Minecraft EULA" submitLabel="Accept and start" onSubmit={accept}>
      <p>
        This server won't run until the{' '}
        <a href="https://aka.ms/MinecraftEULA" target="_blank" rel="noreferrer">
          Minecraft EULA
        </a>{' '}
        is accepted. Accepting writes <code>eula=true</code> to eula.txt.
      </p>
      {user.value?.admin ? <Checkbox checked={always} onChange={setAlways} label="Accept it on every server from now on" desc="You can turn this off in Admin > Settings." /> : null}
    </FormModal>
  );
}
