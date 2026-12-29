// The ribbon on the page: a strip of cloth in WebGL, thrown like a party
// streamer. It flies in as a roll, unrolls along a path, ripples and settles.
// No library: one strip of triangles, moved here and lit in a small shader.

const VERT = `
attribute vec3 pos; attribute vec3 nor; attribute vec3 tan; attribute float side;
uniform float aspect;
varying vec3 vN; varying vec3 vT; varying float vSide; varying float vZ;
void main() {
  float w = 6.0 - pos.z;
  gl_Position = vec4(pos.x * 6.0 / aspect, pos.y * 6.0, (-pos.z / 3.0) * w, w);
  vN = nor; vT = tan; vSide = side; vZ = pos.z;
}`;

const FRAG = `
precision highp float;
varying vec3 vN; varying vec3 vT; varying float vSide; varying float vZ;
void main() {
  float across = abs(vSide);
  vec3 N = normalize(vN), T = normalize(vT), V = vec3(0.0, 0.0, 1.0);
  bool front = !gl_FrontFacing;
  if (N.z < 0.0) N = -N;
  vec3 L = normalize(vec3(-0.45, 0.75, 0.62)), H = normalize(L + V);
  float d = 0.5 + 0.5 * dot(N, L);
  float th = dot(T, H);
  float satin = pow(max(0.0, 1.0 - th * th), 26.0) * smoothstep(0.35, 0.95, d);
  vec3 dark  = front ? vec3(0.42, 0.13, 0.02) : vec3(0.42, 0.37, 0.31);
  vec3 base  = front ? vec3(0.945, 0.50, 0.19) : vec3(0.957, 0.925, 0.867);
  vec3 shine = front ? vec3(1.0, 0.84, 0.64) : vec3(1.0);
  vec3 c = mix(dark, base, smoothstep(0.12, 0.86, d));
  c = mix(c, shine, satin * 0.55);
  c *= mix(0.62, 1.0, smoothstep(-1.0, 0.3, vZ));
  c *= 1.0 - 0.16 * smoothstep(0.86, 0.885, across) * (1.0 - smoothstep(0.915, 0.94, across));
  gl_FragColor = vec4(c, 1.0);
}`;

const N = 420; // steps along the ribbon
const SIDES = [-1, 0, 1]; // both edges and the middle, which ends earlier: the cut
const sub = (a, b) => [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
const add = (a, b, k = 1) => [a[0] + b[0] * k, a[1] + b[1] * k, a[2] + b[2] * k];
const cross = (a, b) => [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
const unit = (a) => {
  const l = Math.hypot(a[0], a[1], a[2]) || 1;
  return [a[0] / l, a[1] / l, a[2] / l];
};

const mix = (a, b, f) => [a[0] + (b[0] - a[0]) * f, a[1] + (b[1] - a[1]) * f, a[2] + (b[2] - a[2]) * f];
const dot = (a, b) => a[0] * b[0] + a[1] * b[1] + a[2] * b[2];

/** Evenly spaced points on a smooth curve through `pts`. */
function lay(pts) {
  // Points can be close together in a bend and far apart after it: the slopes
  // take the distances into account, or the curve would overshoot there.
  const gap = pts.slice(1).map((p, i) => Math.sqrt(Math.hypot(...sub(p, pts[i]))) || 1e-3);
  const slope = pts.map((p, i) => {
    if (!i) return sub(pts[1], p).map((v) => v / gap[0]);
    if (i === pts.length - 1) return sub(p, pts[i - 1]).map((v) => v / gap[i - 1]);
    const [g, h] = [gap[i - 1], gap[i]];
    return [0, 1, 2].map((c) => (((p[c] - pts[i - 1][c]) / g) * h + ((pts[i + 1][c] - p[c]) / h) * g) / (g + h));
  });
  const raw = [];
  for (let i = 0; i < pts.length - 1; i++)
    for (let k = 0; k < 60; k++) {
      const t = k / 60;
      const [t2, t3] = [t * t, t * t * t];
      raw.push(
        [0, 1, 2].map(
          (c) =>
            (2 * t3 - 3 * t2 + 1) * pts[i][c] +
            (t3 - 2 * t2 + t) * gap[i] * slope[i][c] +
            (3 * t2 - 2 * t3) * pts[i + 1][c] +
            (t3 - t2) * gap[i] * slope[i + 1][c]
        )
      );
    }
  raw.push(pts[pts.length - 1]);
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
 * opts.path(aspect): points in units of half the canvas height, 0,0 in the middle.
 *   Bends need a radius of more than half the width, or the cloth folds over
 *   itself, and strands that cross need depth between them.
 * opts.width, opts.turn(s): how the cloth is turned along its length
 */
function ribbon(canvas, opts) {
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
  const uni = { aspect: u('aspect') };

  const data = new Float32Array((N + 1) * 3 * 10);
  gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer());
  gl.bufferData(gl.ARRAY_BUFFER, data.byteLength, gl.DYNAMIC_DRAW);
  [['pos', 3], ['nor', 3], ['tan', 3], ['side', 1]].reduce((off, [name, size]) => {
    const l = gl.getAttribLocation(prog, name);
    gl.enableVertexAttribArray(l);
    gl.vertexAttribPointer(l, size, gl.FLOAT, false, 40, off);
    return off + size * 4;
  }, 0);
  const faces = [];
  for (let i = 0; i < N; i++)
    for (const c of [0, 1]) {
      const a = i * 3 + c;
      faces.push(a, a + 3, a + 1, a + 1, a + 3, a + 4);
    }
  gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER, gl.createBuffer());
  gl.bufferData(gl.ELEMENT_ARRAY_BUFFER, new Uint16Array(faces), gl.STATIC_DRAW);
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
    base = lay(opts.path(aspect));
    gl.viewport(0, 0, canvas.width, canvas.height);
  };

  const push = new Float32Array((N + 1) * 2);
  const speed = new Float32Array((N + 1) * 2);
  const hand = { x: 9, y: 9, vx: 0, vy: 0 };
  let born = -1; // when it was thrown, in seconds
  let last = 0;
  const FLY = opts.fly || 2.5;
  // It slows down but still moves when it runs out: coming to a full stop would
  // make the time below change without limit at the very end, and the tip jerk.
  const ease = (x) => x * (1.4 - 0.4 * x);
  const passed = (s) => (FLY * (1.4 - Math.sqrt(1.96 - 1.6 * s))) / 0.8; // when the roll went by here

  function shape(now) {
    const { out, len } = base;
    const t = calm.matches ? 99 : now - born;
    const head = t >= FLY ? 1 : ease(Math.max(0, t / FLY));
    const drift = calm.matches ? 0 : now;
    const lift = opts.scroll ? opts.scroll() : 0;
    const dt = Math.min(0.033, Math.max(0, now - last));
    last = now;
    const P = [];
    const turnAt = [];
    for (let i = 0; i <= N; i++) {
      const s = i / N;
      // It keeps rippling for a moment where it has just come off the roll.
      const age = Math.max(0, t - passed(s));
      const fresh = Math.exp(-1.5 * age);
      const loose = 0.35 + 0.65 * s;
      let y = 0.03 * loose * Math.sin(s * 11 - drift * 0.9) + 0.07 * fresh * Math.sin(age * 6.5 - s * 9);
      const z = 0.07 * loose * Math.sin(s * 8 - drift * 0.7 + 1) + 0.08 * fresh * Math.sin(age * 5 - s * 8);
      let x = 0.016 * loose * Math.sin(s * 7 + drift * 0.6);
      const p = out[i];
      // A hand moving through it drags the cloth along; springs bring it back.
      const dx = p[0] + push[i * 2] - hand.x;
      const dy = p[1] + push[i * 2 + 1] - hand.y;
      const near = Math.exp(-(dx * dx + dy * dy) / 0.12) * loose;
      for (const [k, v, d] of [[0, hand.vx, dx], [1, hand.vy, dy]]) {
        const j = i * 2 + k;
        speed[j] += (near * (v * 4 + d * 2.4) - push[j] * 26 - speed[j] * 5) * dt;
        push[j] += speed[j] * dt;
      }
      x += push[i * 2];
      y += push[i * 2 + 1];
      P.push([p[0] + x, p[1] + y, p[2] + z]);
      turnAt.push(opts.turn(s) + 0.2 * loose * Math.sin(s * 6 - drift * 0.55) + 0.3 * fresh * Math.sin(age * 5 - s * 7) + lift * (0.4 + s));
    }
    const slow = Math.exp(-9 * dt);
    hand.vx *= slow;
    hand.vy *= slow;

    // Carried along the curve without any twist of its own, so it can't flip
    // where the curve points at the viewer.
    const T = P.map((_, i) => unit(sub(P[Math.min(N, i + 1)], P[Math.max(0, i - 1)])));
    const A = [unit(cross(T[0], [0, 0, 1]))];
    for (let i = 1; i <= N; i++) A.push(unit(add(A[i - 1], T[i], -dot(A[i - 1], T[i]))));
    const W3 = P.map((_, i) => {
      const B = cross(T[i], A[i]);
      return [0, 1, 2].map((c) => A[i][c] * Math.sin(turnAt[i]) + B[c] * Math.cos(turnAt[i]));
    });

    const at = head * N;
    const k = Math.min(N - 1, Math.floor(at));
    const f = at - k;
    const hT = unit(mix(T[k], T[k + 1], f));
    const hW = unit(mix(W3[k], W3[k + 1], f));
    const hN = cross(hW, hT);
    const hP = mix(P[k], P[k + 1], f);
    const thick = 0.0085;
    const inner = 0.035;
    const R = Math.sqrt(inner * inner + len * (1 - head) * thick);
    const mid = add(hP, hN, R);
    const rows = [];
    for (let i = 0; i <= N; i++) {
      if (i <= at) rows.push([P[i], W3[i], T[i]]);
      else {
        // Still on the roll: a spiral that touches the path where it ends.
        const r = Math.sqrt(Math.max(inner * inner, R * R - len * (i / N - head) * thick));
        const a = (2 / thick) * (R - r);
        const [c, s] = [Math.cos(a), Math.sin(a)];
        rows.push([[0, 1, 2].map((q) => mid[q] - r * (hN[q] * c - hT[q] * s)), hW, [0, 1, 2].map((q) => hN[q] * s + hT[q] * c)]);
      }
    }
    // The middle stops short of the edges: a cut end, like the logo's.
    const cut = N - Math.round((W * 0.62 * N) / len);
    let o = 0;
    for (let i = 0; i <= N; i++)
      for (const side of SIDES) {
        const [p, w, tan] = rows[side ? i : Math.min(i, cut)];
        data.set(add(p, w, (side * W) / 2), o);
        data.set(cross(w, tan), o + 3);
        data.set(tan, o + 6);
        data[o + 9] = side;
        o += 10;
      }
  }

  let stale = false;
  function draw(ms) {
    // Resizing empties the canvas, so it happens right before drawing.
    if (stale) size();
    stale = false;
    shape(ms / 1000);
    gl.bufferSubData(gl.ARRAY_BUFFER, 0, data);
    gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
    gl.uniform1f(uni.aspect, aspect);
    gl.drawElements(gl.TRIANGLES, N * 12, gl.UNSIGNED_SHORT, 0);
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
    stale = true;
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
