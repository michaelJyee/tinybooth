// The app's window, with pretend devices.
import { fileURLToPath, pathToFileURL } from "node:url";
import { test, expect } from "./base.js";

const PAGE = pathToFileURL(fileURLToPath(new URL("../../target/ui-preview/index.html", import.meta.url)));

/** Open the window. `options` are those of mock-tauri.js. */
async function open(page, options = "select=fake-cam-0,fake-mic-0") {
  await page.goto(`${PAGE}#${options}`);
  await expect(page.locator("#intro")).toHaveCount(0); // the mock skips it
  await expect(page.locator("#profile-name")).not.toHaveText("…");
}

/** What the Rust side says when the phone starts or stops. */
const fromPhone = (page, event) => page.evaluate((e) => window.mockEmit("remote", e), event);
const invoke = (page, command, args) =>
  page.evaluate(([c, a]) => window.__TAURI__.core.invoke(c, a), [command, args]);

test("a key skips the intro, and does nothing else", async ({ page }) => {
  await page.goto(`${PAGE}#select=fake-mic-0&intro=0`);
  await expect(page.locator("#intro")).toBeVisible();
  await page.keyboard.press("Space");
  await expect(page.locator("#intro")).toHaveCount(0);
  await expect(page.locator("#record")).toHaveText("Record");
  await page.locator("#record").click();
  await expect(page.locator("#record")).toHaveText("Stop");
});

test("records a take", async ({ page }) => {
  await open(page);
  const record = page.locator("#record");
  await expect(page.locator("#dock-sub")).toHaveText("2 sources → 2 files");
  await record.click();
  await expect(record).toHaveText("Stop");
  await expect(page.locator("#timer")).not.toHaveText("00:00:00");
  await expect(page.locator("#profile-button")).toBeDisabled();

  await record.click();
  await expect(page.locator("#result-title")).toHaveText("Recording saved");
  await expect(page.locator("#result-files > li")).toHaveCount(2);
  await page.locator("#result-done").click();
  await expect(page.locator("#result")).toBeHidden();
  await expect(record).toHaveText("Record");
  await expect(record).toBeEnabled();
});

test("records take after take", async ({ page }) => {
  await open(page);
  for (let take = 0; take < 5; take++) {
    await page.locator("#record").click();
    await expect(page.locator("#record")).toHaveText("Stop");
    await page.locator("#record").click();
    await expect(page.locator("#result-title")).toHaveText("Recording saved");
    await page.locator("#result-done").click();
  }
  await expect(page.locator("#record")).toHaveText("Record");
});

test("the space bar starts and stops", async ({ page }) => {
  await open(page);
  await page.keyboard.press("Space");
  await expect(page.locator("#record")).toHaveText("Stop");
  await page.keyboard.press("Space");
  await expect(page.locator("#result")).toBeVisible();
});

test("can't record without an input", async ({ page }) => {
  await open(page, "");
  await expect(page.locator("#record")).toBeDisabled();
  await page.keyboard.press("Space");
  await expect(page.locator("#record")).toHaveText("Record");
});

test("says why it couldn't start, and can try again", async ({ page }) => {
  await open(page, "select=fake-cam-0&error");
  await expect(page.locator("#banner-text")).toContainText("Camera access is denied");
  await expect(page.locator("#record")).toHaveText("Record");
  await expect(page.locator("#record")).toBeEnabled();
});

test("one input that fails doesn't hide the files that were saved", async ({ page }) => {
  await open(page, "select=fake-cam-0,fake-mic-0&failed");
  await page.locator("#record").click();
  await expect(page.locator("#record")).toHaveText("Stop");
  await page.locator("#record").click();
  await expect(page.locator("#result-title")).toHaveText("1 track failed");
  await expect(page.locator("#result-files")).toContainText("The camera was unplugged");
  await expect(page.locator("#result-files > li")).toHaveCount(2);
});

test("follows a take controlled from the phone", async ({ page }) => {
  await open(page);
  await page.locator("#remote-button").click();
  await expect(page.locator("#remote")).toBeVisible();

  await fromPhone(page, { kind: "starting" });
  await expect(page.locator("#record")).toBeDisabled();
  await invoke(page, "start_recording");
  await fromPhone(page, { kind: "recording" });
  await expect(page.locator("#record")).toHaveText("Stop");
  await expect(page.locator("#remote")).toBeHidden(); // the recording is in view

  await fromPhone(page, { kind: "finishing" });
  await expect(page.locator("#record")).toBeDisabled();
  await fromPhone(page, { kind: "saved", report: await invoke(page, "stop_recording") });
  await expect(page.locator("#result-title")).toHaveText("Recording saved");
  await expect(page.locator("#record")).toHaveText("Record");
});

test("a start from the phone that fails leaves the window ready", async ({ page }) => {
  await open(page);
  await fromPhone(page, { kind: "starting" });
  await fromPhone(page, { kind: "failed", error: "the camera is busy" });
  await expect(page.locator("#banner-text")).toHaveText("The camera is busy");
  await expect(page.locator("#record")).toBeEnabled();
});

const SAFARI = "app:com.apple.Safari";
const sizeOf = async (page) => (await invoke(page, "profiles_state")).inputs[0].size;

test("records an application at a chosen size", async ({ page }) => {
  await open(page, `select=${SAFARI}`);
  const size = page.getByLabel("Video size");
  await expect(size).toHaveValue("");
  await size.selectOption("1920x1080");
  await expect.poll(() => sizeOf(page)).toEqual({ width: 1920, height: 1080 });
  await expect(size).toHaveValue("1920x1080");
  await expect(page.locator("[data-allow-resize]")).toHaveCount(0);
  await expect(page.locator("[data-size-note]")).toBeEmpty();

  await page.locator("#record").click();
  await expect(page.locator(".track-detail")).toContainText("1920×1080");
  await page.locator("#record").click();
  await page.locator("#result-done").click();

  await size.selectOption("");
  await expect.poll(() => sizeOf(page)).toBeNull();
});

test("a new size takes effect at once, and each profile has its own", async ({ page }) => {
  await open(page, `select=${SAFARI}`);
  const size = page.getByLabel("Video size");
  const opened = () => page.evaluate(() => window.mockOpened);
  await expect.poll(opened).toBe(1);
  await size.selectOption("1920x1080");
  await expect.poll(opened).toBe(2); // opened again, which resizes the window

  await page.locator("#profile-button").click();
  await page.locator("[data-menu=duplicate]").click();
  await page.locator("#dialog-input").fill("Shorts");
  await page.locator("#dialog-ok").click();
  await expect(page.locator("#profile-name")).toHaveText("Shorts");
  await expect(size).toHaveValue("1920x1080");
  await size.selectOption("1080x1920");
  await expect.poll(() => sizeOf(page)).toEqual({ width: 1080, height: 1920 });
  const switchTo = async (name) => {
    await page.locator("#profile-button").click();
    await page.locator(`[data-profile="${name}"]`).click();
  };
  await switchTo("Default");
  await expect(size).toHaveValue("1920x1080");
  await switchTo("Shorts");
  await expect(size).toHaveValue("1080x1920");
});

test("only applications and windows have a size to choose", async ({ page }) => {
  await open(page, "select=fake-screen-0,fake-cam-0");
  await expect(page.locator("input[data-id]")).toHaveCount(2);
  await expect(page.getByLabel("Video size")).toHaveCount(0);
});

test("asks to resize windows, as often as needed", async ({ page }) => {
  await open(page, `select=${SAFARI}&noresize`);
  const allow = page.locator("[data-allow-resize]");
  await expect(allow).toHaveCount(0); // not until it matters
  const asked = () => page.evaluate(() => window.mockResizeAsks);
  await page.getByLabel("Video size").selectOption("1080x1920");
  await expect(allow).toBeVisible();
  await expect.poll(asked).toEqual([false]); // macOS asks; no System Settings
  await expect(page.locator("#record")).toBeEnabled(); // it records anyway

  await allow.click();
  await expect.poll(asked).toEqual([false, true]);
  // Allowed in System Settings: noticed without a restart.
  await expect(allow).toHaveCount(0, { timeout: 8000 });
  expect(await sizeOf(page)).toEqual({ width: 1080, height: 1920 });
});

test("says when a window can't take the size", async ({ page }) => {
  await open(page, `select=${SAFARI}&bars`);
  await page.getByLabel("Video size").selectOption("1280x720");
  await expect(page.locator("[data-size-note]")).toContainText("Safari didn't take this shape");
});

test("an application that can't be resized says so, and shows its size", async ({ page }) => {
  await open(page, "select=app:us.zoom.xos");
  const size = page.getByLabel("Video size");
  await expect(size).toBeDisabled();
  await expect(size).toHaveText("3200×2000 px");
  await expect(page.locator(".size-note")).toContainText("zoom.us can't be resized automatically.");
  await expect(page.locator("[data-allow-resize]")).toHaveCount(0); // nothing to allow
  await expect(page.locator("#record")).toBeEnabled();
});

test("shows a QR code that can be scanned", async ({ page }) => {
  await open(page);
  await page.locator("#remote-button").click();
  await expect(page.locator("#remote-url")).toHaveText(/^http:\/\//);
  await expect(page.locator("#remote-status-text")).toHaveText("Waiting for a phone…");

  // Compare every square, near its corner: a character covers its middle.
  const wrong = () => page.evaluate(async () => {
    const { qr } = await window.__TAURI__.core.invoke("remote_state");
    const canvas = document.getElementById("remote-code");
    const ctx = canvas.getContext("2d");
    const cells = qr.length + 8;
    let count = 0;
    for (let y = -4; y < qr.length + 4; y++) {
      for (let x = -4; x < qr.length + 4; x++) {
        const at = (i) => Math.floor(((i + 4.12) * canvas.width) / cells);
        const [r, g, b] = ctx.getImageData(at(x), at(y), 1, 1).data;
        const dark = 0.3 * r + 0.59 * g + 0.11 * b < 130;
        if (dark !== (qr[y]?.[x] === "#")) count++;
      }
    }
    return count;
  });
  await expect.poll(wrong).toBe(0);
});

test("the phone remote's sheet closes, and the remote can be turned off", async ({ page }) => {
  await open(page);
  await page.locator("#remote-button").click();
  await expect(page.locator("#remote")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.locator("#remote")).toBeHidden();
  expect((await invoke(page, "remote_state")).on).toBe(true);

  await page.locator("#remote-button").click();
  await page.locator("#remote-off").click();
  await expect(page.locator("#remote")).toBeHidden();
  expect((await invoke(page, "remote_state")).on).toBe(false);
});

test("shows how to plug in a phone, until one is", async ({ page }) => {
  await open(page);
  await page.locator("[data-action=add][data-kind=screen]").click();
  const help = page.locator(".plug-in");
  await expect(help).toContainText("Plug in your iPhone or iPad");
  await expect(page.locator("#sheet-body h3")).toHaveText(["Displays", "iPhone and iPad", "Applications"]);

  // Picking something draws the list anew; the drawing carries on.
  const progress = () => page.locator(".plug-in .phone").evaluate((e) => e.getAnimations()[0].currentTime
    - e.getAnimations()[0].effect.getTiming().delay);
  await expect.poll(progress).toBeGreaterThan(300);
  const before = await progress();
  await page.locator('[data-pick="fake-screen-0"]').click();
  await expect(page.locator("#sheet-picked")).toHaveText("1 selected");
  expect(await progress()).toBeGreaterThanOrEqual(before);

  await page.locator("#sheet-search").fill("display");
  await expect(help).toHaveCount(0);
  await page.locator("#sheet-search").fill("");
  await expect(help).toBeVisible();

  await page.evaluate(() => { window.mockPhones = true; window.dispatchEvent(new Event("focus")); });
  await expect(page.locator('[data-pick="phone:fake"]')).toBeVisible();
  await expect(help).toHaveCount(0);
  await expect(page.locator("#sheet-picked")).toHaveText("1 selected"); // still
});

test("the plug-in drawing stands still with reduced motion", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await open(page);
  await page.locator("[data-action=add][data-kind=screen]").click();
  await expect(page.locator(".plug-in")).toBeVisible();
  expect(await page.evaluate(() => document.querySelector(".plug-in").getAnimations({ subtree: true }).length)).toBe(0);
});
