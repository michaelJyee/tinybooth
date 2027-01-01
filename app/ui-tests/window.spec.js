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

test.describe("quitting while recording", () => {
  const quit = (page) => page.evaluate(() => window.mockEmit("quit"));
  const quits = (page) => page.evaluate(() => window.mockQuits || 0);

  test.beforeEach(async ({ page }) => {
    await open(page);
    await page.locator("#record").click();
    await expect(page.locator("#record")).toHaveText("Stop");
    await quit(page);
    await expect(page.locator("#dialog-title")).toHaveText("Stop and quit?");
  });

  test("Enter, Space and Escape all keep recording", async ({ page }) => {
    await expect(page.locator("#dialog-cancel")).toHaveText("Keep recording");
    for (const key of ["Enter", "Space", "Escape"]) {
      await expect(page.locator("#dialog-cancel")).toBeFocused();
      await page.keyboard.press(key);
      await expect(page.locator("#dialog")).toBeHidden();
      await expect(page.locator("#record")).toHaveText("Stop");
      await quit(page); // it asks again every time
      await expect(page.locator("#dialog")).toBeVisible();
    }
    expect(await quits(page)).toBe(0);
  });

  test("quits after confirming, once", async ({ page }) => {
    await quit(page); // holding Command+Q doesn't answer the question
    await quit(page);
    expect(await quits(page)).toBe(0);
    await page.locator("#dialog-ok").click();
    await expect(page.locator("#dialog")).toBeHidden();
    await expect(page.locator("#record")).toBeDisabled();
    await expect.poll(() => quits(page)).toBe(1);
  });

  test("the question goes away if the recording is stopped elsewhere", async ({ page }) => {
    const report = await invoke(page, "stop_recording");
    await fromPhone(page, { kind: "finishing" });
    await fromPhone(page, { kind: "saved", report });
    await expect(page.locator("#dialog")).toBeHidden();
    await expect(page.locator("#result-title")).toHaveText("Recording saved");
    expect(await quits(page)).toBe(0);
    // Other questions have their usual buttons.
    await page.locator("#delete-take").click();
    await expect(page.locator("#dialog-cancel")).toHaveText("Cancel");
  });
});

test("the quit question replaces a name being typed", async ({ page }) => {
  await open(page);
  await page.locator("#profile-button").click();
  await page.getByText("New profile").click();
  await page.locator("#dialog-input").fill("Half a na");
  // Meanwhile, someone starts recording with the phone.
  await invoke(page, "start_recording");
  await fromPhone(page, { kind: "starting" });
  await fromPhone(page, { kind: "recording" });
  await page.evaluate(() => window.mockEmit("quit"));
  await expect(page.locator("#dialog-title")).toHaveText("Stop and quit?");
  await expect(page.locator("#dialog-input")).toBeHidden();
  await page.locator("#dialog-ok").click();
  await expect.poll(() => page.evaluate(() => window.mockQuits)).toBe(1);
  await expect(page.locator("#profile-name")).toHaveText("Default"); // not "Half a na"
});

test("the quit question is on top of the phone remote's sheet", async ({ page }) => {
  await open(page);
  await page.locator("#record").click();
  await expect(page.locator("#record")).toHaveText("Stop");
  await page.locator("#remote-button").click();
  await expect(page.locator("#remote")).toBeVisible();
  await page.evaluate(() => window.mockEmit("quit"));
  await page.locator("#dialog-cancel").click(); // fails if something covers it
  await expect(page.locator("#dialog")).toBeHidden();
  await expect(page.locator("#remote")).toBeVisible();
  await expect(page.locator("#record")).toHaveText("Stop");
});

test("the record button mentions the shortcut for other apps", async ({ page }) => {
  await open(page);
  await expect(page.locator("#record")).toHaveAttribute("title", /space bar, or ⌃⌥⌘R from any app/);
});

test("says so if another app has the shortcut", async ({ page }) => {
  await open(page, "select=fake-mic-0&noshortcut");
  await expect(page.locator("#record")).toHaveAttribute("title", /⌃⌥⌘R, is taken by another app/);
});

test("a failed start from another app isn't hidden behind a sheet", async ({ page }) => {
  await open(page);
  await page.locator("#remote-button").click();
  await expect(page.locator("#remote")).toBeVisible();
  await fromPhone(page, { kind: "starting" });
  await fromPhone(page, { kind: "failed", error: "cam0 isn't connected" });
  await expect(page.locator("#remote")).toBeHidden();
  await expect(page.locator("#banner-text")).toHaveText("Cam0 isn't connected");
  await expect(page.locator("#record")).toBeEnabled();
});

test("says how much recording fits on the disk, and warns when it's little", async ({ page }) => {
  await open(page);
  const quiet = page.locator("#disk");
  const warning = page.locator("#disk-warning");
  const setDisk = (level, text) => page.evaluate((d) => { window.mockDisk = d; }, level && { level, text });
  await expect(quiet).toHaveText("About 9 h left");
  await expect(warning).toBeHidden();

  await page.locator("#record").click();
  await expect(page.locator("#record")).toHaveText("Stop");
  await expect(quiet).toBeVisible();
  await setDisk("low", "about 25 min left");
  await expect(warning).toHaveText("Disk space is running low: about 25 min left.");
  await expect(quiet).toBeHidden();
  await setDisk("critical", "about 4 min left");
  await expect(warning).toHaveText("The disk is almost full: about 4 min left. Stop soon, or free up some space.");
  await expect(warning).toBeInViewport({ ratio: 1 });
  await setDisk(null); // can't be found out: say nothing, and record on
  await expect(warning).toBeHidden();
  await expect(quiet).toBeHidden();
  await expect(page.locator("#record")).toHaveText("Stop");
});

test("no disk warning once nothing is switched on", async ({ page }) => {
  await open(page, "select=fake-mic-0&disk=critical");
  await expect(page.locator("#disk-warning")).toContainText("save to another disk");
  await expect(page.locator("#record")).toBeEnabled(); // it's only a warning
  await page.locator('input[data-id="fake-mic-0"]').evaluate((box) => box.click());
  await expect(page.locator("#disk-warning")).toBeHidden();
});

test("every input has the same × to remove it, connected or not", async ({ page }) => {
  await open(page, "podcast");
  const unplugged = page.locator(".row.missing");
  await expect(unplugged).toContainText("Not connected");
  await expect(unplugged).not.toContainText("Remove");
  const rows = await page.locator("#sources .row").count();
  const buttons = page.locator("#sources .row .remove");
  await expect(buttons).toHaveCount(rows);
  const left = (e) => e.getBoundingClientRect().left;
  expect(await unplugged.locator(".remove").evaluate(left)).toBe(await buttons.first().evaluate(left));

  await unplugged.hover();
  await expect(unplugged.locator(".remove")).toHaveCSS("opacity", "1");
  await unplugged.locator(".remove").click();
  await expect(unplugged).toHaveCount(0);
  await expect(buttons).toHaveCount(rows - 1);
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

for (const [sound, text, tip] of [
  ["no_sound", "No sound", /Is the microphone muted\?/],
  ["too_loud", "Too loud", /Turn the microphone down/],
]) {
  test(`says when a microphone is ${text.toLowerCase()}, not that data was lost`, async ({ page }) => {
    // The second camera runs slow, which does get a mark on its track.
    await open(page, `select=fake-cam-2,fake-mic-0&sound=${sound}`);
    const health = page.locator('[data-health="fake-mic-0"]');
    const check = async () => {
      await expect(health.locator(".dot")).toHaveClass("dot struggling");
      await expect(health).toContainText(text);
      await expect(health).not.toContainText("drop");
      await expect(health).toHaveAttribute("title", tip);
    };
    await check();
    await page.locator("#record").click();
    await expect(page.locator("#timer")).not.toHaveText("00:00:00");
    await check();
    const marks = (id) => page.evaluate((i) => takeOf(i).marks.length, id);
    expect(await marks("fake-cam-2")).toBe(1);
    expect(await marks("fake-mic-0")).toBe(0);
  });
}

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
  // (Right after that, the browser may not have started its animation yet.)
  const progress = async () => {
    const first = await page.waitForFunction(() => {
      const animation = document.querySelector(".plug-in .phone")?.getAnimations()[0];
      return animation && { at: animation.currentTime - animation.effect.getTiming().delay };
    });
    return (await first.jsonValue()).at;
  };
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
