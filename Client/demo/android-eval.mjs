// Runs one expression in the app's WebView over CDP. Debug builds expose the devtools socket.
//   node android-eval.mjs "<javascript>"
import { execFileSync } from "node:child_process";

const expr = process.argv[2];
if (!expr) {
  console.error("usage: node android-eval.mjs <expression>");
  process.exit(1);
}

const adb = `${process.env.HOME}/Library/Android/sdk/platform-tools/adb`;
const pid = execFileSync("sh", [
  "-c",
  `${adb} shell cat /proc/net/unix | grep -o 'webview_devtools_remote_[0-9]*' | head -1 | cut -d_ -f4`,
])
  .toString()
  .trim();
if (!pid) throw new Error("no WebView devtools socket; is this a debug build?");
execFileSync(adb, ["forward", "tcp:9222", `localabstract:webview_devtools_remote_${pid}`]);

const targets = await (await fetch("http://127.0.0.1:9222/json/list")).json();
const page = targets.find((target) => target.type === "page");
if (!page) throw new Error("no page target");

const socket = new WebSocket(page.webSocketDebuggerUrl);
await new Promise((resolve, reject) => {
  socket.addEventListener("open", resolve, { once: true });
  socket.addEventListener("error", reject, { once: true });
});

const result = await new Promise((resolve, reject) => {
  const id = 1;
  socket.addEventListener("message", (event) => {
    const message = JSON.parse(event.data);
    if (message.id !== id) return;
    if (message.error) reject(new Error(message.error.message));
    else resolve(message.result);
  });
  socket.send(
    JSON.stringify({
      id,
      method: "Runtime.evaluate",
      params: { expression: expr, returnByValue: true, awaitPromise: true },
    }),
  );
});

socket.close();
console.log(JSON.stringify(result.result?.value ?? result, null, 2));
