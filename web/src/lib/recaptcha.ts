import { config } from './store';

// Invisible reCAPTCHA v2, only loaded when an admin turned it on.
let loading: Promise<any> | null = null;
function load(): Promise<any> {
  if ((window as any).grecaptcha?.execute) return Promise.resolve((window as any).grecaptcha);
  if (!loading) {
    loading = new Promise((resolve, reject) => {
      (window as any).__rxRecaptchaReady = () => resolve((window as any).grecaptcha);
      const s = document.createElement('script');
      s.src = 'https://www.google.com/recaptcha/api.js?onload=__rxRecaptchaReady&render=explicit';
      s.async = true;
      s.onerror = () => {
        loading = null;
        reject(new Error('Could not load reCAPTCHA.'));
      };
      document.head.appendChild(s);
    });
  }
  return loading;
}

let widget: number | null = null;
let pending: ((t: string) => void) | null = null;

export async function recaptchaToken(): Promise<string | null> {
  const rc = config.value.recaptcha;
  if (!rc?.enabled || !rc.site_key) return null;
  const g = await load();
  if (widget === null) {
    const el = document.createElement('div');
    document.body.appendChild(el);
    widget = g.render(el, { sitekey: rc.site_key, size: 'invisible', callback: (t: string) => pending?.(t) });
  }
  return new Promise((resolve) => {
    pending = (t) => {
      pending = null;
      resolve(t);
    };
    g.reset(widget);
    g.execute(widget);
  });
}
