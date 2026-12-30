// Builds the browser version of the app's window: the real UI, with
// app/ui-dev/mock-tauri.js standing in for the Rust side.
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";

export default function setup() {
  execFileSync(fileURLToPath(new URL("../../tools/preview-ui.sh", import.meta.url)));
}
