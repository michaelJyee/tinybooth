// The phone remote's page, on a pretend iPhone and with a pretend Mac.
import { readFileSync } from "node:fs";
import { test as base, expect } from "./base.js";

const KEY = "0123456789abcdef0123456789abcdef";
const HOLD_MS = 1500; // as in remote.js
const read = (path) => readFileSync(new URL(path, import.meta.url), "utf8");

// An answer of the Mac. A test in app/src/remote.rs checks that the real
// one has the same fields.
const STATUS = JSON.parse(read("status.json"));
const FILES = {
  "/": ["text/html", read("../remote/index.html")],
  "/remote.css": ["text/css", read("../remote/remote.css")],
  "/remote.js": ["text/javascript", read("../remote/remote.js")],
  "/icon.svg": ["image/svg+xml", read("../ui/icon.svg")],
};

/** Plays the part of app/src/remote.rs. When something is pressed it only says
    "starting" or "finishing"; what comes after that is up to the test. */
class Mac {
  constructor(page) {
    this.page = page;
    this.status = { ...structuredClone(STATUS), last: null };
    this.pressed = []; // like "start 0": what, and for which take
    this.reachable = true;
    this.answer = 202; // to a press
  }

  recording(take = 1) {
    Object.assign(this.status, { phase: "recording", take, elapsed_ms: 65_000, last: null });
  }

  ended(outcome = {}) {
    Object.assign(this.status, { phase: "idle", elapsed_ms: null, last: { ...STATUS.last, ...outcome } });
  }

  async handle(route) {
    const request = route.request();
    const { pathname } = new URL(request.url());
    if (FILES[pathname]) {
      const [contentType, body] = FILES[pathname];
      return route.fulfill({ contentType, body });
    }
    if (!this.reachable) return route.abort();
    if (request.headers()["x-tinybooth-key"] !== KEY) return route.fulfill({ status: 401 });
    if (pathname === "/api/status") return route.fulfill({ json: this.status });
    const what = pathname.replace("/api/", "");
    this.pressed.push(`${what} ${request.postDataJSON().take}`);
    if (this.answer === 202) {
      // As the real one: before it answers.
      if (what === "start") Object.assign(this.status, { phase: "starting", take: this.status.take + 1, last: null });
      else this.status.phase = "finishing";
    }
    return route.fulfill({ status: this.answer });
  }

  async open(key = KEY) {
    await this.page.route("http://mac.test/**", (route) => this.handle(route));
    await this.page.goto(`http://mac.test/#${key}`);
  }
}

const test = base.extend({
  mac: async ({ page }, use) => use(new Mac(page)),
});

const title = (page) => page.locator("#panel h2");
const button = (page) => page.locator("#button");
/** Longer than a button that just became "Record" ignores presses. */
const settle = (page) => page.waitForTimeout(800);

async function fingerDown(page) {
  const box = await button(page).boundingBox();
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  await page.mouse.down();
}

test("starts, but only says so once the Mac does", async ({ page, mac }) => {
  await mac.open();
  await expect(title(page)).toHaveText("Ready");
  await expect(page.locator("#inputs li")).toHaveCount(2);
  await settle(page);
  await button(page).tap();
  await expect(title(page)).toHaveText("Starting…");
  await expect(button(page)).toBeDisabled();
  expect(mac.pressed).toEqual(["start 0"]);

  await page.waitForTimeout(1000);
  await expect(title(page)).toHaveText("Starting…");
  mac.recording();
  await expect(title(page)).toHaveText("Recording");
  await expect(page.locator("#time")).toHaveText(/^00:01:0\d$/);
});

test("holding Stop stops once, and letting go does nothing more", async ({ page, mac }) => {
  mac.recording(3);
  await mac.open();
  await expect(title(page)).toHaveText("Recording");
  await fingerDown(page);
  await expect(button(page)).toHaveText("Keep holding…");
  await expect.poll(() => mac.pressed).toEqual(["stop 3"]);
  mac.ended();
  await expect(title(page)).toHaveText("Saved");
  await expect(page.locator("#panel")).toContainText("12 min 47 sec");
  await page.mouse.up();
  await page.waitForTimeout(500);
  await expect(title(page)).toHaveText("Saved"); // "Done" wasn't pressed
  await button(page).tap();
  await expect(title(page)).toHaveText("Ready");
  expect(mac.pressed).toEqual(["stop 3"]);
});

test("letting go early keeps recording, and offers another way", async ({ page, mac }) => {
  mac.recording();
  await mac.open();
  await expect(title(page)).toHaveText("Recording");
  await fingerDown(page);
  await page.waitForTimeout(HOLD_MS / 2);
  await page.mouse.up();
  const instead = page.getByRole("button", { name: "Tap here to stop" });
  await expect(instead).toBeVisible();
  await page.waitForTimeout(HOLD_MS + 500);
  expect(mac.pressed).toEqual([]);
  await instead.tap();
  await expect.poll(() => mac.pressed).toEqual(["stop 1"]);
});

test("a button that changes under the finger isn't pressed", async ({ page, mac }) => {
  await mac.open();
  await expect(title(page)).toHaveText("Ready");
  await settle(page);
  await fingerDown(page);
  mac.recording(); // started on the Mac, just then
  await expect(title(page)).toHaveText("Recording");
  await page.mouse.up();
  await page.waitForTimeout(500);
  await expect(button(page)).toHaveText("Stop");
  expect(mac.pressed).toEqual([]);
});

test("a lost connection never looks like a stopped recording", async ({ page, mac }) => {
  mac.recording();
  await mac.open();
  await expect(title(page)).toHaveText("Recording");
  mac.reachable = false;
  await expect(title(page)).toHaveText("Status unknown");
  await expect(page.locator("#panel")).toContainText("Last seen: recording at 00:01:05");
  mac.reachable = true;
  await expect(title(page)).toHaveText("Recording");
});

test("after unlocking the phone, nothing old is shown", async ({ page, mac }) => {
  mac.recording();
  await mac.open();
  await expect(title(page)).toHaveText("Recording");
  const setHidden = (hidden) => page.evaluate((h) => {
    Object.defineProperty(document, "hidden", { value: h, configurable: true });
    document.dispatchEvent(new Event("visibilitychange"));
  }, hidden);
  await setHidden(true);
  mac.reachable = false;
  await setHidden(false);
  await expect(title(page)).not.toHaveText("Recording");
  await expect(title(page)).toHaveText("Status unknown");
  mac.ended();
  mac.reachable = true;
  await expect(title(page)).toHaveText("Saved");
});

test("an old code or no code asks for the new one", async ({ page, mac }) => {
  await mac.open("f".repeat(32));
  await expect(title(page)).toHaveText("Link expired");
  await expect(button(page)).toBeHidden();
  await page.goto("about:blank");
  await page.goto("http://mac.test/");
  await expect(title(page)).toHaveText("Link expired");
});

test("says why it couldn't start, and can try again", async ({ page, mac }) => {
  await mac.open();
  await expect(title(page)).toHaveText("Ready");
  mac.status.take = 1;
  mac.ended({ started: false, files: 0, error: "the <b>camera</b> is busy" });
  await expect(title(page)).toHaveText("Couldn’t start");
  await expect(page.locator("#panel")).toContainText("The <b>camera</b> is busy");
  await expect(page.locator("#hint")).toHaveText("Nothing was recorded");
  await settle(page);
  await button(page).tap();
  await expect.poll(() => mac.pressed).toEqual(["start 1"]);
});

test("says so when a file couldn't be saved", async ({ page, mac }) => {
  mac.recording();
  await mac.open();
  await expect(title(page)).toHaveText("Recording");
  mac.ended({ files: 1, failed: 1 });
  await expect(page.locator("#panel")).toContainText("1 file on your Mac");
  await expect(page.locator("#panel")).toContainText("1 input couldn’t be saved");
});

test("warns about an input that has a problem", async ({ page, mac }) => {
  mac.recording();
  Object.assign(mac.status.inputs[1], { health: "dropping", problem: "data lost" });
  await mac.open();
  await expect(page.locator("#warn")).toHaveText("Host mic is dropping audio");
  mac.status.inputs[1].health = "good";
  await expect(page.locator("#warn")).toHaveText("");
});

test("warns about a microphone that is silent or too loud", async ({ page, mac }) => {
  mac.recording();
  Object.assign(mac.status.inputs[1], { health: "struggling", problem: "no sound" });
  await mac.open();
  await expect(page.locator("#warn")).toHaveText("Host mic: no sound");
  await expect(page.locator("#inputs .is-bad .note")).toHaveText("No sound");
  mac.status.inputs[1].problem = "too loud";
  await expect(page.locator("#warn")).toHaveText("Host mic: too loud");
});

test("warns when the Mac's disk fills up", async ({ page, mac }) => {
  await mac.open();
  const warn = page.locator("#warn");
  await expect(title(page)).toHaveText("Ready");
  await expect(warn).toHaveText("");
  mac.status.disk = { level: "low", text: "about 25 min left" };
  await expect(warn).toHaveText("Low disk space on your Mac: about 25 min left");

  // Lost sound matters more than a disk that lasts a while...
  mac.recording();
  Object.assign(mac.status.inputs[1], { health: "dropping", problem: "data lost" });
  await expect(warn).toHaveText("Host mic is dropping audio");
  // ...but not more than one that's nearly full.
  mac.status.disk = { level: "critical", text: "about 4 min left" };
  await expect(warn).toHaveText("Your Mac’s disk is almost full: about 4 min left");
  mac.status.disk = null;
  await expect(warn).toHaveText("Host mic is dropping audio");
});

test("says so when a tap didn't get through", async ({ page, mac }) => {
  mac.answer = 500;
  await mac.open();
  await expect(title(page)).toHaveText("Ready");
  await settle(page);
  await button(page).tap();
  await expect(page.locator("#hint")).toHaveText("That didn’t get through. Try again.");
  await expect(title(page)).toHaveText("Ready");
});

test("how a take ended before the page was opened is old news", async ({ page, mac }) => {
  mac.status.take = 4;
  mac.ended();
  await mac.open();
  await expect(title(page)).toHaveText("Ready");
});

const SIZES = {
  "an iPhone": { width: 390, height: 664 },
  "a small iPhone": { width: 375, height: 547 },
  "a very small screen": { width: 320, height: 460 },
  "a phone on its side": { width: 667, height: 320 },
};
for (const [name, size] of Object.entries(SIZES)) {
  test(`with many inputs, only their list scrolls on ${name}`, async ({ page, mac }) => {
    await page.setViewportSize(size);
    mac.recording();
    mac.status.inputs = Array.from({ length: 14 }, (_, i) => ({ ...STATUS.inputs[0], name: `Camera ${i + 1}` }));
    Object.assign(mac.status.inputs[12], { health: "dropping", problem: "data lost" });
    mac.status.disk = { level: "critical", text: "less than 1 min left" }; // the longest warning
    await mac.open();
    await expect(title(page)).toHaveText("Recording");

    // How much of each is out of view.
    const hidden = () => page.evaluate(() => Object.fromEntries(["#panel", "#inputs", "html"].map((s) => {
      const e = document.querySelector(s);
      return [s, e.scrollHeight - e.clientHeight];
    })));
    const parts = await hidden();
    expect(parts["#panel"]).toBeLessThanOrEqual(0);
    expect(parts.html).toBeLessThanOrEqual(0);
    expect(parts["#inputs"]).toBeGreaterThan(100);
    for (const part of [title(page), page.locator("#time"), page.locator("#warn"), button(page)]) {
      await expect(part).toBeInViewport({ ratio: 1 });
    }
    await expect(page.locator("#inputs .is-bad")).toBeInViewport({ ratio: 0.9 }); // though it's the 13th

    // It stays where it was scrolled to while the status keeps coming in.
    await page.locator("#inputs").evaluate((list) => { list.scrollTop = 1e6; });
    await expect(page.getByText("Camera 14")).toBeInViewport({ ratio: 0.9 });
    await page.waitForTimeout(1000);
    await expect(page.getByText("Camera 14")).toBeInViewport({ ratio: 0.9 });

    mac.ended();
    await expect(title(page)).toHaveText("Saved");
    expect((await hidden())["#panel"]).toBeLessThanOrEqual(0);
  });
}
