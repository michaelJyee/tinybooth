// Drawn pictures for the UI preview's pretend cameras and screens: people at
// their microphones, slides, notes, a web page, a video call. Each is an SVG,
// 320×180 unless the window or phone has another shape. Used by mock-tauri.js.
"use strict";
window.previewScene = (() => {
  const rect = (x, y, w, h, fill, r = 0, extra = "") =>
    `<rect x="${x}" y="${y}" width="${w}" height="${h}" rx="${r}" fill="${fill}" ${extra}/>`;
  const circle = (x, y, r, fill, extra = "") => `<circle cx="${x}" cy="${y}" r="${r}" fill="${fill}" ${extra}/>`;
  const text = (x, y, size, fill, words, weight = 400) =>
    `<text x="${x}" y="${y}" font-size="${size}" font-weight="${weight}" fill="${fill}" font-family="-apple-system, Helvetica, sans-serif">${words}</text>`;
  // Lines of pretend text.
  const lines = (x, y, widths, fill, gap = 9, h = 3.5) =>
    widths.map((w, i) => rect(x, y + i * gap, w, h, fill, h / 2)).join("");

  // --- People ------------------------------------------------------------

  // Head and shoulders around x = 0, chin near y = 100. `sway` moves the head.
  function person({ skin, shade, hair, top, topShade, style, glasses, sway }) {
    const longHair = style === "long"
      ? `<path d="M-31 62C-34 24 34 24 31 62C32 88 38 104 34 122H-34C-38 104 -32 88 -31 62Z" fill="${hair}"/>` : "";
    const hairTop = style === "long"
      ? `<path d="M-26 66C-27 34 -8 30 4 32C22 33 28 46 26 68C20 60 12 52 6 44C-2 54 -16 58 -26 66Z" fill="${hair}"/>`
      : `<path d="M-26 62C-31 32 -10 24 6 27C24 28 30 42 26 62C24 56 22 52 20 49C8 52 -10 50 -19 47C-23 52 -25 57 -26 62Z" fill="${hair}"/>`;
    const beard = style === "beard"
      ? `<path d="M-25 70C-24 98 -12 106 0 106C12 106 24 98 25 70C21 80 14 82 9 80C4 78 -4 78 -9 80C-14 82 -21 80 -25 70Z" fill="${hair}"/>` : "";
    const specs = glasses
      ? `<g fill="none" stroke="#23252b" stroke-width="2"><rect x="-19" y="60" width="16" height="12" rx="5"/><rect x="3" y="60" width="16" height="12" rx="5"/><path d="M-3 65H3"/></g>` : "";
    return `
      <g transform="translate(${sway} 0)">${longHair}</g>
      <path d="M-68 190C-68 142 -46 128 -16 121H16C46 128 68 142 68 190Z" fill="${top}"/>
      <path d="M-18 120C-12 136 12 136 18 120L12 117H-12Z" fill="${topShade}"/>
      <path d="M-11 92H11V120C6 129 -6 129 -11 120Z" fill="${shade}"/>
      <g transform="translate(${sway} 0)">
        ${circle(-26, 70, 5.5, shade)}${circle(26, 70, 5.5, shade)}
        <path d="M-26 60C-26 34 26 34 26 60C27 90 14 104 0 104C-14 104 -27 90 -26 60Z" fill="${skin}"/>
        ${beard}
        ${circle(-11, 66, 2.6, "#23252b")}${circle(11, 66, 2.6, "#23252b")}
        <path d="M-16 57Q-11 54 -6 57M6 57Q11 54 16 57" stroke="${hair}" stroke-width="2.4" fill="none" stroke-linecap="round"/>
        <path d="M0 68Q4 76 -1 77" stroke="${shade}" stroke-width="2.2" fill="none" stroke-linecap="round"/>
        <path d="M-8 86Q0 94 8 86Z" fill="#fff" stroke="#a4483f" stroke-width="1.6" stroke-linejoin="round"/>
        ${specs}${hairTop}
        <path d="M-29 66C-32 16 32 16 29 66" stroke="#2b2d34" stroke-width="5" fill="none"/>
        ${rect(-35, 58, 11, 24, "#2b2d34", 5)}${rect(24, 58, 11, 24, "#2b2d34", 5)}
      </g>`;
  }

  // A podcast microphone on an arm coming in from the side (1 right, -1 left).
  const microphone = (x, side) => `
    <g transform="translate(${x} 0) scale(${side} 1)">
      <path d="M100 190L74 132L30 138" stroke="#1b1c20" stroke-width="5" fill="none" stroke-linejoin="round"/>
      <g transform="rotate(-14 20 134)">${rect(2, 123, 38, 20, "#2a2c32", 9)}${rect(2, 123, 15, 20, "#4a4d57", 9)}
      ${rect(24, 123, 2.5, 20, "#e5484d")}</g>
    </g>`;

  const HOST = { skin: "#e9b48f", shade: "#cf9169", hair: "#3a2a22", top: "#2f5d8c", topShade: "#234869", style: "beard", glasses: true };
  const GUEST = { skin: "#a96d49", shade: "#8a5437", hair: "#241a1a", top: "#d9a441", topShade: "#b98528", style: "long" };
  const THIRD = { skin: "#f0c4a4", shade: "#d99f7c", hair: "#a5562c", top: "#4f7f65", topShade: "#3c634e", style: "short" };

  function hostRoom(t) {
    const books = [[196, 24, "#c8553d"], [204, 20, "#e8c07d"], [212, 26, "#588b8b"], [220, 22, "#f2efe6"], [228, 25, "#7a5c8e"],
      [250, 23, "#588b8b"], [258, 26, "#e8c07d"], [266, 21, "#c8553d"]];
    return `<defs><linearGradient id="a" x2="1" y2="1"><stop stop-color="#54616f"/><stop offset="1" stop-color="#2e3641"/></linearGradient>
      <radialGradient id="b"><stop stop-color="#ffd58a" stop-opacity=".75"/><stop offset="1" stop-color="#ffd58a" stop-opacity="0"/></radialGradient></defs>
      ${rect(0, 0, 320, 180, "url(#a)")}
      ${rect(188, 54, 112, 5, "#8a623f")}${rect(188, 104, 112, 5, "#8a623f")}
      ${books.map(([x, h, c]) => rect(x, 54 - h, 7, h, c, 1)).join("")}
      ${rect(262, 84, 20, 20, "#d98f5f", 3)}${circle(266, 78, 9, "#5f9466")}${circle(278, 76, 10, "#6faa77")}
      ${circle(48, 62, 62, "url(#b)")}<path d="M34 46H62L70 74H26Z" fill="#ffe2a8"/>${rect(46, 74, 4, 110, "#23272e")}
      <g transform="translate(146 0)">${person({ ...HOST, sway: Math.sin(t) * 2 })}</g>${microphone(152, 1)}`;
  }

  function guestRoom(t) {
    return `<defs><linearGradient id="a" x2="0" y2="1"><stop stop-color="#e9ddcc"/><stop offset="1" stop-color="#cdb99e"/></linearGradient>
      <linearGradient id="b" x2="0" y2="1"><stop stop-color="#a9d3ea"/><stop offset="1" stop-color="#e6f2ef"/></linearGradient></defs>
      ${rect(0, 0, 320, 180, "url(#a)")}
      ${rect(18, 14, 84, 92, "#fbf8f2", 3)}${rect(23, 19, 74, 82, "url(#b)")}
      <path d="M23 101V84Q42 68 60 82T97 78V101Z" fill="#8fb996"/>${rect(58, 19, 4, 82, "#fbf8f2")}
      ${rect(236, 22, 52, 40, "#fbf8f2", 2)}${rect(241, 27, 42, 30, "#dd7f5c")}${circle(262, 42, 9, "#f6d59b")}
      <g fill="#4f8a62"><path d="M276 150C250 130 246 104 252 92C268 104 278 124 278 150Z"/><path d="M278 150C276 118 288 96 304 88C308 108 298 132 282 150Z"/></g>
      ${rect(260, 146, 38, 40, "#b8653f", 4)}
      <g transform="translate(172 0)">${person({ ...GUEST, sway: Math.sin(t + 2) * 2 })}</g>${microphone(166, -1)}`;
  }

  function wideRoom(t) {
    return `${rect(0, 0, 320, 180, "#3b4550")}${rect(0, 128, 320, 52, "#2a313a")}
      ${rect(134, 20, 52, 34, "#566270", 3)}${text(142, 41, 10, "#ffd58a", "ON AIR", 700)}
      <g transform="translate(88 48) scale(.62)">${person({ ...HOST, sway: Math.sin(t) * 2 })}</g>
      <g transform="translate(232 48) scale(.62)">${person({ ...GUEST, sway: Math.sin(t + 2) * 2 })}</g>
      <path d="M20 146H300L320 180H0Z" fill="#8a623f"/>${rect(116, 116, 9, 24, "#1b1c20", 4)}${rect(119, 138, 3, 12, "#1b1c20")}
      ${rect(196, 116, 9, 24, "#1b1c20", 4)}${rect(199, 138, 3, 12, "#1b1c20")}`;
  }

  // --- Screens -----------------------------------------------------------

  const slide = (x, y, scale) => `<svg x="${x}" y="${y}" width="${320 * scale}" height="${180 * scale}" viewBox="0 0 320 180">
      ${rect(0, 0, 320, 180, "#17324d")}${circle(286, 20, 74, "#1f4467")}
      ${text(26, 56, 11, "#7fc4e8", "EPISODE 12", 700)}${text(26, 84, 23, "#fff", "Recording at home", 700)}
      ${lines(26, 100, [120, 92], "#6f8ba5", 10, 4)}
      ${[34, 52, 44, 70].map((h, i) => rect(196 + i * 24, 152 - h, 16, h, i === 3 ? "#ffb454" : "#4aa3d1", 2)).join("")}</svg>`;

  // An app window with its title bar; `inside` is drawn from its top left.
  const appWindow = (x, y, w, h, bg, bar, inside) => `
    ${rect(x + 1, y + 3, w, h, "#000", 6, 'opacity=".25"')}${rect(x, y, w, h, bg, 6)}
    <path d="M${x} ${y + 14}V${y + 6}a6 6 0 0 1 6 -6H${x + w - 6}a6 6 0 0 1 6 6V${y + 14}Z" fill="${bar}"/>
    ${circle(x + 9, y + 7, 2.4, "#ff5f57")}${circle(x + 17, y + 7, 2.4, "#febc2e")}${circle(x + 25, y + 7, 2.4, "#28c840")}
    <g transform="translate(${x} ${y + 14})">${inside}</g>`;

  const keynote = (x, y, w, h) => appWindow(x, y, w, h, "#26282d", "#36393f",
    [0, 1, 2, 3].map((i) => rect(8, 8 + i * 27, 36, 20, i ? "#3f5871" : "#4aa3d1", 2)).join("") + slide(52, 8, (w - 60) / 320));

  const notes = (x, y, w, h) => appWindow(x, y, w, h, "#fffdf6", "#efe9d8",
    rect(0, 0, 74, h - 14, "#f6f0df") + rect(5, 8, 64, 24, "#ffd976", 4) + lines(10, 14, [42, 30], "#8f7a3c", 8, 3)
    + lines(10, 44, [46, 34], "#c9bf9f", 8, 3) + lines(10, 70, [38, 44], "#c9bf9f", 8, 3)
    + text(88, 24, 13, "#2b2b2b", "Questions", 700)
    + [96, 118, 82, 108, 90].map((n, i) => circle(92, 41 + i * 16, 3.4, i < 2 ? "#e6a817" : "#d9d2bd") + rect(102, 39 + i * 16, Math.min(n, w - 112), 4, "#a7a295", 2)).join(""));

  const safari = (x, y, w, h) => appWindow(x, y, w, h, "#fff", "#e6e8ec",
    `<g transform="translate(0 -14)">${rect(w / 2 - 50, 3, 100, 8, "#fff", 4)}</g>`
    + rect(0, 0, w, 48, "#f3d9c6") + `<path d="M0 48L${w * 0.3} 16L${w * 0.5} 36L${w * 0.72} 10L${w} 48Z" fill="#d98b66"/>${circle(w * 0.86, 14, 7, "#fff3d6")}`
    + text(14, 68, 13, "#23252b", "Show notes", 700) + lines(14, 78, [w * 0.52, w * 0.46, w * 0.5, w * 0.3].slice(0, h > 130 ? 4 : 2), "#c3c7cf", 10, 4)
    + rect(w * 0.66, 60, w * 0.27, h > 130 ? 44 : 28, "#dfe8f2", 4));

  // The same page in a tall window.
  const safariTall = (w, h) => safari(0, 0, w, h) + `<g transform="translate(0 136)">`
    + lines(14, 0, [w * 0.8, w * 0.74, w * 0.82, w * 0.5], "#c3c7cf", 10, 4)
    + rect(14, 48, w - 28, 62, "#cfe3da", 4) + circle(w / 2, 79, 14, "#6faa77")
    + lines(14, 122, [w * 0.78, w * 0.82, w * 0.7, w * 0.76, w * 0.4], "#c3c7cf", 10, 4) + "</g>";

  function call(t) {
    const tile = (x, y, bg, who, phase) => `<svg x="${x}" y="${y}" width="138" height="68" viewBox="-69 20 138 88" preserveAspectRatio="xMidYMid slice">
      ${rect(-100, 0, 200, 200, bg)}${person({ ...who, sway: Math.sin(t + phase) * 2 })}</svg>`;
    return `${rect(0, 0, 320, 180, "#17181c")}${tile(18, 10, "#5b6b7b", HOST, 0)}${tile(164, 10, "#d9c8b0", GUEST, 2)}
      ${tile(18, 84, "#9db4a5", THIRD, 4)}${rect(164, 84, 138, 68, "#2a2d34")}${circle(233, 118, 18, "#4d82e6")}${text(226, 124, 17, "#fff", "Y", 600)}
      ${[128, 148, 168, 188].map((x, i) => circle(x + 2, 166, 7, i === 3 ? "#ff453a" : "#3a3d46")).join("")}`;
  }

  const desktop = (inside, from, to) => `<defs><linearGradient id="w" x2="1" y2="1"><stop stop-color="${from}"/><stop offset="1" stop-color="${to}"/></linearGradient></defs>
    ${rect(0, 0, 320, 180, "url(#w)")}<path d="M0 130Q90 80 170 124T320 96V180H0Z" fill="#fff" opacity=".12"/>
    ${rect(0, 0, 320, 8, "#fff", 0, 'opacity=".35"')}${inside}
    ${rect(100, 163, 120, 14, "#fff", 5, 'opacity=".4"')}
    ${["#4d82e6", "#ffb454", "#32b45a", "#e5484d", "#8e6bd8", "#f2f2f4"].map((c, i) => rect(106 + i * 18.5, 165, 10, 10, c, 3)).join("")}`;

  // An iPhone's Home Screen.
  const phone = (w, h) => `<defs><linearGradient id="p" x2="0" y2="1"><stop stop-color="#5a8fd6"/><stop offset="1" stop-color="#e79a7c"/></linearGradient></defs>
    ${rect(0, 0, w, h, "url(#p)")}${text(14, 18, 9, "#fff", "9:41", 700)}${rect(w - 30, 11, 16, 8, "#fff", 2)}
    ${Array.from({ length: 20 }, (_, i) => rect(13 + (i % 4) * 33, 36 + Math.floor(i / 4) * 40, 23, 23,
      ["#4d82e6", "#ffb454", "#32b45a", "#e5484d", "#8e6bd8", "#f2f2f4", "#2b2f38"][(i * 3) % 7], 6)).join("")}
    ${rect(6, h - 44, w - 12, 38, "#fff", 12, 'opacity=".4"')}
    ${["#32b45a", "#1e88e5", "#f2f2f4", "#e5484d"].map((c, i) => rect(13 + i * 33, h - 37, 23, 23, c, 6)).join("")}`;

  return (device) => {
    const t = Date.now() / 1000;
    const app = device.app;
    const index = Number(device.label.replace(/\D/g, "")); // "cam1" → 1
    // A web page is laid out for its window: as many pixels, in that shape.
    const shape = app === "Safari" && device.size ? device.size.width / device.size.height : 320 / 180;
    const [w, h] = device.phone ? [148, 320] : [Math.round(Math.sqrt(57600 * shape)), Math.round(Math.sqrt(57600 / shape))];
    const picture = device.phone ? phone(w, h)
      : app === "Keynote" ? keynote(0, 0, 320, 180)
      : app === "Notes" ? notes(0, 0, 320, 180)
      : app === "Safari" ? (h > 220 ? safariTall : (...size) => safari(0, 0, ...size))(w, h)
      : app === "zoom.us" ? call(t)
      : device.kind === "screen"
        ? (index % 2 === 0 ? desktop(keynote(42, 18, 236, 138), "#3d5a98", "#8d5fa8")
          : desktop(notes(20, 24, 160, 122) + safari(128, 40, 172, 112), "#e08e6d", "#6b7fc4"))
        : [hostRoom, guestRoom, wideRoom][index % 3](t);
    const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="${w * 2}" height="${h * 2}" viewBox="0 0 ${w} ${h}">${picture}</svg>`;
    return `data:image/svg+xml,${encodeURIComponent(svg)}`;
  };
})();
