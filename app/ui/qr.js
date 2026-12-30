// The phone remote's QR code, made of characters. It appears like the app's
// name in the intro (intro.js): out of a field of moving characters. Then the
// characters keep changing while a slow wave of light passes through. When a
// phone connects, green spreads out from the middle.
//
// It has to stay easy to scan. So every dark square is a solid dark tile with a
// character on top, never a character alone; the three corner squares, which
// scanners look for first, have no characters; and the margin stays empty.
// Colors here don't follow dark mode, as many scanners need dark on light.
//
//   qrArt.show(canvas, rows)   start; rows is ["## #…", …], one per line
//   qrArt.connected(true)      go green (false: back to blue)
//   qrArt.stop()
"use strict";
const qrArt = (() => {
  // Appearing, in milliseconds: a ring uncovers the field, then the squares
  // settle from the middle outwards, each after a short scramble.
  const RING = 500;
  const SETTLE_AT = 600;
  const SETTLE = 750;
  const SCRAMBLE = 260;
  const FORM = SETTLE_AT + SETTLE; // the whole code is there
  const RIPPLE = 900; // ms for a new color to reach the corners
  const WAVE = 4200; // ms between waves of light
  const MARGIN = 4; // empty squares all around, needed by scanners
  const FRAME = 1000 / 30;
  const RAMP = " .:-=+*#%@"; // from empty to dense
  const CHARS = "#%&@$*+=<>/\\|TINYBOOTH";
  const PAPER = "#ffffff";
  const MUTED = "#74747c";
  // Even the light one is dark enough on white.
  const BLUE = { tile: [20, 40, 84], lit: [43, 92, 184], char: "#a9c4ff" };
  const GREEN = { tile: [12, 66, 36], lit: [22, 112, 60], char: "#a6ecbd" };

  const still = matchMedia("(prefers-reduced-motion: reduce)");
  let canvas = null;
  let code = []; // rows
  let start = 0;
  let last = -Infinity;
  let request = 0;
  let color = { now: BLUE, before: BLUE, at: -Infinity };

  const clamp = (v) => Math.min(1, Math.max(0, v));
  /** A fixed random number (0 to 1) for each square. */
  const noise = (x, y) => {
    const n = Math.sin(x * 127.1 + y * 311.7) * 43758.5453;
    return n - Math.floor(n);
  };
  const mix = (a, b, k) => `rgb(${a.map((v, i) => Math.round(v + (b[i] - v) * k)).join()})`;

  /** The three big corner squares. */
  const isCorner = (x, y, n) => (x < 7 && (y < 7 || y >= n - 7)) || (x >= n - 7 && y < 7);

  function draw(now) {
    const n = code.length;
    const cells = n + 2 * MARGIN;
    const side = Math.round(canvas.clientWidth * (window.devicePixelRatio || 1));
    if (canvas.width !== side) canvas.width = canvas.height = side;
    const ctx = canvas.getContext("2d");
    const edge = (i) => Math.round((i * side) / cells); // whole pixels: no gaps
    const cell = side / cells;
    ctx.fillStyle = PAPER;
    ctx.fillRect(0, 0, side, side);
    ctx.font = `700 ${cell * 1.05}px Menlo, "SF Mono", Consolas, monospace`;
    ctx.textAlign = "center";
    ctx.textBaseline = "middle";

    const calm = still.matches;
    const t = calm ? Infinity : now - start;
    const seconds = now / 1000;
    const middle = (n - 1) / 2;
    const far = Math.hypot(middle, middle);
    const wave = calm ? -1 : ((t % WAVE) / WAVE) * 1.8 - 0.4; // across the code, 0 to 1

    for (let y = -MARGIN; y < n + MARGIN; y++) {
      for (let x = -MARGIN; x < n + MARGIN; x++) {
        const left = edge(x + MARGIN);
        const top = edge(y + MARGIN);
        const distance = Math.hypot(x - middle, y - middle) / far;
        const typed = CHARS[Math.floor(noise(x + Math.floor(now / 70), y) * CHARS.length)];
        const print = (char, style, alpha) => {
          ctx.globalAlpha = alpha;
          ctx.fillStyle = style;
          ctx.fillText(char, left + cell / 2, top + cell * 0.54);
          ctx.globalAlpha = 1;
        };

        const settles = SETTLE_AT + SETTLE * (0.6 * Math.min(1, distance) + 0.4 * noise(x, y));
        if (t < settles) {
          const inCode = code[y]?.[x] === "#";
          if (inCode && t > settles - SCRAMBLE) print(typed, mix(BLUE.lit, BLUE.tile, 0.3), 0.9);
          else field(x - middle, y - middle, t, (t / RING) * (far + 6) - distance * far, print);
          continue;
        }
        if (code[y]?.[x] !== "#") continue;

        const reached = calm || now - color.at > distance * RIPPLE;
        const { tile, lit, char } = reached ? color.now : color.before;
        const front = calm ? 0 : clamp(1 - Math.abs((now - color.at) / RIPPLE - distance) * 6);
        const across = (x + y) / (2 * n);
        const light = Math.max(front, clamp(1 - Math.abs(across - wave) * 5));
        ctx.fillStyle = mix(tile, lit, light);
        ctx.fillRect(left, top, edge(x + MARGIN + 1) - left, edge(y + MARGIN + 1) - top);
        if (isCorner(x, y, n)) continue;
        // Each square changes in its own time, about every two seconds.
        const turn = calm ? 0 : Math.floor(seconds * 0.5 + noise(y, x) * 7);
        const steady = CHARS[Math.floor(noise(x + turn * 13, y) * CHARS.length)];
        print(light > 0.6 ? typed : steady, char, 0.5 + 0.35 * light);
      }
    }
  }

  /** One character of the field, as in the intro: slow waves bending each other.
      `behind` is how far the ring has passed this square. */
  function field(dx, dy, t, behind, print) {
    if (behind < 0) return;
    const seconds = t / 1000;
    const px = dx * 0.13;
    const py = dy * 0.13;
    const bend = Math.sin(py * 1.7 + seconds * 0.9) + Math.cos(px * 1.3 - seconds * 0.7);
    const waves = Math.sin(px * 2 + py * 1.4 + bend * 1.8 + seconds) * Math.cos(py * 2.2 - px - bend + seconds * 0.6);
    const value = clamp(waves * 0.5 + 0.5 + Math.max(0, 1 - behind / 5) * 0.7);
    const char = RAMP[Math.min(RAMP.length - 1, Math.floor(value * RAMP.length))];
    const blue = `rgb(${BLUE.lit.join()})`;
    if (behind < 3) print(char, blue, 0.95);
    else if (value > 0.72) print(char, blue, 0.6);
    else print(char, MUTED, value > 0.4 ? 0.5 : 0.3);
  }

  function frame(now) {
    request = requestAnimationFrame(frame);
    if (now - last < FRAME - 2) return;
    last = now;
    draw(now);
  }

  function stop() {
    cancelAnimationFrame(request);
  }

  return {
    show(on, rows) {
      stop();
      canvas = on;
      code = rows;
      start = performance.now();
      last = -Infinity;
      request = requestAnimationFrame(frame);
    },
    connected(yes) {
      const next = yes ? GREEN : BLUE;
      if (next !== color.now) color = { now: next, before: color.now, at: performance.now() };
    },
    stop,
  };
})();
