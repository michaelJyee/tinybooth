// Make docs/images/tracks.svg: every source goes to its own file.
//
//   node tools/make-illustration.mjs
//
// Uses the drawn scenes of the UI preview (app/ui-dev/scenes.js). The dots
// move with SVG animation, which also plays in GitHub's README.
import { readFileSync, writeFileSync } from "node:fs";

const root = new URL("..", import.meta.url);
const read = (path) => readFileSync(new URL(path, root), "utf8");

globalThis.window = {};
Date.now = () => 0; // the scenes sway with the time; keep the output the same
new Function(read("app/ui-dev/scenes.js"))();

// An SVG placed inside this one; its ids get a prefix so they can't clash.
let count = 0;
function place(svg, x, y, w, h, viewBox) {
  const id = `s${count++}-`;
  const inside = svg.replace(/<\?xml.*?\?>|<!--[\s\S]*?-->/g, "").replace(/^\s*<svg[^>]*>|<\/svg>\s*$/g, "")
    .replace(/\bid="/g, `id="${id}`).replace(/url\(#/g, `url(#${id}`).replace(/href="#/g, `href="#${id}`);
  return `<svg x="${x}" y="${y}" width="${w}" height="${h}" viewBox="${viewBox}">${inside}</svg>`;
}
const scene = (kind, label) => decodeURIComponent(window.previewScene({ kind, label, app: null }).split(",").slice(1).join(","));

const FONT = `font-family="-apple-system, BlinkMacSystemFont, 'Segoe UI', Helvetica, Arial, sans-serif"`;
const text = (x, y, size, fill, words, more = "") => `<text x="${x}" y="${y}" font-size="${size}" fill="${fill}" ${FONT} ${more}>${words}</text>`;

const tracks = [
  { name: "Host", what: "Camera", file: "cam0-host.mov", color: "#5b9dff", scene: scene("camera", "cam0") },
  { name: "Guest", what: "Camera", file: "cam1-guest.mov", color: "#ffb84d", scene: scene("camera", "cam1") },
  { name: "Host", what: "Microphone", file: "mic0-host.wav", color: "#3ddc84", seed: 1 },
  { name: "Guest", what: "Microphone", file: "mic1-guest.wav", color: "#ff7a70", seed: 2.4 },
  { name: "Slides", what: "Screen", file: "screen0-slides.mov", color: "#b78cff", scene: scene("screen", "screen0") },
];

const TOP = 74, ROW = 82, W = 960, H = TOP + tracks.length * ROW + 22;
const PIC = { w: 112, h: 63 };

const wave = (x, y, color, seed) => Array.from({ length: 15 }, (_, i) => {
  const h = 6 + 38 * Math.abs(Math.sin(i * 1.7 + seed) * Math.sin(i * 0.45 + seed));
  return `<rect x="${x + 13 + i * 6}" y="${(y + PIC.h / 2 - h / 2).toFixed(1)}" width="3" height="${h.toFixed(1)}" rx="1.5" fill="${color}"/>`;
}).join("");
const mic = (x, y, color) => `<g transform="translate(${x + PIC.w / 2} ${y + PIC.h / 2})" fill="none" stroke="${color}" stroke-width="3" stroke-linecap="round">
  <rect x="-7" y="-22" width="14" height="26" rx="7" fill="${color}"/><path d="M-14 -4a14 14 0 0 0 28 0M0 10V20M-8 20H8"/></g>`;

function picture(t, x, y, isFile, i) {
  const clip = `c${i}${isFile ? "f" : "s"}`;
  const inside = t.scene ? place(t.scene, x, y, PIC.w, PIC.h, "0 0 320 180") : isFile ? wave(x, y, t.color, t.seed) : mic(x, y, t.color);
  return `<clipPath id="${clip}"><rect x="${x}" y="${y}" width="${PIC.w}" height="${PIC.h}" rx="8"/></clipPath>
  <g clip-path="url(#${clip})"><rect x="${x}" y="${y}" width="${PIC.w}" height="${PIC.h}" fill="#2a2a30"/>${inside}</g>
  <rect x="${x}" y="${y}" width="${PIC.w}" height="${PIC.h}" rx="8" fill="none" stroke="${isFile ? t.color : "#4a4a52"}" stroke-width="${isFile ? 2 : 1}"/>`;
}

const LANE = { from: 262, to: 640 };
const lanes = tracks.map((t, i) => {
  const y = TOP + i * ROW, mid = y + PIC.h / 2;
  const dots = [0, 1, 2].map((n) => `<circle cx="${LANE.from + 126 * n + 40}" cy="${mid}" r="4.5" fill="${t.color}">
    <animate attributeName="cx" from="${LANE.from}" to="${LANE.to}" dur="3.6s" begin="${(-1.2 * n - i * 0.25).toFixed(2)}s" repeatCount="indefinite"/></circle>`).join("");
  return `<path d="M${LANE.from} ${mid}H${LANE.to}" stroke="${t.color}" stroke-width="2.5" stroke-linecap="round" opacity=".45"/>${dots}
  <path d="M${LANE.to + 1} ${mid - 7}l9 7l-9 7" fill="none" stroke="${t.color}" stroke-width="3" stroke-linecap="round" stroke-linejoin="round"/>
  ${picture(t, 32, y, false, i)}
  ${text(158, mid - 2, 16, "#f2f2f4", t.name, 'font-weight="600"')}${text(158, mid + 17, 13, "#9a9aa3", t.what)}
  ${picture(t, 668, y, true, i)}
  ${text(794, mid + 5, 15, "#f2f2f4", t.file, 'font-weight="600"')}`;
}).join("\n");

const boxTop = 14, boxHeight = H - 28; // the logo sits above the lanes
const svg = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${W} ${H}" width="${W}" height="${H}" role="img" aria-label="Two cameras, two microphones and a screen each go through Tinybooth into their own file">
<rect width="${W}" height="${H}" rx="18" fill="#17171a"/>
${text(32, 42, 13, "#9a9aa3", "WHAT YOU RECORD", 'font-weight="600" letter-spacing="1"')}
${text(668, 42, 13, "#9a9aa3", "WHAT YOU GET", 'font-weight="600" letter-spacing="1"')}
<rect x="372" y="${boxTop}" width="158" height="${boxHeight}" rx="16" fill="#232328" stroke="#3a3a42"/>
${lanes}
${place(read("app/icons/icon.svg"), 388, 26, 28, 28, "ICONBOX")}
${text(425, 46, 17, "#f2f2f4", "Tinybooth", 'font-weight="600"')}
</svg>
`;
const iconBox = read("app/icons/icon.svg").match(/viewBox="([^"]+)"/)[1];
writeFileSync(new URL("docs/images/tracks.svg", root), svg.replace("ICONBOX", iconBox));
console.log("made docs/images/tracks.svg");
