import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

import "./styles.css";


type Kind = "text" | "number" | "toggle" | "select" | "secret";

interface Field {
  id: string;
  group: string;
  kind: Kind;
  label: string;
  help: string;
  default: string;
  flag: string;
  envs: string[];
  options: string[];
  placeholder: string;
}

interface Group {
  id: string;
  title: string;
  blurb: string;
}

interface Schema {
  groups: Group[];
  fields: Field[];
}

interface TunnelState {
  phase: string;
  detail: string;
  since: number;
}

interface StatsEvent {
  up: string;
  down: string;
  uptime: string;
  uptimeSecs: number;
  upBytes: number;
  downBytes: number;
  upRate: number;
  downRate: number;
}

interface LogEvent {
  stream: string;
  line: string;
  ts: number;
}

/** The fields a pasted `aether ...` command changed, and nothing it did not. */
interface AppliedCommand {
  values: Values;
  changed: string[];
  message: string | null;
}

interface BinaryInfo {
  found: boolean;
  path: string;
  version: string | null;
  source: string;
  note: string | null;
}

interface Preview {
  program: string;
  env: string[];
  cwd: string;
  error: string | null;
}

interface ProxyTest {
  ok: boolean;
  warp: string | null;
  loc: string | null;
  ip: string | null;
  colo: string | null;
  elapsedMs: number;
  detail: string;
}

interface DownloadProgress {
  phase: string;
  downloaded: number;
  total: number;
}

interface TunStatus {
  supported: boolean;
  installed: boolean;
  active: boolean;
  detail: string;
  version: string | null;
}

interface TunProgress {
  detail: string;
}

type Values = Record<string, string>;


const SETTINGS_KEY = "aetherclient.settings.v1";
const THEME_KEY = "aetherclient.theme";
const BINARY_KEY = "aetherclient.binary";

// The same interface ships on Android, where the engine is built in and the tunnel is a
// system VPN. Desktop-only sections (the engine downloader, the extra TUN bridge) must not
// appear there, and the left rail becomes a bottom bar on a phone.
const isAndroid = /Android/i.test(navigator.userAgent);

// Fields that appear in a group's first screen. Everything else in that group is a
// tuning option and sits behind one disclosure, so the common case stays short.
const CORE: Record<string, string[]> = {
  connect: ["bind", "ip", "stats", "quick_reconnect", "exit_loc"],
  protocol: ["protocol", "transport", "peer"],
  scan: ["scan", "noize"],
  masque: ["opener", "masque_sni", "handshake_via"],
  tls: ["ech", "tls_verify", "insecure"],
  tor: ["tor", "tor_bind"],
  psiphon: ["psiphon", "psiphon_mode"],
  routing: ["route_block", "route_direct"],
  zerotrust: ["team", "gateway"],
  identity: ["config", "api_host"],
  advanced: ["perf", "log_level"],
};

// Rendered by a purpose-built control elsewhere (the Engine view owns registration).
const SKIP = new Set(["register"]);


let schema: Schema = { groups: [], fields: [] };
let values: Values = {};
let binaryPath = localStorage.getItem(BINARY_KEY) ?? "";
let phase = "stopped";
let scanning = false;
let tun: TunStatus = {
  supported: false,
  installed: false,
  active: false,
  detail: "",
  version: null,
};
let tunBusy = false;
let tunTarget: boolean | null = null;
let tunSettle: number | null = null;

const SYSTEM_STOP_NOTE = "Turning system traffic off with the tunnel.";
let previewTimer = 0;
let toastTimer = 0;
let popupTimer = 0;

const el = <T extends HTMLElement>(selector: string): T =>
  document.querySelector(selector) as T;


function fieldById(id: string): Field | undefined {
  return schema.fields.find((field) => field.id === id);
}

function formatBytes(bytes: number): string {
  const units = ["B", "KiB", "MiB", "GiB", "TiB"];
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit + 1 < units.length) {
    value /= 1024;
    unit += 1;
  }
  return unit === 0 ? `${bytes} B` : `${value.toFixed(1)} ${units[unit]}`;
}

function clampPort(raw: string): string {
  return raw.replace(/[^\d:.[\]]/g, "");
}

function toast(message: string): void {
  const node = el<HTMLDivElement>("#toast");
  node.textContent = message;
  node.hidden = false;
  window.clearTimeout(toastTimer);
  toastTimer = window.setTimeout(() => {
    node.hidden = true;
  }, 3600);
}

// Android suppresses a heads-up notification while its own app is in front, so the tunnel
// draws the popup itself when it first reaches "connected". It shows the same pair and
// Disconnect as the notification, and hides itself after long enough to read and act.
function showTunnelPopup(): void {
  el<HTMLElement>("#tunnel-popup-status").textContent = "Connected";
  el<HTMLElement>("#tunnel-popup-lamp").dataset.state = "connected";
  el<HTMLElement>("#tunnel-popup-detail").textContent =
    "Every app on this device is going through the tunnel.";
  el<HTMLDivElement>("#tunnel-popup").hidden = false;
  window.clearTimeout(popupTimer);
  popupTimer = window.setTimeout(hideTunnelPopup, 12000);
}

function hideTunnelPopup(): void {
  window.clearTimeout(popupTimer);
  el<HTMLDivElement>("#tunnel-popup").hidden = true;
}

function note(message: string, tone: "info" | "error" = "info"): void {
  const node = el<HTMLParagraphElement>("#action-note");
  node.textContent = message;
  node.dataset.tone = tone;
  node.hidden = false;
}

function clearNote(): void {
  const node = el<HTMLParagraphElement>("#action-note");
  node.hidden = true;
  node.textContent = "";
}

function commandNote(message: string, tone: "info" | "error" = "info"): void {
  const node = el<HTMLParagraphElement>("#command-note");
  node.textContent = message;
  node.dataset.tone = tone;
  node.hidden = false;
}

function clearCommandNote(): void {
  const node = el<HTMLParagraphElement>("#command-note");
  node.hidden = true;
  node.textContent = "";
}


// Only values that differ from the registry default are written, and secrets never are:
// a service token does not survive a restart by accident.
function persist(): void {
  const saved: Values = {};
  for (const field of schema.fields) {
    if (field.kind === "secret") continue;
    const value = values[field.id] ?? "";
    if (value !== field.default) saved[field.id] = value;
  }
  localStorage.setItem(SETTINGS_KEY, JSON.stringify(saved));
}

function applyDefaults(fields: Field[], parsed: Values): void {
  values = {};
  for (const field of fields) {
    values[field.id] = parsed[field.id] ?? field.default;
  }
}


function applyTheme(): void {
  const stored = localStorage.getItem(THEME_KEY);
  const dark =
    stored === "dark" ||
    (stored === null && window.matchMedia("(prefers-color-scheme: dark)").matches);
  document.documentElement.dataset.theme = dark ? "dark" : "light";
  el<HTMLButtonElement>("#theme").textContent = dark ? "Light" : "Dark";
  el<HTMLButtonElement>("#theme").setAttribute(
    "aria-label",
    dark ? "Switch to the light theme" : "Switch to the dark theme",
  );
}

function initTheme(): void {
  applyTheme();
  el<HTMLButtonElement>("#theme").addEventListener("click", () => {
    const dark = document.documentElement.dataset.theme === "dark";
    localStorage.setItem(THEME_KEY, dark ? "light" : "dark");
    applyTheme();
  });
}

// Android hides what only makes sense with a separate engine binary and a desktop TUN
// bridge. The system VPN has no local proxy address to copy, so that readout becomes the
// mode instead.
function applyPlatform(): void {
  document.body.classList.toggle("android", isAndroid);
  if (!isAndroid) return;

  const engineView = document.getElementById("view-engine");
  if (engineView) engineView.hidden = true;

  const tunHeading = document.getElementById("h-tun");
  const tunBlock = tunHeading?.closest("section");
  if (tunBlock) tunBlock.hidden = true;

  const engineLine = document.getElementById("engine-line");
  if (engineLine) engineLine.textContent = "VPN: built in";

  // There is no local proxy address to copy: the phone routes every app by itself, so the
  // first readout describes the mode instead.
  const proxyItem = document.querySelector<HTMLElement>("#view-run .readout-item");
  if (proxyItem) {
    const term = proxyItem.querySelector("dt");
    if (term) term.textContent = "Mode";
  }
  el<HTMLElement>("#proxy").textContent = "All apps";
  const copy = document.getElementById("copy");
  if (copy) copy.hidden = true;
}


function buildRail(): void {
  const list = el<HTMLOListElement>("#rail");
  list.replaceChildren();

  const entries: { href: string; label: string }[] = [
    { href: "#view-run", label: "Tunnel" },
    ...schema.groups.map((group) => ({
      href: `#view-${group.id}`,
      label: group.title,
    })),
    // Android has no separate engine to fetch: the binary is part of the app.
    ...(isAndroid ? [] : [{ href: "#view-engine", label: "Engine" }]),
  ];

  entries.forEach((entry, index) => {
    const item = document.createElement("li");
    const link = document.createElement("a");
    link.className = "rail-link";
    link.href = entry.href;
    link.innerHTML = `<span class="rail-num">${String(index + 1).padStart(2, "0")}</span><span>${entry.label}</span>`;
    link.addEventListener("click", (event) => {
      event.preventDefault();
      show(entry.href.slice(1));
    });
    item.append(link);
    list.append(item);
  });
}

function show(id: string): void {
  if (isAndroid && id === "view-engine") id = "view-run";

  const views = document.querySelectorAll<HTMLElement>(".view");
  let matched = false;
  views.forEach((view) => {
    const active = view.id === id;
    view.hidden = !active;
    matched = matched || active;
  });
  if (!matched) {
    show("view-run");
    return;
  }

  document.querySelectorAll<HTMLAnchorElement>(".rail-link").forEach((link) => {
    link.setAttribute("aria-current", String(link.getAttribute("href") === `#${id}`));
  });

  if (location.hash !== `#${id}`) {
    history.replaceState(null, "", `#${id}`);
  }

  if (id === "view-engine") {
    void refreshEngine();
    void updatePreview();
  }
}


function buildViews(): void {
  const container = el<HTMLElement>("#views");
  document.querySelectorAll<HTMLElement>(".view[data-generated]").forEach((node) => node.remove());

  for (const group of schema.groups) {
    const section = document.createElement("section");
    section.className = "view";
    section.id = `view-${group.id}`;
    section.dataset.generated = "true";
    section.hidden = true;
    section.setAttribute("aria-labelledby", `h-${group.id}`);

    const head = document.createElement("div");
    head.className = "view-head";
    const title = document.createElement("h2");
    title.id = `h-${group.id}`;
    title.textContent = group.title;
    const blurb = document.createElement("p");
    blurb.className = "lede";
    blurb.textContent = group.blurb;
    head.append(title, blurb);
    section.append(head);

    const fields = schema.fields.filter(
      (field) => field.group === group.id && !SKIP.has(field.id),
    );
    const coreIds = new Set(CORE[group.id] ?? []);
    const core = fields.filter((field) => coreIds.has(field.id));
    const rest = fields.filter((field) => !coreIds.has(field.id));

    for (const field of core) section.append(renderField(field));

    if (rest.length) {
      const more = document.createElement("details");
      more.className = "more";
      const summary = document.createElement("summary");
      summary.textContent = `Show ${rest.length} more option${rest.length === 1 ? "" : "s"}`;
      more.append(summary);
      for (const field of rest) more.append(renderField(field));
      section.append(more);
    }

    if (!core.length && !rest.length) {
      const empty = document.createElement("p");
      empty.className = "empty-state";
      empty.textContent = "Nothing here yet.";
      section.append(empty);
    }

    container.append(section);
  }
}

function renderField(field: Field): HTMLElement {
  const row = document.createElement("div");
  row.className = "field";
  if (field.kind === "toggle") row.classList.add("field-toggle");
  if (field.kind === "number") row.classList.add("field-narrow");

  const top = document.createElement("div");
  top.className = "field-top";

  const label = document.createElement("label");
  label.className = "field-label";
  label.htmlFor = `f-${field.id}`;
  label.textContent = field.label;

  const mark = document.createElement("code");
  mark.className = "field-flag";
  mark.textContent = [field.flag, field.envs[0]].filter(Boolean).join("  ");

  const control = document.createElement("div");
  control.className = "field-control";

  const help = document.createElement("p");
  help.className = "field-help";
  help.id = `help-${field.id}`;
  help.textContent = field.help;

  control.append(...buildControl(field, label));

  top.append(label, mark);
  row.append(top, control, help);
  return row;
}

function buildControl(field: Field, label: HTMLLabelElement): HTMLElement[] {
  const value = values[field.id] ?? field.default;

  if (field.kind === "toggle") {
    const box = document.createElement("input");
    box.type = "checkbox";
    box.id = `f-${field.id}`;
    box.checked = ["1", "true", "on", "yes"].includes(value.toLowerCase());
    const word = document.createElement("label");
    word.className = "switch-word";
    word.htmlFor = box.id;
    word.textContent = box.checked ? "On" : "Off";
    box.addEventListener("change", () => {
      values[field.id] = box.checked ? "1" : "0";
      word.textContent = box.checked ? "On" : "Off";
      onChange(field.id);
    });
    label.htmlFor = box.id;
    return [box, word];
  }

  if (field.kind === "select") {
    const select = document.createElement("select");
    select.id = `f-${field.id}`;
    if (!field.default) {
      select.append(new Option("Engine default", ""));
    }
    for (const option of field.options) {
      select.append(new Option(option, option));
    }
    select.value = value;
    select.addEventListener("change", () => {
      values[field.id] = select.value;
      onChange(field.id);
    });
    label.htmlFor = select.id;
    return [select];
  }

  const input = document.createElement("input");
  input.id = `f-${field.id}`;
  input.type = field.kind === "secret" ? "password" : field.kind === "number" ? "number" : "text";
  input.value = value;
  input.placeholder = field.placeholder;
  input.spellcheck = false;
  input.autocomplete = field.kind === "secret" ? "off" : "off";
  if (field.kind === "number") {
    input.min = "0";
    input.inputMode = "numeric";
  }
  input.addEventListener("input", () => {
    values[field.id] = field.id === "bind" || field.id === "http_proxy" ? clampPort(input.value) : input.value;
    onChange(field.id);
  });
  label.htmlFor = input.id;

  if (field.kind === "secret") {
    const reveal = document.createElement("button");
    reveal.type = "button";
    reveal.className = "btn btn-quiet";
    reveal.textContent = "Show";
    reveal.setAttribute("aria-pressed", "false");
    reveal.addEventListener("click", () => {
      const shown = input.type === "text";
      input.type = shown ? "password" : "text";
      reveal.textContent = shown ? "Show" : "Hide";
      reveal.setAttribute("aria-pressed", String(!shown));
    });
    return [input, reveal];
  }

  return [input];
}

function onChange(id: string): void {
  persist();
  if (id === "bind") refreshProxy();
  schedulePreview();
}

// A pasted command writes through the same values the form uses, so the visible controls
// have to follow. Rebuilding the views would work but would also drop the open disclosure
// and the person's place, so only the changed controls are repainted.
function syncField(id: string): void {
  const field = fieldById(id);
  if (!field) return;
  const value = values[id] ?? field.default;

  // Registration is rendered by the Engine view rather than by buildViews.
  if (id === "register") {
    const picker = document.getElementById("register-set") as HTMLSelectElement | null;
    if (picker) picker.value = value;
  }

  const control = document.getElementById(`f-${id}`);
  if (!control) return;

  if (field.kind === "toggle") {
    const box = control as HTMLInputElement;
    const on = ["1", "true", "on", "yes"].includes(value.toLowerCase());
    box.checked = on;
    const word = box.parentElement?.querySelector(".switch-word");
    if (word) word.textContent = on ? "On" : "Off";
    return;
  }

  (control as HTMLInputElement | HTMLSelectElement).value = value;
}


function schedulePreview(): void {
  window.clearTimeout(previewTimer);
  previewTimer = window.setTimeout(() => void updatePreview(), 280);
}

async function updatePreview(): Promise<void> {
  const node = el<HTMLPreElement>("#env-preview");
  try {
    const preview = await invoke<Preview>("preview_command", {
      settings: values,
      binaryPath: binaryPath || null,
    });
    if (preview.error) {
      node.textContent = `Cannot run these settings:\n${preview.error}`;
      return;
    }
    const lines = preview.env.length
      ? preview.env
      : ["Every option is at its engine default."];
    node.textContent = [`# ${preview.program}`, ...lines].join("\n");
  } catch (error) {
    node.textContent = String(error);
  }
}


function refreshProxy(): void {
  if (isAndroid) return;
  const bind = values.bind || "127.0.0.1:1819";
  el<HTMLElement>("#proxy").textContent = bind;
}


function tunNote(message: string, tone: "info" | "error" = "info"): void {
  const node = el<HTMLParagraphElement>("#tun-note");
  node.textContent = message;
  node.dataset.tone = tone;
  node.hidden = false;
}

function clearTunNote(): void {
  const node = el<HTMLParagraphElement>("#tun-note");
  node.hidden = true;
  node.textContent = "";
}

function clearSystemStopNote(): void {
  const node = el<HTMLParagraphElement>("#tun-note");
  if (!node.hidden && node.textContent === SYSTEM_STOP_NOTE) clearTunNote();
}

function settleTun(attempt = 0): void {
  if (tunSettle !== null) window.clearTimeout(tunSettle);
  tunSettle = window.setTimeout(() => {
    tunSettle = null;
    void (async () => {
      await refreshTun();
      if (tun.active && attempt < 12) settleTun(attempt + 1);
    })();
  }, 900);
}

function paintTun(): void {
  const box = el<HTMLInputElement>("#tun");
  const word = el<HTMLElement>("#tun-word");
  const badge = el<HTMLElement>("#tun-state");

  const wanted = tunBusy && tunTarget !== null ? tunTarget : tun.active;
  box.checked = wanted;
  word.textContent = tunBusy
    ? tunTarget
      ? "Starting"
      : "Stopping"
    : tun.active
      ? "On"
      : "Off";
  box.disabled =
    tunBusy || !tun.supported || !["starting", "connected"].includes(phase);

  const version = tun.version?.replace(/^sing-box version /, "");
  badge.textContent = !tun.supported
    ? "unavailable"
    : tun.installed
      ? version
        ? `bridge ${version}`
        : "bridge ready"
      : "bridge not installed";
}

async function refreshTun(): Promise<void> {
  try {
    tun = await invoke<TunStatus>("tun_status");
    paintTun();
    if (!tun.active) clearSystemStopNote();
  } catch (error) {
    tunNote(String(error), "error");
  }
}

async function toggleTun(): Promise<void> {
  const box = el<HTMLInputElement>("#tun");
  const wanted = box.checked;
  tunBusy = true;
  tunTarget = wanted;
  clearTunNote();
  paintTun();
  try {
    tun = await invoke<TunStatus>(
      wanted ? "start_system_route" : "stop_system_route",
      wanted ? { settings: values, binaryPath: binaryPath || null } : {},
    );
    toast(
      wanted
        ? "Every app now uses the tunnel."
        : "System traffic is back on the normal route.",
    );
  } catch (error) {
    tunNote(String(error), "error");
    await refreshTun();
  } finally {
    tunBusy = false;
    tunTarget = null;
    paintTun();
  }
}


function renderState(state: TunnelState): void {
  const wasConnected = phase === "connected";
  phase = state.phase;
  scanning = false;
  paintState(state.detail);

  // The popup belongs to the moment the tunnel starts carrying traffic, not to every
  // later update. Leaving "connected" closes it, so a stop from anywhere cannot leave it
  // sitting over an idle screen.
  if (phase === "connected" && !wasConnected) {
    showTunnelPopup();
  } else if (phase !== "connected") {
    hideTunnelPopup();
  }

  const running = !["stopped", "error"].includes(phase);
  el<HTMLButtonElement>("#start").disabled = running;
  el<HTMLButtonElement>("#stop").disabled = !running;
  el<HTMLButtonElement>("#check").disabled = !["starting", "connected"].includes(phase);
  paintTun();

  // The backend takes system routing down with the tunnel. The bridge needs a moment to
  // restore the routes, so read the state back until it reports off.
  if (!running && tun.active) {
    tunNote(SYSTEM_STOP_NOTE);
    settleTun();
  }
}

function paintState(detail?: string): void {
  const word = el<HTMLElement>("#state-word");
  const lamp = el<HTMLElement>("#lamp");
  const strip = el<HTMLElement>("#strip");

  let label = "Idle";
  let kind = "idle";
  if (phase === "starting") {
    // Endpoint discovery can take a while, and the engine binds its proxy port before it has
    // a route. Say so plainly instead of implying a working tunnel.
    label = "Connecting";
    kind = scanning ? "scanning" : "starting";
  } else if (phase === "connected") {
    label = "Connected";
    kind = "connected";
  } else if (phase === "stopping") {
    label = "Stopping";
    kind = "stopping";
  } else if (phase === "error") {
    label = "Error";
    kind = "error";
  }

  word.textContent = label;
  lamp.dataset.state = kind;
  strip.dataset.state = kind;

  if (detail) {
    el<HTMLElement>("#run-detail").textContent = detail;
  }
}

function applyStats(stats: StatsEvent): void {
  el<HTMLElement>("#down").textContent = stats.down;
  el<HTMLElement>("#up").textContent = stats.up;
  el<HTMLElement>("#down-rate").textContent = `${formatBytes(stats.downRate)}/s`;
  el<HTMLElement>("#up-rate").textContent = `${formatBytes(stats.upRate)}/s`;
  el<HTMLElement>("#uptime").textContent = stats.uptime;

  // The popup is a second view of the same reading, never a second reading.
  el<HTMLElement>("#tunnel-popup-down").textContent = stats.down;
  el<HTMLElement>("#tunnel-popup-up").textContent = stats.up;
  el<HTMLElement>("#tunnel-popup-down-rate").textContent = `${formatBytes(stats.downRate)}/s`;
  el<HTMLElement>("#tunnel-popup-up-rate").textContent = `${formatBytes(stats.upRate)}/s`;
}

// The engine reports a running total every couple of seconds. Appending each line turned the
// activity log into a wall of identical numbers, so the latest one updates a single row.
const STATS_LINE = /\[=\] up /;

function addLog(stream: string, line: string, ts: number): void {
  const log = el<HTMLElement>("#log");
  const stats = STATS_LINE.test(line);
  const last = log.lastElementChild as HTMLElement | null;
  if (stats && last?.dataset.stream === "stats") {
    const body = last.querySelector("span");
    if (body) body.textContent = line;
    const time = last.querySelector("time");
    if (time) {
      const date = new Date(ts);
      time.dateTime = date.toISOString();
      time.textContent = date.toLocaleTimeString([], { hour12: false });
    }
    if (el<HTMLInputElement>("#follow").checked) {
      log.scrollTop = log.scrollHeight;
    }
    return;
  }

  const row = document.createElement("div");
  row.className = "console-line";

  const tone = stats
    ? "stats"
    : /\[-\]|\berror\b/i.test(line)
      ? "error"
      : /\[\+\]/.test(line)
        ? "system"
        : stream;
  row.dataset.stream = tone;

  const time = document.createElement("time");
  const date = new Date(ts);
  time.dateTime = date.toISOString();
  time.textContent = date.toLocaleTimeString([], { hour12: false });

  const body = document.createElement("span");
  body.textContent = line;

  row.append(time, body);
  log.append(row);
  el<HTMLElement>("#log-empty").hidden = log.childElementCount > 0;

  if (phase === "starting" && /scan mode=|hunting for|scanning/i.test(line)) {
    scanning = true;
    paintState();
  }

  if (el<HTMLInputElement>("#follow").checked) {
    log.scrollTop = log.scrollHeight;
  }

  while (log.childElementCount > 1200) {
    log.firstElementChild?.remove();
  }
}


function engineNote(message: string, tone: "info" | "error" = "info"): void {
  const node = el<HTMLParagraphElement>("#engine-note");
  node.textContent = message;
  node.dataset.tone = tone;
  node.hidden = false;
}

function clearEngineNote(): void {
  const node = el<HTMLParagraphElement>("#engine-note");
  node.hidden = true;
  node.textContent = "";
}

async function refreshEngine(): Promise<void> {
  const version = el<HTMLElement>("#engine-version");
  const source = el<HTMLElement>("#engine-source");
  const path = el<HTMLElement>("#engine-path");

  version.textContent = "checking";
  source.textContent = "checking";
  path.textContent = "checking";
  clearEngineNote();

  try {
    const info = await invoke<BinaryInfo>("binary_status", {
      binaryPath: binaryPath || null,
    });
    version.textContent = info.found ? info.version ?? "found, no version reported" : "not installed";
    source.textContent = info.source;
    path.textContent = info.path || "none";
    el<HTMLElement>("#engine-line").textContent = info.found
      ? `Engine ${info.version ?? ""} ready`.trim()
      : "Engine not installed";
    if (info.note) {
      engineNote(info.note, info.found ? "info" : "error");
    }
  } catch (error) {
    version.textContent = "unknown";
    source.textContent = "unknown";
    path.textContent = "unknown";
    engineNote(String(error), "error");
    el<HTMLElement>("#engine-line").textContent = "Engine check failed";
  }
}

function applyDownload(progress: DownloadProgress): void {
  const wrap = el<HTMLDivElement>("#progress");
  const bar = el<HTMLElement>("#progress-bar");
  const text = el<HTMLParagraphElement>("#progress-text");
  wrap.hidden = false;
  const percent =
    progress.total > 0 ? Math.min(100, (progress.downloaded / progress.total) * 100) : 0;
  bar.style.width = `${percent}%`;
  switch (progress.phase) {
    case "resolving":
      text.textContent = "Looking up the latest official release";
      break;
    case "verifying":
      text.textContent = "Checking the download against its published checksum";
      break;
    case "extracting":
      text.textContent = "Installing the engine and its transports";
      break;
    case "done":
      text.textContent = "The latest build is installed.";
      break;
    default:
      text.textContent =
        progress.total > 0
          ? `Downloading ${formatBytes(progress.downloaded)} of ${formatBytes(progress.total)}`
          : "Downloading the engine";
  }
}


function bindActions(): void {
  el<HTMLButtonElement>("#start").addEventListener("click", () => void start());
  el<HTMLButtonElement>("#stop").addEventListener("click", () => void stop());
  el<HTMLButtonElement>("#tunnel-popup-close").addEventListener("click", hideTunnelPopup);
  el<HTMLButtonElement>("#tunnel-popup-open").addEventListener("click", () => {
    hideTunnelPopup();
    show("view-run");
  });
  el<HTMLButtonElement>("#tunnel-popup-disconnect").addEventListener("click", () => {
    hideTunnelPopup();
    void stop();
  });
  document.addEventListener("keydown", (event) => {
    if (event.key === "Escape") hideTunnelPopup();
  });
  el<HTMLButtonElement>("#check").addEventListener("click", () => void check());
  el<HTMLButtonElement>("#copy").addEventListener("click", () => void copyProxy());
  el<HTMLButtonElement>("#copy-env").addEventListener("click", () => void copyEnv());
  el<HTMLButtonElement>("#copy-log").addEventListener("click", () => void copyLog());
  el<HTMLButtonElement>("#clear-log").addEventListener("click", () => clearLog());
  el<HTMLButtonElement>("#command-apply").addEventListener("click", () => void applyCommand());
  el<HTMLInputElement>("#command").addEventListener("keydown", (event) => {
    if (event.key === "Enter") {
      event.preventDefault();
      void applyCommand();
    }
  });

  // The run view gives the log the rest of the window, which on a phone is less than the
  // command line needs. Marking the body lets the stylesheet switch to a scrolling column
  // while the block is open, and the block scrolls into view so it is not opened below the
  // fold.
  const command = document.querySelector<HTMLDetailsElement>("details.command-block");
  command?.addEventListener("toggle", () => {
    document.body.classList.toggle("command-open", command.open);
    // The class changes the height of the view; scroll after that layout lands so the whole
    // block, including Apply, ends up above the tab bar. `scrollIntoView` measures the
    // collapsed block, which is why this scrolls the work area itself.
    if (command.open) {
      requestAnimationFrame(() => {
        const work = command.closest<HTMLElement>(".work");
        if (work) work.scrollTop = work.scrollHeight;
      });
    }
  });
  el<HTMLButtonElement>("#download").addEventListener("click", () => void download());
  el<HTMLButtonElement>("#refresh-engine").addEventListener("click", () => void refreshEngine());
  el<HTMLButtonElement>("#open-data").addEventListener("click", () => void openData());
  el<HTMLButtonElement>("#open-project").addEventListener("click", () => void openProject());
  el<HTMLButtonElement>("#register-run").addEventListener("click", () => void register());
  el<HTMLInputElement>("#tun").addEventListener("change", () => void toggleTun());

  const binary = el<HTMLInputElement>("#binary-path");
  binary.value = binaryPath;
  binary.addEventListener("input", () => {
    binaryPath = binary.value.trim();
    localStorage.setItem(BINARY_KEY, binaryPath);
    schedulePreview();
  });
  binary.addEventListener("change", () => void refreshEngine());
}

async function start(): Promise<void> {
  clearNote();
  const button = el<HTMLButtonElement>("#start");
  button.disabled = true;
  try {
    await invoke("start_tunnel", { settings: values, binaryPath: binaryPath || null });
  } catch (error) {
    note(String(error), "error");
    button.disabled = false;
  }
}

async function stop(): Promise<void> {
  clearNote();
  try {
    await invoke("stop_tunnel");
  } catch (error) {
    note(String(error), "error");
  }
}

// The Quick Settings tile cannot start the engine itself: the settings live in this web
// view and the first connect needs the system's VPN consent prompt. Android keeps the
// request until this runs, so a cold start from the tile arrives here too.
async function consumeQuickAction(): Promise<void> {
  let action: string | null = null;
  try {
    action = await invoke<string | null>("take_quick_action");
  } catch {
    return;
  }
  if (!action) return;

  if (action === "connect") {
    if (["starting", "connected", "stopping"].includes(phase)) return;
    await start();
  } else if (action === "disconnect") {
    if (["stopped", "error"].includes(phase)) return;
    await stop();
  } else if (action === "open") {
    show("view-run");
  }
}

async function check(): Promise<void> {
  clearNote();
  const button = el<HTMLButtonElement>("#check");
  button.disabled = true;
  button.textContent = "Checking";
  try {
    const result = await invoke<ProxyTest>("test_proxy", {
      socks: values.bind || "127.0.0.1:1819",
    });
    const exit = el<HTMLElement>("#exit");
    if (result.ok) {
      exit.textContent = [result.loc, result.colo].filter(Boolean).join(" / ") || "on";
      note(
        `A real request came back through the proxy in ${result.elapsedMs} ms. WARP is on${
          result.loc ? `, exit ${result.loc}` : ""
        }.`,
      );
    } else {
      exit.textContent = "not measured";
      note(result.detail, "error");
    }
  } catch (error) {
    note(String(error), "error");
  } finally {
    button.textContent = "Check route";
    button.disabled = !["starting", "connected"].includes(phase);
  }
}

async function copyProxy(): Promise<void> {
  const address = values.bind || "127.0.0.1:1819";
  if (await writeClipboard(address)) {
    toast(`Copied ${address}`);
  } else {
    toast("The clipboard refused. Select the address and copy it by hand.");
  }
}

async function copyEnv(): Promise<void> {
  const text = el<HTMLPreElement>("#env-preview").textContent ?? "";
  if (await writeClipboard(text)) {
    toast("Copied the engine environment.");
  } else {
    toast("The clipboard refused.");
  }
}

/** The clipboard API needs a secure context; the selection fallback covers a plain webview. */
async function writeClipboard(text: string): Promise<boolean> {
  // The Android WebView refuses its own clipboard even for a plain tap, so the platform
  // clipboard is written by the backend. The web APIs below then serve the demo and any
  // host without that command.
  try {
    await invoke("copy_text", { text });
    return true;
  } catch {
    // Fall through to the web clipboard.
  }

  try {
    if (navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text);
      return true;
    }
  } catch {
    // Fall through to the selection method.
  }

  try {
    const area = document.createElement("textarea");
    area.value = text;
    area.setAttribute("readonly", "");
    area.style.position = "fixed";
    area.style.opacity = "0";
    document.body.append(area);
    area.select();
    const copied = document.execCommand("copy");
    area.remove();
    return copied;
  } catch {
    return false;
  }
}

/** The activity log is plain text, so a whole copy is more useful than one line at a time. */
async function copyLog(): Promise<void> {
  const rows = [...document.querySelectorAll<HTMLElement>("#log .console-line")];
  if (!rows.length) {
    toast("The activity log is empty.");
    return;
  }

  const text = rows
    .map((row) => {
      const time = row.querySelector("time")?.textContent?.trim() ?? "";
      const body = row.querySelector("span")?.textContent ?? "";
      return time ? `${time}  ${body}` : body;
    })
    .join("\n");

  if (await writeClipboard(text)) {
    toast(`Copied ${rows.length} log line${rows.length === 1 ? "" : "s"}.`);
  } else {
    toast("The clipboard refused. Select the log text and copy it by hand.");
  }
}

/** A pasted `aether ...` line configures the same values the form edits. */
async function applyCommand(): Promise<void> {
  const input = el<HTMLInputElement>("#command");
  const button = el<HTMLButtonElement>("#command-apply");
  const line = input.value.trim();
  clearCommandNote();
  if (!line) {
    commandNote("Type a command such as aether --masque --turbo -4.", "error");
    return;
  }

  button.disabled = true;
  button.textContent = "Applying";
  try {
    const result = await invoke<AppliedCommand>("apply_command", { line });
    for (const [id, value] of Object.entries(result.values)) {
      values[id] = value;
      syncField(id);
    }

    const labels = result.changed.map((id) => fieldById(id)?.label ?? id);
    if (labels.length) {
      persist();
      refreshProxy();
      schedulePreview();
      addLog("system", `Command applied: ${line}`, Date.now());
      toast(`Applied ${labels.length} option${labels.length === 1 ? "" : "s"}.`);
      input.value = "";
    }

    const applied = labels.length ? `Applied: ${labels.join(", ")}.` : "";
    const message = [applied, result.message ?? ""].filter(Boolean).join(" ");
    commandNote(message || "The command changed nothing.");
  } catch (error) {
    commandNote(String(error), "error");
  } finally {
    button.disabled = false;
    button.textContent = "Apply";
  }
}

function clearLog(): void {
  el<HTMLElement>("#log").replaceChildren();
  el<HTMLElement>("#log-empty").hidden = false;
}

async function download(): Promise<void> {
  const button = el<HTMLButtonElement>("#download");
  button.disabled = true;
  button.textContent = "Downloading";
  el<HTMLDivElement>("#progress").hidden = false;
  clearEngineNote();
  try {
    const info = await invoke<BinaryInfo>("download_binary");
    toast(`Installed ${info.version ?? "the latest build"}.`);
    await refreshEngine();
    engineNote(
      `Installed Aether ${info.version ?? ""} from the official release.`.trim(),
      "info",
    );
  } catch (error) {
    await refreshEngine();
    engineNote(String(error), "error");
  } finally {
    button.disabled = false;
    button.textContent = "Download latest";
  }
}

async function openData(): Promise<void> {
  try {
    await invoke("open_data_dir");
  } catch (error) {
    engineNote(String(error), "error");
  }
}

async function openProject(): Promise<void> {
  try {
    await invoke("open_project");
  } catch (error) {
    engineNote(String(error), "error");
  }
}

async function register(): Promise<void> {
  const select = el<HTMLSelectElement>("#register-set");
  const pick = select.value;
  if (!pick) {
    engineNote("Choose which identity set to register.", "error");
    return;
  }
  clearEngineNote();
  const button = el<HTMLButtonElement>("#register-run");
  button.disabled = true;
  button.textContent = "Registering";
  try {
    await invoke("register_identities", {
      settings: values,
      binaryPath: binaryPath || null,
      which: pick,
    });
    toast("Registration finished.");
    engineNote("Registration finished.", "info");
  } catch (error) {
    engineNote(String(error), "error");
  } finally {
    button.disabled = false;
    button.textContent = "Register";
  }
}


async function bindEvents(): Promise<void> {
  await Promise.all([
    listen<LogEvent>("tunnel-log", (event) =>
      addLog(event.payload.stream, event.payload.line, event.payload.ts),
    ),
    listen<StatsEvent>("tunnel-stats", (event) => applyStats(event.payload)),
    listen<TunnelState>("tunnel-state", (event) => renderState(event.payload)),
    listen<DownloadProgress>("download-progress", (event) =>
      applyDownload(event.payload),
    ),
    listen<TunProgress>("tun-progress", (event) => {
      if (tunBusy) tunNote(event.payload.detail);
    }),
    // A wake-up only: the action is taken from Rust so the boot check and this event
    // cannot both act on the same tap.
    listen<{ action: string }>("quick-action", () => void consumeQuickAction()),
  ]);
}


async function boot(): Promise<void> {
  initTheme();
  buildStrip();

  try {
    schema = await invoke<Schema>("field_schema");
  } catch (error) {
    el<HTMLElement>("#run-detail").textContent = `The settings could not be loaded: ${String(error)}`;
    return;
  }

  const stored = localStorage.getItem(SETTINGS_KEY);
  applyDefaults(schema.fields, stored ? JSON.parse(stored) : {});

  buildRail();
  buildViews();
  bindActions();
  applyPlatform();
  refreshProxy();
  try {
    renderState(await invoke<TunnelState>("tunnel_status"));
  } catch (error) {
    note(`The engine status could not be read: ${String(error)}`, "error");
  }

  const engineSelect = el<HTMLSelectElement>("#register-set");
  const savedRegister = values.register;
  if (engineSelect) {
    engineSelect.value =
      savedRegister && engineSelect.querySelector(`option[value="${savedRegister}"]`)
        ? savedRegister
        : "masque";
  }

  show(location.hash.startsWith("#view-") ? location.hash.slice(1) : "view-run");

  await bindEvents().catch((error) => {
    addLog("system", `Could not subscribe to engine events: ${String(error)}`, Date.now());
  });

  // The tile can open the app before the web view is mounted, and a request can arrive
  // while the process is alive but the web view is not listening. Both paths end here.
  void consumeQuickAction();
  window.addEventListener("focus", () => void consumeQuickAction());
  document.addEventListener("visibilitychange", () => {
    if (document.visibilityState === "visible") void consumeQuickAction();
  });

  addLog("system", "Aether - Client is ready.", Date.now());
  if (!isAndroid) {
    void refreshEngine();
    void refreshTun();
    void updatePreview();
  }
}

function buildStrip(): void {
  const strip = el<HTMLElement>("#strip");
  for (let index = 0; index < 28; index += 1) {
    const segment = document.createElement("span");
    segment.style.setProperty("--i", String(index));
    strip.append(segment);
  }
}

if (document.readyState === "loading") {
  document.addEventListener("DOMContentLoaded", () => void boot());
} else {
  void boot();
}
