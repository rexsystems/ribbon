import { useMemo, useState } from 'preact/hooks';
import { initials } from '@/lib/format';
import { md5 } from '@/lib/md5';

/** The Gravatar of an address. Until it is there, or when it can't be loaded, the initials. */
export function Avatar({ email, name, size = 30 }: { email?: string; name: string; size?: number }) {
  const [failed, setFailed] = useState(false);
  const url = useMemo(() => (email ? `https://gravatar.com/avatar/${md5(email.trim().toLowerCase())}?d=identicon&s=${size * 2}` : null), [email, size]);
  return (
    <span class="avatar" style={{ width: size, height: size, fontSize: Math.round(size * 0.36) }}>
      <span aria-hidden="true">{initials(name)}</span>
      {url && !failed ? (
        <img src={url} alt="" width={size} height={size} referrerpolicy="no-referrer" onError={() => setFailed(true)} onLoad={(e) => (e.currentTarget as HTMLImageElement).classList.add('loaded')} />
      ) : null}
    </span>
  );
}
