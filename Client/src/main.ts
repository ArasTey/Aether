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

type RoutingMode = "all" | "only" | "except";

interface RoutingChoice {
  mode: RoutingMode;
  packages: string[];
}

interface InstalledApp {
  package: string;
  label: string;
}

interface CheckResult {
  id: string;
  index: number;
  total: number;
  label: string;
  protocol: string;
  transport: string | null;
  state: string;
  detail: string;
  elapsedMs: number;
  command: string | null;
  loc: string | null;
  colo: string | null;
  ip: string | null;
}

interface AutoCheckResult {
  cancelled: boolean;
  results: CheckResult[];
  workingCommands: string[];
  summary: string;
  elapsedMs: number;
}

type Values = Record<string, string>;


const SETTINGS_KEY = "aetherclient.settings.v1";
const THEME_KEY = "aetherclient.theme";
const BINARY_KEY = "aetherclient.binary";
const ROUTING_KEY = "aetherclient.routing.v1";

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

// Android's per-app split tunnel. The choice lives in localStorage and is sent with each
// Start, so the Quick Settings tile and the button always apply the same routing rules.
let routing: RoutingChoice = { mode: "all", packages: [] };
let installedApps: InstalledApp[] = [];
let appsLoading = false;
let appsLoaded = false;
let appsError = "";
let routingPickerOpen = false;
let appsFilter = "";

// Each connection method runs in its own engine process; events repaint the rows while
// the command resolves with the final command list.
let autoRunning = false;
let autoRows = new Map<string, CheckResult>();
let autoWorking: string[] = [];
let autoSummary = "";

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
// On desktop the same card announces the live tunnel, but only claims apps when System
// traffic is actually carrying them, and describes the per-app choice when one is set.
function tunnelPopupDetail(): string {
  if (!isAndroid && !tun.active) {
    const bind = values.bind || "127.0.0.1:1819";
    return `The local SOCKS5 proxy is live on ${bind}.`;
  }
  const selected = routing.packages.length;
  if (routing.mode === "only" && selected > 0) {
    return `${selected} selected app${selected === 1 ? "" : "s"} ${
      selected === 1 ? "goes" : "go"
    } through the tunnel. Other apps connect directly.`;
  }
  if (routing.mode === "except" && selected > 0) {
    return `Selected apps bypass the tunnel and connect directly; every other app goes through it. They can use the local SOCKS5 proxy ${routingProxyAddress()}.`;
  }
  return "Every app on this device is going through the tunnel.";
}

function showTunnelPopup(): void {
  el<HTMLElement>("#tunnel-popup-status").textContent = "Connected";
  el<HTMLElement>("#tunnel-popup-lamp").dataset.state = "connected";
  el<HTMLElement>("#tunnel-popup-detail").textContent = tunnelPopupDetail();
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

  const routingIntro = document.getElementById("routing-intro");
  if (routingIntro) {
    routingIntro.textContent = isAndroid
      ? "Choose which apps use the Android VPN. Apps left out connect directly; apps that skip the VPN can instead use Aether's local SOCKS5 proxy."
      : "Choose which apps use the tunnel once System traffic is on. Apps left out connect directly; apps that skip the tunnel can instead use Aether's local SOCKS5 proxy.";
  }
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

function routingProxyAddress(): string {
  const bind = values.bind || "127.0.0.1:1819";
  const match = bind.match(/:(\d+)\]?$/);
  const port = match ? match[1] : "1819";
  return `127.0.0.1:${port}`;
}

/** Matches the backend: package names on Android, process names on desktop. */
function validRoutingApp(name: string): boolean {
  if (!name || name.length > 128) return false;
  if (isAndroid) return /^[A-Za-z0-9._]+$/.test(name);
  return !/[\\/\u0000-\u001f\u007f]/.test(name);
}

function loadRouting(): void {
  try {
    const raw = localStorage.getItem(ROUTING_KEY);
    if (!raw) return;
    const parsed = JSON.parse(raw) as { mode?: unknown; packages?: unknown };
    const mode: RoutingMode =
      parsed.mode === "only" || parsed.mode === "except" ? parsed.mode : "all";
    const packages = Array.isArray(parsed.packages)
      ? parsed.packages
          .filter(
            (item): item is string =>
              typeof item === "string" && validRoutingApp(item.trim()),
          )
          .map((item) => item.trim())
      : [];
    routing = { mode, packages: [...new Set(packages)] };
  } catch {
    routing = { mode: "all", packages: [] };
  }
}

function persistRouting(): void {
  localStorage.setItem(ROUTING_KEY, JSON.stringify(routing));
}

function routingSelectedCount(): number {
  return routing.packages.length;
}

function routingSummaryLabel(): string {
  const count = routingSelectedCount();
  if (routing.mode === "only") {
    return count ? `Only ${count} app${count === 1 ? "" : "s"}` : "No apps selected";
  }
  if (routing.mode === "except") {
    return count ? `${count} app${count === 1 ? "" : "s"} bypass` : "All apps";
  }
  return "All apps";
}

/** Repaints the per-app summary, proxy address and tunnel readout without touching the list. */
function updateRoutingSummary(): void {
  const modeSelect = document.getElementById("routing-mode") as HTMLSelectElement | null;
  if (modeSelect) modeSelect.value = routing.mode;

  const count = routingSelectedCount();
  const state = document.getElementById("routing-state");
  if (state) state.textContent = routingSummaryLabel();
  // Android has no local proxy readout, so the first item describes the per-app mode. On
  // desktop it stays the SOCKS5 address and the per-app block carries the summary.
  if (isAndroid) {
    const proxy = document.getElementById("proxy");
    if (proxy) proxy.textContent = routingSummaryLabel();
  }

  const appsRow = document.getElementById("routing-apps-row");
  const picker = document.getElementById("routing-picker");
  const proxyBlock = document.getElementById("routing-proxy");
  const listActive = routing.mode !== "all";
  if (appsRow) appsRow.hidden = !listActive;
  if (picker) picker.hidden = !(listActive && routingPickerOpen);
  if (proxyBlock) proxyBlock.hidden = routing.mode !== "except";

  const countLabel = document.getElementById("routing-count");
  if (countLabel) countLabel.textContent = `${count} selected`;
  const clear = document.getElementById("routing-clear");
  if (clear) clear.hidden = count === 0;
  const pick = document.getElementById("routing-pick") as HTMLButtonElement | null;
  if (pick) {
    pick.setAttribute("aria-expanded", String(routingPickerOpen && listActive));
    pick.textContent = routingPickerOpen && listActive ? "Done" : "Choose apps";
  }
  const help = document.getElementById("routing-help");
  if (help) {
    const carrier = isAndroid ? "VPN" : "tunnel";
    const when = isAndroid ? "" : " when System traffic is on";
    help.textContent =
      routing.mode === "only"
        ? `Only these apps use the ${carrier}${when}. Every other app connects directly.`
        : routing.mode === "except"
          ? `These apps skip the ${carrier}${when} and connect directly. Every other app uses it.`
          : "Pick installed apps. The list stays on the device.";
  }
  const address = document.getElementById("routing-proxy-address");
  if (address) address.textContent = routingProxyAddress();
}

function routingNote(message: string, tone: "info" | "error" = "info"): void {
  const node = document.getElementById("routing-note");
  if (!node) return;
  node.textContent = message;
  node.dataset.tone = tone;
  node.hidden = false;
}

function clearRoutingNote(): void {
  const node = document.getElementById("routing-note");
  if (!node) return;
  node.hidden = true;
  node.textContent = "";
}

function renderRoutingPicker(): void {
  const list = document.getElementById("app-list");
  if (!list) return;
  list.replaceChildren();

  if (appsLoading) {
    routingNote("Loading installed apps…");
    return;
  }
  if (appsError) {
    routingNote(appsError, "error");
    return;
  }
  clearRoutingNote();
  if (!appsLoaded) return;

  const needle = appsFilter.trim().toLowerCase();
  const shown = installedApps.filter(
    (app) =>
      !needle ||
      app.label.toLowerCase().includes(needle) ||
      app.package.toLowerCase().includes(needle),
  );
  if (!shown.length) {
    const empty = document.createElement("p");
    empty.className = "empty-state";
    empty.textContent = installedApps.length
      ? "No installed app matches that search."
      : isAndroid
        ? "Android did not report any launchable apps."
        : "No installed apps were found on this computer.";
    list.append(empty);
    return;
  }

  for (const app of shown) {
    const row = document.createElement("label");
    row.className = "app-row";
    const box = document.createElement("input");
    box.type = "checkbox";
    box.value = app.package;
    box.checked = routing.packages.includes(app.package);
    box.addEventListener("change", () => {
      const selected = new Set(routing.packages);
      if (box.checked) selected.add(app.package);
      else selected.delete(app.package);
      routing.packages = [...selected];
      persistRouting();
      updateRoutingSummary();
    });
    const text = document.createElement("span");
    text.className = "app-text";
    const name = document.createElement("span");
    name.className = "app-name";
    name.textContent = app.label || app.package;
    const id = document.createElement("span");
    id.className = "app-package";
    id.textContent = app.package;
    text.append(name, id);
    row.append(box, text);
    list.append(row);
  }
}

function paintRouting(): void {
  updateRoutingSummary();
  if (routingPickerOpen && routing.mode !== "all") renderRoutingPicker();
}

async function loadInstalledApps(): Promise<void> {
  if (appsLoading || appsLoaded) return;
  appsLoading = true;
  appsError = "";
  paintRouting();
  try {
    const apps = await invoke<InstalledApp[]>("installed_apps");
    installedApps = Array.isArray(apps)
      ? apps
          .filter(
            (app): app is InstalledApp =>
              !!app && typeof app.package === "string" && typeof app.label === "string",
          )
          .map((app) => ({ package: app.package, label: app.label }))
      : [];
    appsLoaded = true;
  } catch (error) {
    appsError = String(error);
  } finally {
    appsLoading = false;
    paintRouting();
  }
}

function toggleRoutingPicker(): void {
  if (routing.mode === "all") return;
  routingPickerOpen = !routingPickerOpen;
  updateRoutingSummary();
  if (routingPickerOpen) {
    paintRouting();
    void loadInstalledApps();
    const search = document.getElementById("routing-search") as HTMLInputElement | null;
    search?.focus();
  }
}

function clearRoutingSelection(): void {
  routing.packages = [];
  persistRouting();
  updateRoutingSummary();
  renderRoutingPicker();
}

async function copyRoutingProxy(): Promise<void> {
  const address = routingProxyAddress();
  if (await writeClipboard(address)) toast(`Copied ${address}`);
  else toast("The clipboard refused. Select the address and copy it by hand.");
}

function autoCheckStateLabel(state: string): string {
  switch (state) {
    case "running":
      return "Testing";
    case "ok":
      return "Works";
    case "failed":
      return "Failed";
    case "cancelled":
      return "Stopped";
    case "skipped":
      return "Skipped";
    default:
      return "Waiting";
  }
}

function autoNote(message: string, tone: "info" | "error" = "info"): void {
  const node = document.getElementById("auto-check-note");
  if (!node) return;
  node.textContent = message;
  node.dataset.tone = tone;
  node.hidden = false;
}

function clearAutoNote(): void {
  const node = document.getElementById("auto-check-note");
  if (!node) return;
  node.hidden = true;
  node.textContent = "";
}

function paintAutoControls(): void {
  const canCheckTunnel =
    ["stopped", "error"].includes(phase) && !tun.active && !tunBusy;
  const start = document.getElementById("auto-check-start") as HTMLButtonElement | null;
  const stop = document.getElementById("auto-check-stop") as HTMLButtonElement | null;
  const tunnelStart = document.getElementById("start") as HTMLButtonElement | null;
  if (start) start.disabled = autoRunning || !canCheckTunnel;
  if (stop) stop.disabled = !autoRunning;
  if (tunnelStart) tunnelStart.disabled = autoRunning || !canCheckTunnel;
}

function renderAutoCheckRows(): void {
  const list = document.getElementById("auto-check-list");
  const progress = document.getElementById("auto-check-progress");
  const bar = document.getElementById("auto-check-bar");
  const progressText = document.getElementById("auto-check-progress-text");
  const empty = document.getElementById("auto-check-empty");
  const rows = [...autoRows.values()].sort((a, b) => a.index - b.index);
  if (list) {
    list.replaceChildren();
    for (const row of rows) {
      const item = document.createElement("li");
      item.className = "check-row";
      item.dataset.state = row.state;

      const head = document.createElement("div");
      head.className = "check-head";
      const label = document.createElement("span");
      label.className = "check-label";
      label.textContent = row.label;
      const badge = document.createElement("span");
      badge.className = "check-badge";
      badge.textContent = autoCheckStateLabel(row.state);
      head.append(label, badge);

      const detail = document.createElement("p");
      detail.className = "check-detail";
      detail.textContent = row.detail;

      item.append(head, detail);

      if (row.state === "ok") {
        const meta = [row.ip, row.loc, row.colo].filter(Boolean).join(" · ");
        if (meta) {
          const facts = document.createElement("p");
          facts.className = "check-meta";
          facts.textContent = meta;
          item.append(facts);
        }
        if (row.command) {
          const command = document.createElement("code");
          command.className = "check-command";
          command.textContent = row.command;
          item.append(command);
        }
      }
      list.append(item);
    }
  }

  const total = rows.length;
  const finished = rows.filter((row) =>
    ["ok", "failed", "cancelled", "skipped"].includes(row.state),
  ).length;
  if (progress) progress.hidden = !autoRunning;
  if (bar) {
    const width = total ? Math.round((finished / total) * 100) : 0;
    bar.style.width = `${autoRunning && !total ? 0 : width}%`;
  }
  if (progressText) {
    if (autoRunning) {
      const running = rows.filter((row) => row.state === "running");
      if (running.length > 1) {
        progressText.textContent = `Testing ${running.length} methods at once (${running[0].label} and ${running.length - 1} more)…`;
      } else if (running.length === 1) {
        progressText.textContent = `Testing ${running[0].label} (${finished + 1} of ${total})…`;
      } else {
        progressText.textContent = total
          ? `Checked ${finished} of ${total} methods…`
          : "Starting the method check…";
      }
    } else if (autoSummary) {
      progressText.textContent = autoSummary;
    }
  }
  if (empty) empty.hidden = autoRunning || total > 0 || !!autoSummary;
}

function applyAutoCheckEvent(item: CheckResult): void {
  if (!item || typeof item.id !== "string") return;
  autoRows.set(item.id, item);
  renderAutoCheckRows();
}

function showAutoResult(result: AutoCheckResult): void {
  const wrap = document.getElementById("auto-result");
  const summary = document.getElementById("auto-result-summary");
  const commands = document.getElementById("auto-result-commands");
  if (!wrap || !summary || !commands) return;

  wrap.hidden = false;
  const seconds = (result.elapsedMs / 1000).toFixed(1);
  summary.textContent = `${result.summary} The check took ${seconds} s.`;
  commands.replaceChildren();
  if (!autoWorking.length) {
    const none = document.createElement("p");
    none.className = "empty-state";
    none.textContent =
      "No method carried a real request, so there is no working command to suggest.";
    commands.append(none);
    return;
  }

  for (const line of autoWorking) {
    const item = document.createElement("div");
    item.className = "command-item";
    const code = document.createElement("code");
    code.textContent = line;
    const copy = document.createElement("button");
    copy.type = "button";
    copy.className = "link";
    copy.textContent = "Copy";
    copy.addEventListener("click", () => void copyAutoCommand(line));
    item.append(code, copy);
    commands.append(item);
  }
}

function applyAutoCheckResult(result: AutoCheckResult): void {
  autoRunning = false;
  autoSummary = result.summary ?? "";
  autoWorking = Array.isArray(result.workingCommands) ? result.workingCommands : [];
  for (const item of result.results ?? []) {
    if (item && typeof item.id === "string") autoRows.set(item.id, item);
  }
  const tone = result.cancelled || autoWorking.length ? "info" : "error";
  autoNote(autoSummary || "The network check finished.", tone);
  showAutoResult(result);
  renderAutoCheckRows();
  paintAutoControls();
}

async function copyAutoCommand(line: string): Promise<void> {
  if (await writeClipboard(line)) toast("Copied the working command.");
  else toast("The clipboard refused. Select the command and copy it by hand.");
}

async function startAutoCheck(): Promise<void> {
  if (autoRunning) return;
  clearAutoNote();
  if (!["stopped", "error"].includes(phase)) {
    autoNote("Stop the tunnel before running the automatic network check.", "error");
    return;
  }
  if (tun.active || tunBusy) {
    autoNote("Turn System traffic off before running the automatic network check.", "error");
    return;
  }
  autoRunning = true;
  autoRows = new Map();
  autoWorking = [];
  autoSummary = "";
  const resultWrap = document.getElementById("auto-result");
  if (resultWrap) resultWrap.hidden = true;
  renderAutoCheckRows();
  paintAutoControls();

  try {
    const result = await invoke<AutoCheckResult>("auto_check_methods", {
      settings: values,
      binaryPath: binaryPath || null,
    });
    applyAutoCheckResult(result);
  } catch (error) {
    autoRunning = false;
    autoSummary = "";
    autoNote(String(error), "error");
    renderAutoCheckRows();
    paintAutoControls();
  }
}

async function stopAutoCheck(): Promise<void> {
  if (!autoRunning) return;
  autoNote("Stopping the running checks…");
  const stop = document.getElementById("auto-check-stop") as HTMLButtonElement | null;
  if (stop) stop.disabled = true;
  try {
    await invoke("cancel_auto_check");
  } catch (error) {
    autoNote(String(error), "error");
  }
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

  // Method testing sits right beside Connections on every platform.
  const connect = entries.findIndex((entry) => entry.href === "#view-connect");
  entries.splice(connect >= 0 ? connect + 1 : entries.length, 0, {
    href: "#view-autocheck",
    label: "Auto check",
  });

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

  const previous = document.querySelector<HTMLElement>(".view:not([hidden])")?.id;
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
    const active = link.getAttribute("href") === `#${id}`;
    link.setAttribute("aria-current", String(active));
    // On a phone the tab bar scrolls sideways; bring the chosen tab into view so a
    // deep link or a programmatic move never leaves the highlight off-screen.
    if (active && isAndroid) {
      const list = link.closest<HTMLElement>(".rail-list");
      if (list) {
        const item = link.getBoundingClientRect();
        const rail = list.getBoundingClientRect();
        if (item.left < rail.left || item.right > rail.right) {
          list.scrollLeft += item.left - rail.left - (rail.width - item.width) / 2;
        }
      }
    }
  });

  // Every view shares the single scroll area, so start a newly opened tab at its top
  // instead of inheriting the previous page's scroll offset.
  if (previous !== id) {
    const work = document.querySelector<HTMLElement>(".work");
    if (work) work.scrollTop = 0;
  }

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
  if (!isAndroid) {
    const bind = values.bind || "127.0.0.1:1819";
    el<HTMLElement>("#proxy").textContent = bind;
  }
  updateRoutingSummary();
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
  paintAutoControls();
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
      wanted
        ? {
            settings: values,
            binaryPath: binaryPath || null,
            routing: { mode: routing.mode, packages: routing.packages },
          }
        : {},
    );
    const selected = routing.packages.length;
    toast(
      wanted
        ? routing.mode === "only" && selected > 0
          ? `Only the ${selected} selected app${selected === 1 ? "" : "s"} ${
              selected === 1 ? "uses" : "use"
            } the tunnel.`
          : routing.mode === "except" && selected > 0
            ? `The ${selected} selected app${selected === 1 ? "" : "s"} bypass${
                selected === 1 ? "es" : ""
              } the tunnel.`
            : "Every app now uses the tunnel."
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


function resetReadout(): void {
  el<HTMLElement>("#down").textContent = "0 B";
  el<HTMLElement>("#up").textContent = "0 B";
  el<HTMLElement>("#down-rate").textContent = "0 B/s";
  el<HTMLElement>("#up-rate").textContent = "0 B/s";
  el<HTMLElement>("#uptime").textContent = "00:00:00";
  el<HTMLElement>("#exit").textContent = "not measured";
  el<HTMLElement>("#tunnel-popup-down").textContent = "0 B";
  el<HTMLElement>("#tunnel-popup-up").textContent = "0 B";
  el<HTMLElement>("#tunnel-popup-down-rate").textContent = "0 B/s";
  el<HTMLElement>("#tunnel-popup-up-rate").textContent = "0 B/s";
}

function renderState(state: TunnelState): void {
  const wasConnected = phase === "connected";
  phase = state.phase;
  scanning = false;
  paintState(state.detail);

  // The counters describe the live tunnel. Once it stops, keeping the last session's
  // numbers on screen reads as if traffic were still moving, so put the readout back.
  if (!["starting", "connected", "stopping"].includes(phase)) {
    resetReadout();
  }

  // The popup belongs to the moment the tunnel starts carrying traffic, not to every
  // later update. Leaving "connected" closes it, so a stop from anywhere cannot leave it
  // sitting over an idle screen.
  if (phase === "connected" && !wasConnected) {
    showTunnelPopup();
  } else if (phase !== "connected") {
    hideTunnelPopup();
  }

  const running = !["stopped", "error"].includes(phase);
  el<HTMLButtonElement>("#start").disabled = running || autoRunning;
  el<HTMLButtonElement>("#stop").disabled = !running;
  el<HTMLButtonElement>("#check").disabled = !["starting", "connected"].includes(phase);
  paintTun();
  paintAutoControls();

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

  el<HTMLSelectElement>("#routing-mode").addEventListener("change", () => {
    const pick = el<HTMLSelectElement>("#routing-mode").value;
    routing.mode = pick === "only" || pick === "except" ? pick : "all";
    if (routing.mode === "all") routingPickerOpen = false;
    persistRouting();
    updateRoutingSummary();
    if (routing.mode !== "all" && routingPickerOpen) {
      renderRoutingPicker();
      void loadInstalledApps();
    }
  });
  el<HTMLButtonElement>("#routing-pick").addEventListener("click", toggleRoutingPicker);
  el<HTMLButtonElement>("#routing-clear").addEventListener("click", clearRoutingSelection);
  el<HTMLButtonElement>("#routing-copy-proxy").addEventListener("click", () => {
    void copyRoutingProxy();
  });
  el<HTMLInputElement>("#routing-search").addEventListener("input", () => {
    appsFilter = el<HTMLInputElement>("#routing-search").value;
    renderRoutingPicker();
  });
  el<HTMLButtonElement>("#auto-check-start").addEventListener("click", () => {
    void startAutoCheck();
  });
  el<HTMLButtonElement>("#auto-check-stop").addEventListener("click", () => {
    void stopAutoCheck();
  });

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
  if (routing.mode === "only" && routing.packages.length === 0) {
    note("Choose at least one app when only selected apps should use the tunnel.", "error");
    routingPickerOpen = true;
    updateRoutingSummary();
    paintRouting();
    void loadInstalledApps();
    (document.getElementById("routing-search") as HTMLInputElement | null)?.focus();
    return;
  }
  const button = el<HTMLButtonElement>("#start");
  button.disabled = true;
  try {
    const payload: Record<string, unknown> = {
      settings: values,
      binaryPath: binaryPath || null,
      routing: { mode: routing.mode, packages: routing.packages },
    };
    await invoke("start_tunnel", payload);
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
    listen<CheckResult>("auto-check", (event) => applyAutoCheckEvent(event.payload)),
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
  loadRouting();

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
