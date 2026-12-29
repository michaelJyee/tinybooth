// The intro when the app opens: the icon and name appear out of a field of
// moving characters, which then opens up to show the app. The app loads behind
// it meanwhile. A click or any key skips it.
//
// Everything is text on a grid of character cells, drawn on one canvas. What
// a frame looks like only depends on the time since the start.
"use strict";
(() => {
  const root = document.getElementById("intro");
  if (!root) return;

  // Milliseconds. The end of one part overlaps the start of the next.
  const LOGO_AT = 250;
  const WORD_AT = 650;
  const TAGLINE_AT = 1450;
  const EXIT_AT = 2700;
  const EXIT_TIME = 650;
  const FRAME = 1000 / 30;

  const RAMP = " .:-=+*#%@"; // from empty to dense
  const SCRAMBLE = "#%&@$*+=<>/\\|";
  const TAGLINE = "F r e e   T o o l s";
  const LETTERS = {
    T: ["████████╗", "╚══██╔══╝", "   ██║   ", "   ██║   ", "   ██║   ", "   ╚═╝   "],
    I: ["██╗", "██║", "██║", "██║", "██║", "╚═╝"],
    N: ["███╗   ██╗", "████╗  ██║", "██╔██╗ ██║", "██║╚██╗██║", "██║ ╚████║", "╚═╝  ╚═══╝"],
    Y: ["██╗   ██╗", "╚██╗ ██╔╝", " ╚████╔╝ ", "  ╚██╔╝  ", "   ██║   ", "   ╚═╝   "],
    B: ["██████╗ ", "██╔══██╗", "██████╔╝", "██╔══██╗", "██████╔╝", "╚═════╝ "],
    O: [" ██████╗ ", "██╔═══██╗", "██║   ██║", "██║   ██║", "╚██████╔╝", " ╚═════╝ "],
    H: ["██╗  ██╗", "██║  ██║", "███████║", "██╔══██║", "██║  ██║", "╚═╝  ╚═╝"],
  };
  const WORD = [0, 1, 2, 3, 4, 5].map((row) => [..."TINYBOOTH"].map((c) => LETTERS[c][row]).join(""));
  const LOGO_ROWS = 15;
  const LOGO_COLS = 29;
  const ART_ROWS = LOGO_ROWS + 2 + WORD.length + 2 + 1;
  const CELL_SHAPE = 1.95; // height / width

  const canvas = root.querySelector("canvas");
  const ctx = canvas.getContext("2d");
  const still = matchMedia("(prefers-reduced-motion: reduce)").matches;
  const frozenAt = Number(root.dataset.time) || 0; // only set by the browser preview
  let grid = null;
  let start = performance.now();
  let lastFrame = -Infinity;

  const clamp = (v) => Math.min(1, Math.max(0, v));
  /** A fixed random number (0 to 1) for each cell. */
  const noise = (x, y) => {
    const n = Math.sin(x * 127.1 + y * 311.7) * 43758.5453;
    return n - Math.floor(n);
  };

  /** What the icon (icon.svg) shows at (x, y), both 0 to 1: a layer and a
      character. */
  function logoAt(x, y) {
    const inRound = (left, top, right, bottom, r) => {
      const dx = Math.max(left + r - x, x - (right - r), 0);
      const dy = Math.max(top + r - y, y - (bottom - r), 0);
      return x >= left && x <= right && y >= top && y <= bottom && dx * dx + dy * dy <= r * r;
    };
    if (!inRound(0, 0, 1, 1, 0.22)) return null;
    const dot = Math.hypot(x - 0.69, y - 0.7);
    if (dot < 0.1) return ["red", "@"];
    if (dot < 0.165) return ["text", "O"];
    if (inRound(0.18, 0.24, 0.66, 0.36, 0.02)) return ["text", "="];
    if (inRound(0.18, 0.44, 0.82, 0.56, 0.02)) return ["text", "="];
    if (inRound(0.18, 0.64, 0.54, 0.76, 0.02)) return ["text", "="];
    return ["blue", "#"];
  }

  /** Fit the grid to the window and place the art in the middle of it. */
  function layout() {
    const width = root.clientWidth;
    const height = root.clientHeight;
    const cw = Math.min(12, width / (WORD[0].length + 6), height / (ART_ROWS + 6) / CELL_SHAPE);
    const ch = cw * CELL_SHAPE;
    const scale = window.devicePixelRatio || 1;
    canvas.width = Math.round(width * scale);
    canvas.height = Math.round(height * scale);
    ctx.setTransform(scale, 0, 0, scale, 0, 0);
    const family = 'Menlo, "SF Mono", Consolas, monospace';
    ctx.font = `100px ${family}`;
    const font = `${(100 * cw) / ctx.measureText("#").width}px ${family}`;
    ctx.font = font; // each character is now exactly one cell wide
    ctx.textBaseline = "middle";

    const cols = Math.ceil(width / cw);
    const rows = Math.ceil(height / ch);
    const top = Math.round((rows - ART_ROWS) / 2);
    const css = getComputedStyle(document.documentElement);
    const color = (name) => css.getPropertyValue(name).trim();
    grid = {
      width, height, cw, ch, cols, rows,
      art: new Map(), // cell number -> { layer, char, at: when it settles }
      middle: { x: cols / 2, y: top + LOGO_ROWS / 2 },
      colors: { bg: color("--bg"), text: color("--text"), muted: color("--muted"), blue: color("--select"), red: color("--accent") },
    };
    const put = (x, y, layer, char, at) => grid.art.set(y * cols + x, { layer, char, at });

    const logoLeft = Math.round((cols - LOGO_COLS) / 2);
    for (let y = 0; y < LOGO_ROWS; y++) {
      for (let x = 0; x < LOGO_COLS; x++) {
        const u = (x + 0.5) / LOGO_COLS;
        const v = (y + 0.5) / LOGO_ROWS;
        const cell = logoAt(u, v);
        const at = LOGO_AT + Math.hypot(u - 0.5, v - 0.5) * 500 + noise(x, y) * 300;
        if (cell) put(logoLeft + x, top + y, cell[0], cell[1], at);
      }
    }
    const wordTop = top + LOGO_ROWS + 2;
    const wordLeft = Math.round((cols - WORD[0].length) / 2);
    WORD.forEach((line, y) => [...line].forEach((char, x) => {
      const at = WORD_AT + (x / line.length) * 500 + noise(x, y + 50) * 250;
      if (char !== " ") put(wordLeft + x, wordTop + y, char === "█" ? "text" : "blue", char, at);
    }));
    const taglineLeft = Math.round((cols - TAGLINE.length) / 2);
    [...TAGLINE].forEach((char, x) => {
      if (char !== " ") put(taglineLeft + x, wordTop + WORD.length + 2, "text", char, TAGLINE_AT + x * 28);
    });
  }

  function draw(t) {
    const { width, height, cw, ch, cols, rows, art, middle, colors } = grid;
    const seconds = t / 1000;
    const exit = clamp((t - EXIT_AT) / EXIT_TIME);
    const reach = Math.hypot(cols / 2, rows * CELL_SHAPE * 0.6) + 8;
    const hole = exit > 0 ? exit * exit * (reach + 8) : -1; // radius, in cells

    ctx.clearRect(0, 0, width, height);
    // One line of text per row and layer: far fewer calls than one per cell.
    const layers = {};
    const layer = (name, color, alpha) => { layers[name] = { color, alpha, chars: null }; };
    layer("far", colors.muted, 0.22);
    layer("mid", colors.muted, 0.42);
    layer("near", colors.blue, 0.55);
    layer("ring", colors.blue, 0.95);
    layer("scramble", colors.blue, 0.8);
    layer("blue", colors.blue, 1);
    layer("text", colors.text, 1);
    layer("red", colors.red, still ? 1 : 0.75 + 0.25 * Math.cos(seconds * 7));

    const blocks = []; // the letters' solid parts
    const wave = seconds * 62; // the ring that uncovers the field
    for (let y = 0; y < rows; y++) {
      for (const l of Object.values(layers)) l.chars = null;
      const set = (name, x, char) => {
        const l = layers[name];
        l.chars ||= new Array(cols).fill(" ");
        l.chars[x] = char;
      };
      let from = -1; // start of the run of covered cells
      for (let x = 0; x <= cols; x++) {
        const dx = x - middle.x;
        const dy = (y - middle.y) * CELL_SHAPE;
        const distance = Math.hypot(dx, dy);
        const covered = x < cols && distance + noise(x, y) * 7 > hole;
        if (covered && from < 0) from = x;
        if (!covered && from >= 0) {
          ctx.fillStyle = colors.bg;
          ctx.fillRect(from * cw, y * ch, (x - from) * cw + 0.5, ch + 0.5);
          from = -1;
        }
        if (!covered) continue;
        // The edge of the opening glows.
        if (exit > 0 && distance < hole + 5) {
          set("ring", x, SCRAMBLE[Math.floor(noise(x + Math.floor(t / 60), y) * SCRAMBLE.length)]);
          continue;
        }
        const piece = art.get(y * cols + x);
        if (piece && t >= piece.at) {
          if (piece.char === "█") blocks.push([x, y]);
          else set(piece.layer, x, piece.char);
          continue;
        }
        if (piece && t >= piece.at - 260) {
          set("scramble", x, SCRAMBLE[Math.floor(noise(x + Math.floor(t / 45), y) * SCRAMBLE.length)]);
          continue;
        }
        const behind = wave - distance;
        if (behind < 0) continue;
        // Slow waves bending each other, quieter behind the art.
        const px = dx * 0.075;
        const py = dy * 0.05;
        const bend = Math.sin(py * 1.7 + seconds * 0.9) + Math.cos(px * 1.3 - seconds * 0.7);
        const field = Math.sin(px * 2 + py * 1.4 + bend * 1.8 + seconds) * Math.cos(py * 2.2 - px - bend + seconds * 0.6);
        const clear = clamp((Math.hypot(dx / 44, (y - rows / 2) / (ART_ROWS * 0.62)) - 0.75) * 2.2);
        const value = clamp((field * 0.5 + 0.5) * (0.12 + 0.88 * clear) + Math.max(0, 1 - behind / 7) * 0.7);
        const char = RAMP[Math.min(RAMP.length - 1, Math.floor(value * RAMP.length))];
        if (char !== " ") set(behind < 5 ? "ring" : value > 0.72 ? "near" : value > 0.4 ? "mid" : "far", x, char);
      }
      for (const { color, alpha, chars } of Object.values(layers)) {
        if (!chars) continue;
        ctx.globalAlpha = alpha;
        ctx.fillStyle = color;
        ctx.fillText(chars.join(""), 0, (y + 0.5) * ch);
      }
      ctx.globalAlpha = 1;
    }
    // Drawn, not typed: the font's own block leaves gaps between rows.
    ctx.fillStyle = colors.text;
    for (const [x, y] of blocks) ctx.fillRect(x * cw, y * ch, cw + 0.5, ch + 0.5);
  }

  function close() {
    removeEventListener("keydown", skip, true);
    removeEventListener("resize", layout);
    root.remove();
  }

  /** Jump to the end. The key does nothing else: space shouldn't record yet. */
  function skip(event) {
    if (event.metaKey) return; // ⌘Q and the like
    event.preventDefault();
    event.stopPropagation();
    start = Math.min(start, performance.now() - EXIT_AT);
  }

  function frame(now) {
    if (!root.isConnected) return;
    try {
      const t = frozenAt || now - start;
      if (t >= EXIT_AT + EXIT_TIME || (still && t >= EXIT_AT)) return close();
      if (now - lastFrame >= FRAME - 2) {
        lastFrame = now;
        // Reduced motion: only the finished picture.
        draw(still ? EXIT_AT - 1 : Math.max(0, t));
        root.classList.add("drawn"); // from here the canvas covers the app
      }
      requestAnimationFrame(frame);
    } catch (e) {
      console.error(e);
      close(); // never in the way of the app
    }
  }

  try {
    layout();
    addEventListener("resize", layout);
    addEventListener("keydown", skip, true);
    root.addEventListener("click", skip);
    requestAnimationFrame(frame);
  } catch (e) {
    console.error(e);
    close();
  }
})();
