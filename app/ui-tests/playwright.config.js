// Run with `make test-ui`. Tests use WebKit, the engine behind both the app's
// window on a Mac and Safari on an iPhone.
import { defineConfig, devices } from "@playwright/test";

const ci = !!process.env.CI;

export default defineConfig({
  testDir: ".",
  outputDir: "../../target/ui-tests",
  globalSetup: "./setup.js",
  fullyParallel: true,
  forbidOnly: ci,
  retries: ci ? 1 : 0, // a test that needed it is reported as flaky
  timeout: 20_000,
  reporter: ci ? [["list"], ["github"]] : "list",
  use: { trace: "retain-on-failure", screenshot: "only-on-failure" },
  projects: [
    {
      name: "window",
      testMatch: "window.spec.js",
      use: { ...devices["Desktop Safari"], viewport: { width: 720, height: 760 } },
    },
    { name: "phone", testMatch: "phone.spec.js", use: { ...devices["iPhone 13"] } },
  ],
});
