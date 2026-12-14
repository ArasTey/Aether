#!/usr/bin/env node
// Captures every screen and every settings section of the real interface, one file per part,
// in light and dark themes, plus a narrow layout. Output goes to a fresh directory for review.
//
//   node demo/capture-all.mjs [url] [outputDir]

import { spawn } from "node:child_process";
import { mkdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const url = process.argv[2] ?? "http://127.0.0.1:8899/";
const outDir = process.argv[3] ?? "review-shots";
const chrome = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
const port = 9334;

rmSync(outDir, { recursive: true, force: true });
mkdirSync(outDir, { recursive: true });

const browser = spawn(
  chrome,
  [
    "--headless=new",
    `--remote-debugging-port=${port}`,
    `--user-data-dir=${join(tmpdir(), "aether-client-review-profile")}`,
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
  for (let attempt = 0; attempt < 80; attempt += 1) {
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
  for (let attempt = 0; attempt < 100; attempt += 1) {
    if (await evaluate(`Boolean(${expression})`)) return;
    await sleep(100);
  }
  throw new Error(`Timed out waiting for ${label}`);
}

const fileNames = [];

async function shot(name) {
  const { data } = await send("Page.captureScreenshot", {
    format: "png",
    captureBeyondViewport: false,
  });
  const path = join(outDir, `${name}.png`);
  writeFileSync(path, Buffer.from(data, "base64"));
  fileNames.push(name);
  console.log(path);
}

async function viewport(width, height, scale) {
  await send("Emulation.setDeviceMetricsOverride", {
    width,
    height,
    deviceScaleFactor: scale,
    mobile: width < 600,
  });
  await sleep(180);
}

async function setTheme(theme) {
  const current = await evaluate("document.documentElement.dataset.theme");
  if (current !== theme) {
    await evaluate(`document.querySelector("#theme").click()`);
    await sleep(160);
  }
}

async function show(id) {
  await evaluate(`(() => {
    const link = document.querySelector('.rail-link[href="#view-${id}"]');
    if (!link) throw new Error("missing section ${id}");
    link.click();
    const work = document.querySelector(".work");
    if (work) work.scrollTop = 0;
    return true;
  })()`);
  await sleep(220);
}

async function setDetails(id, open) {
  await evaluate(`(() => {
    const details = document.querySelector("#view-${id} details.more");
    if (details) details.open = ${open};
    return true;
  })()`);
  await sleep(200);
}

async function frame(width, height) {
  await viewport(width, height, 2);
  await evaluate(`(() => {
    const work = document.querySelector(".work");
    if (work) work.scrollTop = 0;
    return true;
  })()`);
  await sleep(200);
}

async function fit(width, maxHeight = 2600) {
  const content = await evaluate(`(() => {
    const view = [...document.querySelectorAll(".view")].find((node) => !node.hidden);
    if (!view) return 640;
    let bottom = 0;
    for (const node of view.children) {
      const box = node.getBoundingClientRect();
      bottom = Math.max(bottom, box.bottom + window.scrollY);
    }
    const work = document.querySelector(".work");
    const top = work.getBoundingClientRect().top;
    return Math.ceil(bottom + top + 40);
  })()`);
  const needed = Math.min(Math.max(content, 620), maxHeight);
  const scale = needed > 2200 ? 1.5 : 2;
  await viewport(width, needed, scale);
  await evaluate(`(() => {
    const work = document.querySelector(".work");
    if (work) work.scrollTop = 0;
    return true;
  })()`);
  await sleep(160);
  return needed;
}

await send("Page.enable");
await send("Runtime.enable");
await send("Page.navigate", { url });
await waitFor("document.querySelector('.rail-link')", "the navigation rail");
await waitFor("document.querySelectorAll('.field').length > 5", "the option rows");
await sleep(500);

const groups = [
  ["connect", "connection"],
  ["protocol", "protocol"],
  ["scan", "scan"],
  ["masque", "masque"],
  ["tls", "tls"],
  ["tor", "tor"],
  ["psiphon", "psiphon"],
  ["routing", "routing"],
  ["zerotrust", "zero-trust"],
  ["identity", "identity"],
  ["advanced", "advanced"],
];

let count = 1;
const numbered = (slug) => `${String(count++).padStart(2, "0")}-${slug}`;

// Light theme: the tunnel at rest, starting, connected, and checked.
await setTheme("light");

await show("run");
await frame(1280, 900);
await shot(numbered("tunnel-idle-light"));

await evaluate("document.querySelector('#start').click()");
await waitFor("document.querySelector('#state-word').textContent === 'Starting'", "the starting state");
await shot(numbered("tunnel-starting-light"));

await waitFor("document.querySelector('#state-word').textContent === 'Connected'", "a connection");
await sleep(500);
await frame(1280, 900);
await shot(numbered("tunnel-connected-light"));

await evaluate("document.querySelector('#check').click()");
await waitFor("document.querySelector('#exit').textContent !== 'not measured'", "a route check");
await sleep(300);
await frame(1280, 900);
await shot(numbered("tunnel-checked-light"));

// System routing on: the switch, its badge, and the note.
await evaluate("document.querySelector('#tun').click()");
await waitFor("document.querySelector('#tun-word').textContent === 'On'", "system routing");
await sleep(300);
await frame(1280, 900);
await shot(numbered("tunnel-system-light"));
await evaluate("document.querySelector('#tun').click()");
await waitFor("document.querySelector('#tun-word').textContent === 'Off'", "system routing off");

// Engine view.
await show("engine");
await sleep(400);
await fit(1280);
await shot(numbered("engine-light"));

// Every settings section, closed and with all options open.
for (const [id, slug] of groups) {
  await show(id);
  await setDetails(id, false);
  await fit(1280);
  await shot(numbered(`${slug}-light`));

  await show(id);
  await setDetails(id, true);
  await fit(1280);
  await shot(numbered(`${slug}-expanded-light`));
}

// Dark theme: the connected tunnel, engine, and every section.
await setTheme("dark");

await show("run");
await sleep(300);
await frame(1280, 900);
await shot(numbered("tunnel-connected-dark"));

await show("engine");
await sleep(300);
await fit(1280);
await shot(numbered("engine-dark"));

for (const [id, slug] of groups) {
  await show(id);
  await setDetails(id, false);
  await fit(1280);
  await shot(numbered(`${slug}-dark`));

  await show(id);
  await setDetails(id, true);
  await fit(1280);
  await shot(numbered(`${slug}-expanded-dark`));
}

// Narrow window, light theme.
await setTheme("light");

await show("run");
await frame(420, 1150);
await shot(numbered("tunnel-narrow-light"));

await show("protocol");
await setDetails("protocol", true);
await fit(420, 3600);
await shot(numbered("protocol-expanded-narrow-light"));

writeFileSync(
  join(outDir, "INDEX.md"),
  [
    "# Aether - Client interface review",
    "",
    "Every screen and every settings section, captured from the real interface one at a time.",
    "Light and dark themes, plus a narrow window. Desktop captures are 1280px wide at 2x",
    "(1.5x where a section is unusually tall); narrow captures are 420px wide.",
    "",
    "Files, in order:",
    "",
    ...fileNames.map((name, index) => `${index + 1}. \`${name}.png\``),
    "",
  ].join("\n"),
);

await send("Browser.close").catch(() => {});
socket.close();
browser.kill();
console.log(`\n${fileNames.length} captures written to ${outDir}`);
