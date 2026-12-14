#!/usr/bin/env node
// Renders the real interface in headless Chrome and records a screenshot per step, so the
// layout can be reviewed without a screen-recording permission prompt.
//
//   node demo/shots.mjs [url] [outputDir]
//
// Requires the demo build served at the given URL (default http://127.0.0.1:8899/).

import { spawn } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const url = process.argv[2] ?? "http://127.0.0.1:8899/";
const outDir = process.argv[3] ?? "shots";
const chrome = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
const port = 9333;

mkdirSync(outDir, { recursive: true });

const browser = spawn(
  chrome,
  [
    "--headless=new",
    `--remote-debugging-port=${port}`,
    `--user-data-dir=${join(tmpdir(), "aether-client-shots-profile")}`,
    "--no-first-run",
    "--no-default-browser-check",
    "--hide-scrollbars",
    "--force-device-scale-factor=2",
    "--window-size=1280,880",
    "about:blank",
  ],
  { stdio: "ignore" },
);

const sleep = (ms) => new Promise((done) => setTimeout(done, ms));

async function endpoint() {
  for (let attempt = 0; attempt < 60; attempt += 1) {
    try {
      const response = await fetch(`http://127.0.0.1:${port}/json/list`);
      const targets = await response.json();
      const page = targets.find((target) => target.type === "page");
      if (page) return page.webSocketDebuggerUrl;
    } catch {
      // not listening yet
    }
    await sleep(150);
  }
  throw new Error("Chrome did not expose a debugging endpoint.");
}

const socket = new WebSocket(await endpoint());
await new Promise((open, fail) => {
  socket.addEventListener("open", open, { once: true });
  socket.addEventListener("error", fail, { once: true });
});

let nextId = 1;
const waiting = new Map();

socket.addEventListener("message", (event) => {
  const message = JSON.parse(event.data);
  if (message.id && waiting.has(message.id)) {
    const { resolve, reject } = waiting.get(message.id);
    waiting.delete(message.id);
    if (message.error) reject(new Error(`${message.error.message} (${message.error.code})`));
    else resolve(message.result);
  }
});

function send(method, params = {}) {
  const id = nextId++;
  socket.send(JSON.stringify({ id, method, params }));
  return new Promise((resolve, reject) => waiting.set(id, { resolve, reject }));
}

async function evaluate(expression) {
  const result = await send("Runtime.evaluate", {
    expression,
    awaitPromise: true,
    returnByValue: true,
  });
  if (result.exceptionDetails) {
    throw new Error(result.exceptionDetails.exception?.description ?? "evaluate failed");
  }
  return result.result.value;
}

async function waitFor(expression, label) {
  for (let attempt = 0; attempt < 80; attempt += 1) {
    if (await evaluate(`Boolean(${expression})`)) return;
    await sleep(100);
  }
  throw new Error(`Timed out waiting for ${label}`);
}

async function shot(name) {
  const { data } = await send("Page.captureScreenshot", {
    format: "png",
    captureBeyondViewport: false,
  });
  const path = join(outDir, `${name}.png`);
  writeFileSync(path, Buffer.from(data, "base64"));
  console.log(path);
}

await send("Page.enable");
await send("Runtime.enable");
await send("Emulation.setDeviceMetricsOverride", {
  width: 1280,
  height: 880,
  deviceScaleFactor: 2,
  mobile: false,
});

await send("Page.navigate", { url });
await waitFor("document.querySelector('.rail-link')", "the navigation rail");
await waitFor("document.querySelectorAll('.field').length > 5", "the option rows");
await sleep(400);

const click = (selector) =>
  evaluate(`(() => {
    const node = document.querySelector(${JSON.stringify(selector)});
    if (!node) throw new Error("missing " + ${JSON.stringify(selector)});
    node.click();
    return true;
  })()`);

const view = async (id) => {
  await click(`.rail-link[href="#view-${id}"]`);
  await sleep(180);
};

const setTheme = async (theme) => {
  const current = await evaluate("document.documentElement.dataset.theme");
  if (current !== theme) await click("#theme");
  await sleep(150);
};

const openAdvanced = async (id) => {
  await evaluate(`(() => {
    const details = document.querySelector("#view-${id} details.more");
    if (details && !details.open) details.querySelector("summary").click();
    return true;
  })()`);
  await sleep(200);
};

// 1. Idle, light theme, at rest.
await setTheme("light");
await view("run");
await sleep(300);
await shot("01-tunnel-idle-light");

// 2. A running tunnel, with real log lines and counters.
await click("#start");
await waitFor("document.querySelector('#state-word').textContent === 'Connected'", "a connection");
await sleep(500);
await shot("02-tunnel-connected-light");

await click("#check");
await waitFor("document.querySelector('#exit').textContent !== 'not measured'", "a route check");
await sleep(250);
await shot("03-tunnel-checked-light");

// 3. A settings view at its common depth.
await view("protocol");
await shot("04-protocol-light");

// 4. The same view with the tuning options open.
await openAdvanced("protocol");
await shot("05-protocol-advanced-light");

await view("tls");
await openAdvanced("tls");
await shot("06-tls-advanced-light");

await view("tor");
await openAdvanced("tor");
await shot("07-tor-advanced-light");

await view("engine");
await sleep(400);
await shot("08-engine-light");

// 5. The same screens at night.
await setTheme("dark");
await view("run");
await sleep(300);
await shot("09-tunnel-connected-dark");

await view("tls");
await openAdvanced("tls");
await shot("10-tls-advanced-dark");

await view("connect");
await openAdvanced("connect");
await shot("11-connect-advanced-dark");

await view("identity");
await openAdvanced("identity");
await shot("12-identity-advanced-dark");

// 6. Zero Trust, where the only masked fields live.
await setTheme("light");
await view("zerotrust");
await openAdvanced("zerotrust");
await shot("13-zerotrust-light");

// 7. Narrow, for a small window.
await send("Emulation.setDeviceMetricsOverride", {
  width: 420,
  height: 860,
  deviceScaleFactor: 2,
  mobile: true,
});
await setTheme("light");
await view("run");
await sleep(400);
await shot("14-narrow-light");

await send("Browser.close").catch(() => {});
socket.close();
browser.kill();
console.log("done");
