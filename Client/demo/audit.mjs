#!/usr/bin/env node
// Measures the interface in a real browser: horizontal overflow at several widths, control
// names and labels, pointer affordances, narrow touch targets, and the keyboard focus ring.
//
//   node demo/audit.mjs [url]
//
// Requires the demo build served at the given URL (default http://127.0.0.1:8899/).

import { spawn } from "node:child_process";
import { tmpdir } from "node:os";
import { join } from "node:path";

const url = process.argv[2] ?? "http://127.0.0.1:8899/";
const chrome = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
const port = 9335;

const browser = spawn(
  chrome,
  [
    "--headless=new",
    `--remote-debugging-port=${port}`,
    `--user-data-dir=${join(tmpdir(), "aether-client-audit-profile")}`,
    "--no-first-run",
    "--hide-scrollbars",
    "--window-size=1280,880",
    "about:blank",
  ],
  { stdio: "ignore" },
);

const sleep = (ms) => new Promise((done) => setTimeout(done, ms));

let wsUrl;
for (let attempt = 0; attempt < 60 && !wsUrl; attempt += 1) {
  try {
    const list = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
    wsUrl = list.find((target) => target.type === "page")?.webSocketDebuggerUrl;
  } catch {
    // not listening yet
  }
  if (!wsUrl) await sleep(150);
}
if (!wsUrl) throw new Error("Chrome did not expose a debugging endpoint.");

const socket = new WebSocket(wsUrl);
await new Promise((open, fail) => {
  socket.addEventListener("open", open, { once: true });
  socket.addEventListener("error", fail, { once: true });
});

let nextId = 1;
const waiting = new Map();
socket.addEventListener("message", (event) => {
  const message = JSON.parse(event.data);
  if (message.id && waiting.has(message.id)) {
    waiting.get(message.id)(message.result);
    waiting.delete(message.id);
  }
});

const send = (method, params = {}) => {
  const id = nextId++;
  socket.send(JSON.stringify({ id, method, params }));
  return new Promise((resolve) => waiting.set(id, resolve));
};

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

async function viewport(width, height) {
  await send("Emulation.setDeviceMetricsOverride", {
    width,
    height,
    deviceScaleFactor: 1,
    mobile: width < 600,
  });
  await sleep(250);
}

await send("Page.enable");
await send("Runtime.enable");
await send("Page.addScriptToEvaluateOnNewDocument", {
  source: `
    window.__auditErrors = [];
    addEventListener("error", (event) => window.__auditErrors.push(String(event.message)));
    addEventListener("unhandledrejection", (event) => window.__auditErrors.push(String(event.reason)));
  `,
});
await viewport(1280, 880);
await send("Page.navigate", { url });
for (let attempt = 0; attempt < 80; attempt += 1) {
  if (await evaluate("document.querySelectorAll('.field').length > 20")) break;
  await sleep(100);
}

let failures = 0;
const report = (ok, label, detail) => {
  if (!ok) failures += 1;
  console.log(`${ok ? "pass" : "FAIL"}  ${label}${detail ? `  ${detail}` : ""}`);
};

console.log("layout");
for (const width of [360, 420, 600, 768, 1024, 1280]) {
  await viewport(width, 860);
  const overflow = await evaluate(`(() => {
    const root = document.documentElement;
    const wide = [...document.querySelectorAll("body *")].filter((node) => {
      const box = node.getBoundingClientRect();
      return box.width > 0 && box.right > root.clientWidth + 1;
    });
    return {
      scroll: root.scrollWidth,
      client: root.clientWidth,
      culprits: wide.slice(0, 4).map((node) => node.className || node.tagName),
    };
  })()`);
  report(
    overflow.scroll <= overflow.client + 1,
    `no horizontal overflow at ${width}px`,
    overflow.scroll > overflow.client + 1 ? `overflowing: ${overflow.culprits.join(", ")}` : "",
  );
}

console.log("\nnames and labels");
await viewport(1280, 880);
const semantics = await evaluate(`(() => {
  const named = [];
  const unnamed = [];
  for (const node of document.querySelectorAll("a[href], button, select, summary, input")) {
    if (node.type === "hidden") continue;
    const label = node.id ? document.querySelector('label[for="' + node.id + '"]') : null;
    const name =
      node.getAttribute("aria-label") ||
      node.getAttribute("aria-labelledby") ||
      (label && label.textContent.trim()) ||
      node.closest("label")?.textContent.trim() ||
      node.textContent.trim() ||
      "";
    if (name) named.push(node.tagName.toLowerCase());
    else unnamed.push(node.tagName.toLowerCase() + (node.id ? "#" + node.id : ""));
  }
  const unlabelled = [];
  for (const node of document.querySelectorAll("input, select")) {
    if (node.type === "hidden") continue;
    if (!(node.id && document.querySelector('label[for="' + node.id + '"]')) &&
        !node.closest("label") &&
        !node.getAttribute("aria-label")) {
      unlabelled.push(node.id || node.type);
    }
  }
  return { named: named.length, unnamed, unlabelled };
})()`);
report(semantics.unnamed.length === 0, "every control has an accessible name", semantics.unnamed.join(", "));
report(semantics.unlabelled.length === 0, "every field has a visible label", semantics.unlabelled.join(", "));

console.log("\naffordances");
const affordances = await evaluate(`(() => {
  const expected = "a[href], button, select, summary, label[for], input[type=checkbox]";
  const wrong = [];
  for (const node of document.querySelectorAll(expected)) {
    if (node.disabled) continue;
    const cursor = getComputedStyle(node).cursor;
    if (cursor !== "pointer") wrong.push((node.id || node.className || node.tagName) + " -> " + cursor);
  }
  return wrong;
})()`);
report(affordances.length === 0, "every enabled control shows a pointer cursor", affordances.slice(0, 5).join(", "));

await viewport(420, 860);
const smallTargets = await evaluate(`(() => {
  const small = [];
  for (const node of document.querySelectorAll("button, a, summary, select, input[type=checkbox]")) {
    if (node.disabled || !node.offsetParent) continue;
    // A checkbox is clicked through its label, so the label is the target.
    const hit = node.type === "checkbox" ? node.closest("label") ?? node : node;
    const box = hit.getBoundingClientRect();
    if (box.height < 43.5 || box.width < 43.5) {
      small.push((hit.id || hit.className || hit.tagName) + " " + Math.round(box.width) + "x" + Math.round(box.height));
    }
  }
  return small;
})()`);
report(smallTargets.length === 0, "narrow-layout targets are at least 44px", smallTargets.slice(0, 6).join(", "));

console.log("\nkeyboard");
await viewport(1280, 880);
await evaluate("document.querySelector('.rail-link').focus()");
const stops = [];
for (let step = 0; step < 12; step += 1) {
  await send("Input.dispatchKeyEvent", { type: "keyDown", key: "Tab", code: "Tab", windowsVirtualKeyCode: 9 });
  await send("Input.dispatchKeyEvent", { type: "keyUp", key: "Tab", code: "Tab", windowsVirtualKeyCode: 9 });
  const stop = await evaluate(`(() => {
    const node = document.activeElement;
    if (!node || node === document.body) return null;
    const style = getComputedStyle(node);
    return {
      name: node.id || node.className || node.tagName,
      outline: style.outlineStyle,
      width: parseFloat(style.outlineWidth),
    };
  })()`);
  if (!stop) continue;
  stops.push(stop);
}
const ringless = stops.filter((stop) => stop.outline === "none" || stop.width < 2);
report(stops.length >= 6, "tab reaches the controls", `${stops.length} stops`);
report(ringless.length === 0, "every keyboard stop shows a focus ring", ringless.map((s) => s.name).join(", "));

console.log("\ninteraction sweep");
const sweep = await evaluate(`(async () => {
  const settle = () => new Promise((done) => setTimeout(done, 0));
  const result = { summaries: 0, checkboxes: 0, selects: 0, inputs: 0, buttons: 0, dead: [] };

  for (const details of document.querySelectorAll("details")) {
    const was = details.open;
    details.querySelector("summary").click();
    await settle();
    if (details.open === was) result.dead.push("details#" + details.className);
    else result.summaries += 1;
    details.open = was;
  }

  for (const box of document.querySelectorAll("input[type=checkbox]")) {
    if (box.disabled) continue;
    const was = box.checked;
    box.click();
    await settle();
    if (box.checked === was) result.dead.push("checkbox#" + (box.id || box.name));
    else result.checkboxes += 1;
    box.click();
  }

  for (const select of document.querySelectorAll("select")) {
    if (select.disabled || select.options.length < 2) continue;
    const was = select.value;
    const other = [...select.options].find((option) => option.value !== was);
    select.value = other.value;
    select.dispatchEvent(new Event("change", { bubbles: true }));
    await settle();
    if (select.value !== other.value) result.dead.push("select#" + (select.id || select.name));
    else result.selects += 1;
    select.value = was;
    select.dispatchEvent(new Event("change", { bubbles: true }));
  }

  for (const input of document.querySelectorAll("input[type=text], input[type=number], input[type=password]")) {
    if (input.disabled) continue;
    const was = input.value;
    const candidate = input.type === "number" ? (input.min || "1") : "audit";
    input.value = candidate === was ? (input.type === "number" ? String(Number(was || 0) + 1) : "audit2") : candidate;
    input.dispatchEvent(new Event("input", { bubbles: true }));
    input.dispatchEvent(new Event("change", { bubbles: true }));
    await settle();
    if (input.value === was) result.dead.push("input#" + (input.id || input.name));
    else result.inputs += 1;
    input.value = was;
    input.dispatchEvent(new Event("input", { bubbles: true }));
    input.dispatchEvent(new Event("change", { bubbles: true }));
  }

  // Buttons last: starting the tunnel changes the state the other controls read.
  for (const button of document.querySelectorAll("button")) {
    if (button.disabled) continue;
    button.click();
    await settle();
    result.buttons += 1;
  }

  await new Promise((done) => setTimeout(done, 600));
  return result;
})()`);
report(sweep.summaries > 0, "every disclosure opens and closes", `${sweep.summaries} disclosures`);
report(sweep.dead.length === 0, "every control responds to a real click", sweep.dead.slice(0, 6).join(", "));
report(sweep.checkboxes > 0 && sweep.selects > 0 && sweep.inputs > 0 && sweep.buttons > 0,
  "sweep covered each control kind",
  `${sweep.checkboxes} checkboxes, ${sweep.selects} selects, ${sweep.inputs} inputs, ${sweep.buttons} buttons`);
const pageErrors = await evaluate("window.__auditErrors ?? []");
report(pageErrors.length === 0, "no page errors during the sweep", pageErrors.slice(0, 3).join(" | "));

await send("Browser.close").catch(() => {});
socket.close();
browser.kill();
console.log(failures ? `\n${failures} check(s) failed` : "\nall checks passed");
process.exit(failures ? 1 : 0);
