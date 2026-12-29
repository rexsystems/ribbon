// The ribbon on the page: a strip of cloth in WebGL, thrown like a party
// streamer. It flies in as a roll, unrolls along a path, ripples and settles.
// No library: one strip of triangles, moved here and lit in a small shader.

const VERT = `
attribute vec3 pos; attribute vec3 nor; attribute vec3 tan; attribute vec2 uv;
uniform float aspect;
varying vec3 vN; varying vec3 vT; varying vec2 vUv; varying float vZ;
void main() {
  float w = 6.0 - pos.z;
  gl_Position = vec4(pos.x * 6.0 / aspect, pos.y * 6.0, (-pos.z / 3.0) * w, w);
  vN = nor; vT = tan; vUv = uv; vZ = pos.z;
}`;

const FRAG = `
precision highp float;
varying vec3 vN; varying vec3 vT; varying vec2 vUv; varying float vZ;
uniform float len; uniform float width;
void main() {
  // Both ends are cut like the ribbon in the logo.
  float across = abs(vUv.y * 2.0 - 1.0);
  float notch = width * 0.62 * (1.0 - across);
  if (len - vUv.x < notch) discard;
  vec3 N = normalize(vN), T = normalize(vT), V = vec3(0.0, 0.0, 1.0);
  bool front = dot(N, V) > 0.0;
  if (!front) N = -N;
  vec3 L = normalize(vec3(-0.45, 0.75, 0.62)), H = normalize(L + V);
  float d = 0.5 + 0.5 * dot(N, L);
  float th = dot(T, H);
  float satin = pow(max(0.0, 1.0 - th * th), 26.0) * smoothstep(0.35, 0.95, d);
  vec3 dark  = front ? vec3(0.42, 0.13, 0.02) : vec3(0.42, 0.37, 0.31);
  vec3 base  = front ? vec3(0.945, 0.50, 0.19) : vec3(0.957, 0.925, 0.867);
  vec3 shine = front ? vec3(1.0, 0.84, 0.64) : vec3(1.0);
  vec3 c = mix(dark, base, smoothstep(0.12, 0.86, d));
  c = mix(c, shine, satin * 0.55);
  c *= mix(0.62, 1.0, smoothstep(-0.7, 0.35, vZ));
  c *= 1.0 - 0.16 * smoothstep(0.86, 0.885, across) * (1.0 - smoothstep(0.915, 0.94, across));
  gl_FragColor = vec4(c, 1.0);
}`;

const N = 420; // steps along the ribbon
const ACROSS = 2;
const sub = (a, b) => [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
const add = (a, b, k = 1) => [a[0] + b[0] * k, a[1] + b[1] * k, a[2] + b[2] * k];
const cross = (a, b) => [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
const unit = (a) => {
  const l = Math.hypot(a[0], a[1], a[2]) || 1;
  return [a[0] / l, a[1] / l, a[2] / l];
};

/** Evenly spaced points on a smooth curve through `pts`. */
function lay(pts) {
  const at = (i) => pts[Math.max(0, Math.min(pts.length - 1, i))];
  const raw = [];
  for (let i = 0; i < pts.length - 1; i++)
    for (let k = 0; k < 60; k++) {
      const t = k / 60;
      raw.push(
        [0, 1, 2].map((c) => {
          const [a, b, d, e] = [at(i - 1)[c], at(i)[c], at(i + 1)[c], at(i + 2)[c]];
          return 0.5 * (2 * b + (d - a) * t + (2 * a - 5 * b + 4 * d - e) * t * t + (3 * b - a - 3 * d + e) * t * t * t);
        })
      );
    }
  raw.push(at(pts.length - 1));
  const run = [0];
  for (let i = 1; i < raw.length; i++) run.push(run[i - 1] + Math.hypot(...sub(raw[i], raw[i - 1])));
  const len = run[run.length - 1];
  const out = [];
  for (let i = 0, j = 0; i <= N; i++) {
    const want = (len * i) / N;
    while (j < run.length - 2 && run[j + 1] < want) j++;
    const f = (want - run[j]) / (run[j + 1] - run[j] || 1);
    out.push(add(raw[j], sub(raw[j + 1], raw[j]), f));
  }
  return { out, len };
}

/**
 * opts.path(aspect): points in units of half the canvas height, x in half widths
 * opts.width, opts.turn(s): how the cloth is turned along its length
 */
export function ribbon(canvas, opts) {
  const gl = canvas.getContext('webgl', { antialias: true, alpha: true, premultipliedAlpha: true });
  if (!gl) return null;
  const calm = matchMedia('(prefers-reduced-motion: reduce)');
  const shader = (type, src) => {
    const s = gl.createShader(type);
    gl.shaderSource(s, src);
    gl.compileShader(s);
    return s;
  };
  const prog = gl.createProgram();
  gl.attachShader(prog, shader(gl.VERTEX_SHADER, VERT));
  gl.attachShader(prog, shader(gl.FRAGMENT_SHADER, FRAG));
  gl.linkProgram(prog);
  if (!gl.getProgramParameter(prog, gl.LINK_STATUS)) return null;
  gl.useProgram(prog);
  const u = (n) => gl.getUniformLocation(prog, n);
  const uni = { aspect: u('aspect'), len: u('len'), width: u('width') };

  const data = new Float32Array((N + 1) * ACROSS * 11);
  const buf = gl.createBuffer();
  gl.bindBuffer(gl.ARRAY_BUFFER, buf);
  gl.bufferData(gl.ARRAY_BUFFER, data.byteLength, gl.DYNAMIC_DRAW);
  [['pos', 3], ['nor', 3], ['tan', 3], ['uv', 2]].reduce((off, [name, size]) => {
    const l = gl.getAttribLocation(prog, name);
    gl.enableVertexAttribArray(l);
    gl.vertexAttribPointer(l, size, gl.FLOAT, false, 44, off);
    return off + size * 4;
  }, 0);
  gl.enable(gl.DEPTH_TEST);
  gl.clearColor(0, 0, 0, 0);

  let aspect = 1;
  let W = opts.width;
  let base = null;
  const size = () => {
    const r = canvas.getBoundingClientRect();
    const dpr = Math.min(devicePixelRatio || 1, 2);
    canvas.width = Math.max(1, Math.round(r.width * dpr));
    canvas.height = Math.max(1, Math.round(r.height * dpr));
    aspect = canvas.width / canvas.height;
    W = opts.width * (aspect < 0.8 ? 0.72 : 1);
    base = lay(opts.path(aspect).map(([x, y, z]) => [x * aspect, y, z]));
    gl.viewport(0, 0, canvas.width, canvas.height);
  };

  const push = new Float32Array((N + 1) * 2);
  const speed = new Float32Array((N + 1) * 2);
  const hand = { x: 9, y: 9, vx: 0, vy: 0 };
  let born = -1; // when it was thrown, in seconds
  let last = 0;
  const FLY = opts.fly || 2.5;
  const ease = (x) => 1 - Math.pow(1 - x, 2.6);
  const passed = (s) => FLY * (1 - Math.pow(1 - s, 1 / 2.6)); // when the roll went by here

  function shape(now) {
    const { out, len } = base;
    const t = calm.matches ? 99 : now - born;
    const head = t >= FLY ? 1 : ease(Math.max(0, t / FLY));
    const drift = calm.matches ? 0 : now;
    const lift = opts.scroll ? opts.scroll() : 0;
    const dt = Math.min(0.04, now - last || 0.016);
    last = now;
    const P = [];
    const turnAt = [];
    for (let i = 0; i <= N; i++) {
      const s = i / N;
      // It keeps rippling for a moment where it has just come off the roll.
      const age = Math.max(0, t - passed(s));
      const fresh = Math.exp(-1.5 * age);
      const loose = 0.35 + 0.65 * s;
      let y = 0.03 * loose * Math.sin(s * 11 - drift * 0.9) + 0.11 * fresh * Math.sin(age * 9 - s * 16);
      let z = 0.09 * loose * Math.sin(s * 8 - drift * 0.7 + 1) + 0.16 * fresh * Math.sin(age * 7 - s * 13);
      let x = 0.016 * loose * Math.sin(s * 7 + drift * 0.6);
      const p = out[i];
      // A hand moving through it drags the cloth along; springs bring it back.
      const dx = p[0] + push[i * 2] - hand.x;
      const dy = p[1] + push[i * 2 + 1] - hand.y;
      const near = Math.exp(-(dx * dx + dy * dy) / 0.07) * loose;
      for (const [k, v, d] of [[0, hand.vx, dx], [1, hand.vy, dy]]) {
        const j = i * 2 + k;
        speed[j] += (near * (v * 5 + d * 3.2) - push[j] * 26 - speed[j] * 4.2) * dt;
        push[j] += speed[j] * dt;
      }
      x += push[i * 2];
      y += push[i * 2 + 1];
      P.push([p[0] + x, p[1] + y, p[2] + z]);
      turnAt.push(opts.turn(s) + 0.22 * loose * Math.sin(s * 6 - drift * 0.55) + 0.5 * fresh * Math.sin(age * 6 - s * 9) + lift * (0.4 + s));
    }
    hand.vx *= 0.86;
    hand.vy *= 0.86;

    const frame = (i) => {
      const T = unit(sub(P[Math.min(N, i + 1)], P[Math.max(0, i - 1)]));
      const A = unit(cross(T, [0.05, 0.1, 1]));
      const B = cross(T, A);
      // Next to the roll the cloth lies the way the roll does.
      const free = Math.min(1, Math.max(0, (head - i / N) / 0.16));
      const soft = head >= 1 ? 1 : free * free * (3 - 2 * free);
      const a = 0.95 + (turnAt[i] - 0.95) * soft;
      const w = [0, 1, 2].map((c) => A[c] * Math.sin(a) + B[c] * Math.cos(a));
      return { T, w, n: cross(w, T) };
    };
    const hi = Math.min(N, Math.floor(head * N));
    const h = frame(hi);
    const rest = len * (1 - hi / N);
    const thick = 0.0085;
    const inner = 0.035;
    const R = Math.sqrt(inner * inner + rest * thick);
    const mid = add(P[hi], h.n, R);
    let o = 0;
    for (let i = 0; i <= N; i++) {
      let p = P[i];
      let f;
      if (i <= hi) f = frame(i);
      else {
        // Still on the roll: a spiral that touches the path where it ends.
        const q = (len * (i - hi)) / N;
        const r = Math.sqrt(Math.max(inner * inner, R * R - q * thick));
        const a = (2 / thick) * (R - r);
        const [c, s] = [Math.cos(a), Math.sin(a)];
        p = [0, 1, 2].map((k) => mid[k] - r * (h.n[k] * c - h.T[k] * s));
        const T = [0, 1, 2].map((k) => h.n[k] * s + h.T[k] * c);
        f = { T, w: h.w, n: cross(h.w, T) };
      }
      for (const v of [0, 1]) {
        const e = add(p, f.w, (v - 0.5) * W);
        data.set([...e, ...f.n, ...f.T, (len * i) / N, v], o);
        o += 11;
      }
    }
    return len;
  }

  function draw(ms) {
    const len = shape(ms / 1000);
    gl.bufferSubData(gl.ARRAY_BUFFER, 0, data);
    gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
    gl.uniform1f(uni.aspect, aspect);
    gl.uniform1f(uni.len, len);
    gl.uniform1f(uni.width, W);
    gl.drawArrays(gl.TRIANGLE_STRIP, 0, (N + 1) * ACROSS);
  }

  let raf = 0;
  let seen = false;
  const loop = (ms) => {
    raf = 0;
    draw(ms);
    if (seen && !document.hidden && !calm.matches) raf = requestAnimationFrame(loop);
  };
  const wake = () => {
    if (!raf && seen && !document.hidden) raf = requestAnimationFrame(loop);
  };
  const cast = () => {
    push.fill(0);
    speed.fill(0);
    born = performance.now() / 1000;
    wake();
  };

  size();
  new ResizeObserver(() => {
    size();
    wake();
  }).observe(canvas);
  new IntersectionObserver(([e]) => {
    seen = e.isIntersecting;
    if (seen && born < 0 && e.intersectionRatio >= (opts.when || 0)) cast();
    wake();
  }, { threshold: [0, opts.when || 0] }).observe(canvas);
  document.addEventListener('visibilitychange', wake);
  calm.addEventListener('change', wake);
  addEventListener(
    'pointermove',
    (e) => {
      if (!seen || calm.matches) return;
      const r = canvas.getBoundingClientRect();
      const x = (((e.clientX - r.left) / r.width) * 2 - 1) * aspect;
      const y = 1 - ((e.clientY - r.top) / r.height) * 2;
      if (hand.x < 8) {
        hand.vx += Math.max(-0.5, Math.min(0.5, x - hand.x));
        hand.vy += Math.max(-0.5, Math.min(0.5, y - hand.y));
      }
      hand.x = x;
      hand.y = y;
    },
    { passive: true }
  );
  canvas.addEventListener('webglcontextlost', () => canvas.remove());
  return { cast };
}
