// Playwright's `test`, which also fails if the page had an error in its script.
import { test as base, expect } from "@playwright/test";

export { expect };
export const test = base.extend({
  noErrors: [async ({ page }, use) => {
    const errors = [];
    page.on("pageerror", (e) => errors.push(e.stack || e.message));
    await use();
    expect(errors, "errors in the page's script").toEqual([]);
  }, { auto: true }],
});
