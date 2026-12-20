import { readFileSync } from "node:fs";
import { resolve } from "node:path";

import { beforeEach, describe, expect, test, vi } from "vitest";

const root = resolve(__dirname, "..");

/** jsdom's user agent reports neither desktop nor phone; tests override it per case. */
const baseUserAgent = navigator.userAgent;

const ANDROID_USER_AGENT =
  "Mozilla/5.0 (Linux; Android 15; Pixel 9) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Mobile Safari/537.36";

function pretendUserAgent(value: string): void {
  Object.defineProperty(navigator, "userAgent", { value, configurable: true });
}

interface Field {
  id: string;
  group: string;
  kind: string;
  label: string;
  options: string[];
}

const schema: { groups: { id: string; title: string }[]; fields: Field[] } = JSON.parse(
  readFileSync(resolve(root, "schema.json"), "utf8"),
);

const invoked: { command: string; args: unknown }[] = [];
const listeners = new Map<string, (event: { payload: unknown }) => void>();
// The backend takes system routing down with the tunnel, so the mock has to as well.
const tunState = { on: false };
// A Quick Settings request waits in the backend until the interface takes it once.
let nextQuickAction: string | null = null;
// The platform clipboard is available on a real device; the demo host has none.
let clipboardReady = false;
// Android's PackageManager list returned for the per-app routing picker.
let installedApps: { package: string; label: string }[] = [];
// The automatic network check can be resolved by hand so progress events are observable.
let autoCheckDeferred: {
  resolve: (value: unknown) => void;
  reject: (reason: unknown) => void;
} | null = null;
let autoCheckImmediate: unknown = {
  cancelled: false,
  results: [],
  workingCommands: [],
  summary: "No method tested.",
  elapsedMs: 0,
};

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(async (command: string, args?: unknown) => {
    invoked.push({ command, args });
    switch (command) {
      case "field_schema":
        return schema;
      case "tunnel_status":
        return { phase: "stopped", detail: "Nothing is proxied yet.", since: 0 };
      case "tun_status":
        return {
          supported: true,
          installed: tunState.on,
          active: tunState.on,
          detail: tunState.on
            ? "Every app uses the tunnel."
            : "Off. Turning this on installs the bridge once, then asks for your password.",
          version: tunState.on ? "sing-box version 1.14.9" : null,
        };
      case "start_system_route":
        tunState.on = true;
        return {
          supported: true,
          installed: true,
          active: true,
          detail: "Every app uses the tunnel.",
          version: "sing-box version 1.14.9",
        };
      case "stop_system_route":
        tunState.on = false;
        return {
          supported: true,
          installed: true,
          active: false,
          detail: "Off.",
          version: "sing-box version 1.14.9",
        };
      case "binary_status":
        return {
          found: true,
          path: "/tmp/aether",
          version: "2.5.0",
          source: "downloaded",
          note: null,
        };
      case "download_binary":
        return {
          found: true,
          path: "/tmp/aether",
          version: "2.5.0",
          source: "downloaded",
          note: null,
        };
      case "preview_command":
        return {
          program: "/tmp/aether",
          env: ["AETHER_SOCKS=127.0.0.1:1819", "AETHER_PROTOCOL=masque"],
          cwd: "/tmp",
          error: null,
        };
      case "apply_command": {
        const line = (args as { line?: string }).line ?? "";
        if (line.includes("--help")) {
          return {
            values: {},
            changed: [],
            message: "Paste the flags after `aether`.",
          };
        }
        if (line.includes("--turbo")) {
          return {
            // A real command answers with the whole configuration: the defaults with the
            // named flags laid over them. The mock keeps that shape so a test can prove an
            // option the command does not name goes back to its default.
            values: { scan: "turbo", ip: "v4", psiphon: "off", team: "" },
            changed: ["scan"],
            message: null,
          };
        }
        throw "The engine has no option '--bad'.";
      }
      case "copy_text": {
        if (!clipboardReady) throw "The clipboard is not available.";
        return null;
      }
      case "take_quick_action": {
        const action = nextQuickAction;
        nextQuickAction = null;
        return action;
      }
      case "installed_apps":
        return installedApps;
      case "auto_check_methods":
        if (autoCheckDeferred) {
          return new Promise((resolve, reject) => {
            autoCheckDeferred!.resolve = resolve;
            autoCheckDeferred!.reject = reject;
          });
        }
        return autoCheckImmediate;
      case "cancel_auto_check":
        return null;
      default:
        return undefined;
    }
  }),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (name: string, handler: (event: { payload: unknown }) => void) => {
    listeners.set(name, handler);
    return () => {};
  }),
}));

function loadDocument(): void {
  const html = readFileSync(resolve(root, "index.html"), "utf8");
  const body = html.match(/<body>([\s\S]*)<\/body>/)?.[1] ?? "";
  document.body.innerHTML = body.replace(/<script[\s\S]*?<\/script>/g, "");
}

async function boot(): Promise<void> {
  await import("../src/main.ts");
  await vi.waitFor(() => {
    expect(document.querySelectorAll(".rail-link").length).toBeGreaterThan(0);
  });
  await vi.waitFor(() => {
    expect(document.querySelectorAll(".field").length).toBeGreaterThan(0);
  });
}

describe("the interface", () => {
  beforeEach(() => {
    invoked.length = 0;
    listeners.clear();
    tunState.on = false;
    nextQuickAction = null;
    clipboardReady = false;
    installedApps = [];
    autoCheckDeferred = null;
    autoCheckImmediate = {
      cancelled: false,
      results: [],
      workingCommands: [],
      summary: "No method tested.",
      elapsedMs: 0,
    };
    localStorage.clear();
    document.documentElement.removeAttribute("data-theme");
    document.body.innerHTML = "";
    window.matchMedia = ((query: string) => ({
      matches: false,
      media: query,
      onchange: null,
      addListener: () => {},
      removeListener: () => {},
      addEventListener: () => {},
      removeEventListener: () => {},
      dispatchEvent: () => false,
    })) as unknown as typeof window.matchMedia;
    vi.resetModules();
    loadDocument();
  });

  test("renders every option on the real registry", async () => {
    await boot();
    const rendered = new Set(
      [...document.querySelectorAll<HTMLElement>(".field [id^='f-']")].map((node) =>
        node.id.replace(/^f-/, ""),
      ),
    );
    const expected = schema.fields.filter((field) => field.id !== "register");
    expect(rendered.size).toBe(expected.length);
    for (const field of expected) {
      expect(rendered.has(field.id), `${field.id} is missing a control`).toBe(true);
    }
  });

  test("gives every group a reachable section", async () => {
    await boot();
    for (const group of schema.groups) {
      const link = document.querySelector(`.rail-link[href="#view-${group.id}"]`);
      expect(link, `${group.id} has no rail link`).not.toBeNull();
      expect(document.getElementById(`view-${group.id}`)).not.toBeNull();
    }
  });

  test("switches sections without leaving the page", async () => {
    await boot();
    const link = document.querySelector<HTMLAnchorElement>(
      `.rail-link[href="#view-tls"]`,
    )!;
    link.click();
    expect(document.getElementById("view-tls")?.hidden).toBe(false);
    expect(document.getElementById("view-run")?.hidden).toBe(true);
    expect(link.getAttribute("aria-current")).toBe("true");
    expect(location.hash).toBe("#view-tls");
  });

  test("keeps tuning options behind one disclosure and opens it", async () => {
    await boot();
    const section = document.getElementById("view-tls")!;
    const details = section.querySelector("details.more")!;
    const summary = details.querySelector("summary")!;
    expect(details.open).toBe(false);
    expect(summary.textContent).toMatch(/^Show \d+ more options?$/);
    (summary as HTMLElement).click();
    expect(details.open).toBe(true);
    expect(details.querySelectorAll("input, select").length).toBeGreaterThan(0);
  });

  test("a change is kept for the next start", async () => {
    await boot();
    const select = document.getElementById("f-scan") as HTMLSelectElement;
    select.value = "ironclad";
    select.dispatchEvent(new Event("change"));
    const stored = JSON.parse(localStorage.getItem("aetherclient.settings.v1") ?? "{}");
    expect(stored.scan).toBe("ironclad");
  });

  test("a toggle flips its word and its value", async () => {
    await boot();
    const box = document.getElementById("f-fragment") as HTMLInputElement;
    const word = box.parentElement?.querySelector(".switch-word");
    expect(box.checked).toBe(false);
    expect(word?.textContent).toBe("Off");
    box.checked = true;
    box.dispatchEvent(new Event("change"));
    expect(word?.textContent).toBe("On");
    const stored = JSON.parse(localStorage.getItem("aetherclient.settings.v1") ?? "{}");
    expect(stored.fragment).toBe("1");
  });

  test("a service token is never written to storage", async () => {
    await boot();
    const input = document.getElementById("f-access_secret") as HTMLInputElement;
    input.value = "shh-1";
    input.dispatchEvent(new Event("input"));
    const stored = localStorage.getItem("aetherclient.settings.v1") ?? "";
    expect(stored).not.toContain("shh-1");
    expect(stored).not.toContain("access_secret");
  });

  test("start passes the settings to the engine command", async () => {
    await boot();
    document.getElementById("start")!.click();
    await vi.waitFor(() => {
      expect(invoked.some((call) => call.command === "start_tunnel")).toBe(true);
    });
    const call = invoked.find((entry) => entry.command === "start_tunnel")!;
    const settings = (call.args as { settings: Record<string, string> }).settings;
    expect(settings.protocol).toBe("masque");
    expect(settings.bind).toBe("127.0.0.1:1819");
  });

  test("a connect request left by the Quick Settings tile starts the tunnel", async () => {
    nextQuickAction = "connect";
    await boot();
    await vi.waitFor(() => {
      expect(invoked.some((call) => call.command === "start_tunnel")).toBe(true);
    });
    // Taking it is one-shot: a later focus must not start a second tunnel.
    const starts = invoked.filter((call) => call.command === "start_tunnel").length;
    expect(starts).toBe(1);
  });

  test("a quick-action event is consumed once and stops a live tunnel", async () => {
    await boot();
    listeners.get("tunnel-state")!({
      payload: { phase: "connected", detail: "The proxy is live.", since: 1 },
    });
    nextQuickAction = "disconnect";
    listeners.get("quick-action")!({ payload: { action: "disconnect" } });
    await vi.waitFor(() => {
      expect(invoked.some((call) => call.command === "stop_tunnel")).toBe(true);
    });
    nextQuickAction = null;
    listeners.get("quick-action")!({ payload: { action: "disconnect" } });
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(invoked.filter((call) => call.command === "stop_tunnel").length).toBe(1);
  });

  test("the theme control really changes the theme", async () => {
    await boot();
    const button = document.getElementById("theme") as HTMLButtonElement;
    const first = document.documentElement.dataset.theme;
    button.click();
    const second = document.documentElement.dataset.theme;
    expect(second).not.toBe(first);
    expect(["light", "dark"]).toContain(second);
  });

  test("the proxy readout follows the bind field", async () => {
    await boot();
    const input = document.getElementById("f-bind") as HTMLInputElement;
    input.value = "127.0.0.1:1900";
    input.dispatchEvent(new Event("input"));
    expect(document.getElementById("proxy")!.textContent).toBe("127.0.0.1:1900");
  });

  test("system routing reports the bridge and waits for a live tunnel", async () => {
    await boot();
    const box = document.getElementById("tun") as HTMLInputElement;
    expect(invoked.some((call) => call.command === "tun_status")).toBe(true);
    expect(document.getElementById("tun-state")!.textContent).toBe("bridge not installed");
    expect(box.disabled).toBe(true);
    expect(document.getElementById("tun-word")!.textContent).toBe("Off");

    listeners.get("tunnel-state")!({
      payload: { phase: "connected", detail: "The proxy is live.", since: 1 },
    });
    expect(box.disabled).toBe(false);
  });

  test("the system switch asks the backend with the same settings", async () => {
    await boot();
    listeners.get("tunnel-state")!({
      payload: { phase: "connected", detail: "The proxy is live.", since: 1 },
    });
    const box = document.getElementById("tun") as HTMLInputElement;
    box.checked = true;
    box.dispatchEvent(new Event("change"));

    await vi.waitFor(() => {
      expect(invoked.some((call) => call.command === "start_system_route")).toBe(true);
    });
    const call = invoked.find((entry) => entry.command === "start_system_route")!;
    const args = call.args as {
      settings: Record<string, string>;
      binaryPath: string | null;
      routing: { mode: string; packages: string[] };
    };
    expect(args.settings.bind).toBe("127.0.0.1:1819");
    expect(args.binaryPath).toBeNull();
    expect(args.routing).toEqual({ mode: "all", packages: [] });
    await vi.waitFor(() => {
      expect(box.checked).toBe(true);
      expect(document.getElementById("tun-word")!.textContent).toBe("On");
    });
  });

  test("stopping the tunnel takes system traffic down with it", async () => {
    await boot();
    listeners.get("tunnel-state")!({
      payload: { phase: "connected", detail: "The proxy is live.", since: 1 },
    });
    const box = document.getElementById("tun") as HTMLInputElement;
    box.checked = true;
    box.dispatchEvent(new Event("change"));
    await vi.waitFor(() => {
      expect(box.checked).toBe(true);
      expect(document.getElementById("tun-word")!.textContent).toBe("On");
    });

    // The engine exits, so the backend writes the stop file and the bridge restores the routes.
    tunState.on = false;
    listeners.get("tunnel-state")!({
      payload: { phase: "stopped", detail: "Stopped.", since: 2 },
    });
    const note = document.getElementById("tun-note") as HTMLParagraphElement;
    expect(note.hidden).toBe(false);
    expect(note.textContent).toBe("Turning system traffic off with the tunnel.");

    await vi.waitFor(
      () => {
        expect(box.checked).toBe(false);
        expect(document.getElementById("tun-word")!.textContent).toBe("Off");
        expect(note.hidden).toBe(true);
      },
      { timeout: 4000 },
    );
  });

  test("the empty log notice returns after clearing", async () => {
    await boot();
    const empty = document.getElementById("log-empty")!;
    expect(document.querySelectorAll(".console-line").length).toBeGreaterThan(0);
    expect(empty.hidden).toBe(true);
    document.getElementById("clear-log")!.click();
    expect(document.querySelectorAll(".console-line").length).toBe(0);
    expect(empty.hidden).toBe(false);
    expect(empty.textContent).toMatch(/No activity yet/);
  });

  test("a pasted command fills the same controls the form uses", async () => {
    await boot();

    // A setting the command does not name is present before the paste and must return to
    // its default, or a previous `--psiphon-only` would survive `--masque`.
    const team = document.getElementById("f-team") as HTMLInputElement;
    team.value = "acme";
    team.dispatchEvent(new Event("input"));
    const psiphon = document.getElementById("f-psiphon") as HTMLSelectElement;
    psiphon.value = "only";
    psiphon.dispatchEvent(new Event("change"));

    const input = document.getElementById("command") as HTMLInputElement;
    input.value = "aether --masque --turbo -4";
    document.getElementById("command-apply")!.click();

    await vi.waitFor(() => {
      expect((document.getElementById("f-scan") as HTMLSelectElement).value).toBe("turbo");
    });
    expect((document.getElementById("f-ip") as HTMLSelectElement).value).toBe("v4");
    expect(team.value).toBe("");
    expect(psiphon.value).toBe("off");
    expect(input.value).toBe("");

    const note = document.getElementById("command-note") as HTMLParagraphElement;
    expect(note.hidden).toBe(false);
    expect(note.textContent).toContain("Applied");

    const stored = JSON.parse(localStorage.getItem("aetherclient.settings.v1") ?? "{}");
    expect(stored.scan).toBe("turbo");
    expect(stored.team).toBeUndefined();
    expect(stored.psiphon).toBeUndefined();
    expect(document.getElementById("log")!.textContent).toContain(
      "Command applied: aether --masque --turbo -4",
    );
  });

  test("a command that only reports leaves the form alone", async () => {
    await boot();
    const input = document.getElementById("command") as HTMLInputElement;
    input.value = "aether --help";
    document.getElementById("command-apply")!.click();

    await vi.waitFor(() => {
      const note = document.getElementById("command-note") as HTMLParagraphElement;
      expect(note.hidden).toBe(false);
      expect(note.textContent).toContain("Paste the flags");
    });
    expect((document.getElementById("f-scan") as HTMLSelectElement).value).toBe("balanced");
  });

  test("a command the engine refuses is reported in place", async () => {
    await boot();
    const input = document.getElementById("command") as HTMLInputElement;
    input.value = "aether --bad";
    document.getElementById("command-apply")!.click();

    await vi.waitFor(() => {
      const note = document.getElementById("command-note") as HTMLParagraphElement;
      expect(note.dataset.tone).toBe("error");
      expect(note.textContent).toContain("--bad");
    });
  });

  test("opening the command line marks the body so the run view can scroll", async () => {
    await boot();
    const block = document.querySelector("details.command-block") as HTMLDetailsElement;
    expect(block.open).toBe(false);
    expect(document.body.classList.contains("command-open")).toBe(false);

    block.open = true;
    block.dispatchEvent(new Event("toggle"));
    expect(document.body.classList.contains("command-open")).toBe(true);

    block.open = false;
    block.dispatchEvent(new Event("toggle"));
    expect(document.body.classList.contains("command-open")).toBe(false);
  });

  test("the activity log copies as plain text", async () => {
    const written: string[] = [];
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: {
        writeText: async (text: string) => {
          written.push(text);
        },
      },
    });

    await boot();
    document.getElementById("copy-log")!.click();
    await vi.waitFor(() => expect(written.length).toBe(1));
    expect(written[0]).toContain("Aether - Client is ready.");

    document.getElementById("clear-log")!.click();
    document.getElementById("copy-log")!.click();
    await vi.waitFor(() => {
      expect(document.getElementById("toast")!.textContent).toContain("empty");
    });
    expect(written.length).toBe(1);
  });

  test("the platform clipboard is the copy path where it exists", async () => {
    clipboardReady = true;
    const written: string[] = [];
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: {
        writeText: async (text: string) => {
          written.push(text);
        },
      },
    });

    await boot();
    document.getElementById("copy-log")!.click();

    await vi.waitFor(() => {
      expect(document.getElementById("toast")!.textContent).toContain("Copied");
    });
    const call = invoked.find((entry) => entry.command === "copy_text")!;
    expect((call.args as { text: string }).text).toContain("Aether - Client is ready.");
    expect(written).toEqual([]);
  });

  test("the readout shows totals and the live rate beside them", async () => {
    await boot();
    listeners.get("tunnel-stats")!({
      payload: {
        up: "2.0 KiB",
        down: "1.0 MiB",
        uptime: "00:00:10",
        uptimeSecs: 10,
        upBytes: 2048,
        downBytes: 1048576,
        upRate: 512,
        downRate: 2048,
      },
    });
    expect(document.getElementById("down")!.textContent).toBe("1.0 MiB");
    expect(document.getElementById("down-rate")!.textContent).toBe("2.0 KiB/s");
    expect(document.getElementById("up-rate")!.textContent).toBe("512 B/s");
    expect(document.getElementById("uptime")!.textContent).toBe("00:00:10");
  });

  test("counter lines fold into one activity row", async () => {
    await boot();
    const log = document.getElementById("log")!;
    const send = (line: string) =>
      listeners.get("tunnel-log")!({
        payload: { stream: "stderr", line, ts: Date.now() },
      });
    send("[=] up 70 B down 1.1 KiB uptime 00:00:01");
    send("[=] up 80 B down 1.2 KiB uptime 00:00:02");
    const rows = log.querySelectorAll<HTMLElement>('[data-stream="stats"]');
    expect(rows.length).toBe(1);
    expect(rows[0].textContent).toContain("up 80 B down 1.2 KiB");
  });

  test("engine actions report on the engine screen", async () => {
    await boot();
    document.querySelector<HTMLAnchorElement>('.rail-link[href="#view-engine"]')!.click();
    document.getElementById("download")!.click();
    await vi.waitFor(() => {
      const note = document.getElementById("engine-note") as HTMLParagraphElement;
      expect(note.hidden).toBe(false);
      expect(note.textContent).toContain("Installed Aether 2.5.0");
    });
    expect(document.getElementById("engine-version")!.textContent).toBe("2.5.0");
    expect(document.getElementById("engine-source")!.textContent).toBe("downloaded");
  });

  test("endpoint discovery reads as connecting, not connected", async () => {
    await boot();
    listeners.get("tunnel-state")!({
      payload: { phase: "starting", detail: "Discovering a route…", since: 1 },
    });
    expect(document.getElementById("state-word")!.textContent).toBe("Connecting");

    listeners.get("tunnel-log")!({
      payload: { stream: "stderr", line: "[*] hunting for a gateway", ts: Date.now() },
    });
    expect(document.getElementById("state-word")!.textContent).toBe("Connecting");

    listeners.get("tunnel-state")!({
      payload: { phase: "connected", detail: "The proxy is live.", since: 2 },
    });
    expect(document.getElementById("state-word")!.textContent).toBe("Connected");
  });

  test("the connected popup says how traffic is actually carried", async () => {
    await boot();
    const connected = () =>
      listeners.get("tunnel-state")!({
        payload: {
          phase: "connected",
          detail: "The SOCKS5 proxy is live on 127.0.0.1:1819.",
          since: 1,
        },
      });

    connected();
    expect(document.getElementById("tunnel-popup")!.hidden).toBe(false);
    expect(document.getElementById("tunnel-popup-detail")!.textContent).toBe(
      "The local SOCKS5 proxy is live on 127.0.0.1:1819.",
    );

    // Once System traffic turns on, the tunnel really does carry every app.
    const box = document.getElementById("tun") as HTMLInputElement;
    box.checked = true;
    box.dispatchEvent(new Event("change"));
    await vi.waitFor(() => expect(box.checked).toBe(true));
    listeners.get("tunnel-state")!({
      payload: { phase: "stopped", detail: "Stopped.", since: 2 },
    });
    connected();
    expect(document.getElementById("tunnel-popup-detail")!.textContent).toBe(
      "Every app on this device is going through the tunnel.",
    );
  });

  test("the Android build hides what only a desktop can do", async () => {
    pretendUserAgent(ANDROID_USER_AGENT);
    try {
      await boot();
      expect(document.body.classList.contains("android")).toBe(true);
      // Tunnel, the option groups and the Android-only method check; there is no separate
      // engine to fetch on a phone.
      expect(document.querySelectorAll(".rail-link").length).toBe(schema.groups.length + 2);
      expect(document.querySelector('.rail-link[href="#view-engine"]')).toBeNull();
      expect(document.getElementById("view-engine")!.hidden).toBe(true);
      const tun = document.getElementById("h-tun")!.closest("section") as HTMLElement;
      expect(tun.hidden).toBe(true);
      // The proxy address has no meaning when the VPN carries every app.
      expect(document.getElementById("proxy")!.textContent).toBe("All apps");
      expect((document.getElementById("copy") as HTMLButtonElement).hidden).toBe(true);
      // Auto check sits right after Connections, and the per-app block is available.
      const links = [...document.querySelectorAll<HTMLAnchorElement>(".rail-link")].map(
        (link) => link.getAttribute("href"),
      );
      expect(links.indexOf("#view-autocheck")).toBe(links.indexOf("#view-connect") + 1);
      expect(document.getElementById("routing-block")!.hidden).toBe(false);
      listeners.get("tunnel-state")!({
        payload: { phase: "connected", detail: "The VPN is live.", since: 1 },
      });
      expect(document.getElementById("tunnel-popup-detail")!.textContent).toBe(
        "Every app on this device is going through the tunnel.",
      );
    } finally {
      pretendUserAgent(baseUserAgent);
    }
  });

  test("desktop keeps per-app routing and auto check alongside the engine view", async () => {
    history.replaceState(null, "", "#view-autocheck");
    try {
      await boot();
      expect(document.getElementById("routing-block")!.hidden).toBe(false);
      expect(document.getElementById("routing-intro")!.textContent).toContain("System traffic");
      const links = [...document.querySelectorAll<HTMLAnchorElement>(".rail-link")].map(
        (link) => link.getAttribute("href"),
      );
      expect(links).toContain("#view-engine");
      expect(links).toContain("#view-autocheck");
      expect(links.indexOf("#view-autocheck")).toBe(links.indexOf("#view-connect") + 1);
      expect(document.getElementById("view-autocheck")!.hidden).toBe(false);
    } finally {
      history.replaceState(null, "", location.pathname + location.search);
    }
  });

  test("desktop routing accepts process names and reaches both the tunnel and system route", async () => {
    localStorage.setItem(
      "aetherclient.routing.v1",
      JSON.stringify({
        mode: "only",
        packages: ["Google Chrome", "aether-client", "../bad", "bad/name"],
      }),
    );
    installedApps = [
      { package: "Google Chrome", label: "Google Chrome" },
      { package: "firefox", label: "Firefox" },
    ];
    await boot();
    const mode = document.getElementById("routing-mode") as HTMLSelectElement;
    expect(mode.value).toBe("only");
    expect(document.getElementById("routing-count")!.textContent).toBe("2 selected");
    // The proxy readout stays the bound SOCKS5 address on desktop.
    expect(document.getElementById("proxy")!.textContent).toBe("127.0.0.1:1819");

    document.getElementById("routing-pick")!.click();
    await vi.waitFor(() => {
      expect(document.querySelectorAll("#app-list .app-row").length).toBe(2);
    });
    const boxes = [
      ...document.querySelectorAll<HTMLInputElement>("#app-list input[type=checkbox]"),
    ];
    expect(boxes[0].checked).toBe(true);
    expect(boxes[1].checked).toBe(false);
    boxes[1].checked = true;
    boxes[1].dispatchEvent(new Event("change"));
    expect(document.getElementById("routing-count")!.textContent).toBe("3 selected");

    document.getElementById("start")!.click();
    await vi.waitFor(() => {
      expect(invoked.some((call) => call.command === "start_tunnel")).toBe(true);
    });
    const startCall = invoked.find((entry) => entry.command === "start_tunnel")!;
    expect((startCall.args as { routing: unknown }).routing).toEqual({
      mode: "only",
      packages: ["Google Chrome", "aether-client", "firefox"],
    });

    listeners.get("tunnel-state")!({
      payload: { phase: "connected", detail: "The proxy is live.", since: 1 },
    });
    const box = document.getElementById("tun") as HTMLInputElement;
    box.checked = true;
    box.dispatchEvent(new Event("change"));
    await vi.waitFor(() => {
      expect(invoked.some((call) => call.command === "start_system_route")).toBe(true);
    });
    const routeCall = invoked.find((entry) => entry.command === "start_system_route")!;
    expect((routeCall.args as { routing: unknown }).routing).toEqual({
      mode: "only",
      packages: ["Google Chrome", "aether-client", "firefox"],
    });
  });

  test("desktop auto check sends the custom engine path and refuses while system traffic is on", async () => {
    localStorage.setItem("aetherclient.binary", "/custom/aether");
    autoCheckDeferred = { resolve: () => {}, reject: () => {} };
    await boot();
    document.querySelector<HTMLAnchorElement>('.rail-link[href="#view-autocheck"]')!.click();
    expect(document.getElementById("view-autocheck")!.hidden).toBe(false);

    listeners.get("tunnel-state")!({
      payload: { phase: "connected", detail: "The proxy is live.", since: 1 },
    });
    const tunBox = document.getElementById("tun") as HTMLInputElement;
    tunBox.checked = true;
    tunBox.dispatchEvent(new Event("change"));
    await vi.waitFor(() => expect(tunState.on).toBe(true));

    // While the route still points at the tunnel, the check stays disabled.
    listeners.get("tunnel-state")!({
      payload: { phase: "stopped", detail: "Stopped.", since: 2 },
    });
    const startButton = document.getElementById("auto-check-start") as HTMLButtonElement;
    expect(startButton.disabled).toBe(true);

    tunState.on = false;
    await vi.waitFor(() => expect(startButton.disabled).toBe(false), { timeout: 4000 });
    startButton.click();
    await vi.waitFor(() => {
      expect(invoked.some((call) => call.command === "auto_check_methods")).toBe(true);
    });
    const call = invoked.find((entry) => entry.command === "auto_check_methods")!;
    expect((call.args as { binaryPath: string | null }).binaryPath).toBe("/custom/aether");
  });

  test("Android requires apps for selected-only routing and sends the choice with Start", async () => {
    pretendUserAgent(ANDROID_USER_AGENT);
    installedApps = [
      { package: "com.example.browser", label: "Browser" },
      { package: "org.example.chat", label: "Chat" },
    ];
    try {
      await boot();
      const mode = document.getElementById("routing-mode") as HTMLSelectElement;
      const pick = document.getElementById("routing-pick") as HTMLButtonElement;
      const picker = document.getElementById("routing-picker") as HTMLElement;
      const appsRow = document.getElementById("routing-apps-row") as HTMLElement;
      expect(mode.value).toBe("all");
      expect(appsRow.hidden).toBe(true);
      expect(picker.hidden).toBe(true);

      mode.value = "only";
      mode.dispatchEvent(new Event("change"));
      expect(appsRow.hidden).toBe(false);
      expect(picker.hidden).toBe(true);

      // With no app picked, starting explains what is missing and opens the picker.
      document.getElementById("start")!.click();
      expect(invoked.some((call) => call.command === "start_tunnel")).toBe(false);
      expect(document.getElementById("action-note")!.textContent).toContain("at least one app");
      expect(picker.hidden).toBe(false);
      expect((document.getElementById("routing-note") as HTMLElement).textContent).toContain(
        "Loading",
      );

      await vi.waitFor(() => {
        expect(document.querySelectorAll("#app-list .app-row").length).toBe(2);
      });
      const checkboxes = [
        ...document.querySelectorAll<HTMLInputElement>("#app-list input[type=checkbox]"),
      ];
      expect(checkboxes[0].value).toBe("com.example.browser");
      checkboxes[0].checked = true;
      checkboxes[0].dispatchEvent(new Event("change"));

      expect(document.getElementById("routing-count")!.textContent).toBe("1 selected");
      expect(document.getElementById("proxy")!.textContent).toBe("Only 1 app");
      const stored = JSON.parse(localStorage.getItem("aetherclient.routing.v1") ?? "{}");
      expect(stored).toEqual({ mode: "only", packages: ["com.example.browser"] });

      document.getElementById("start")!.click();
      await vi.waitFor(() => {
        expect(invoked.some((call) => call.command === "start_tunnel")).toBe(true);
      });
      const call = invoked.find((entry) => entry.command === "start_tunnel")!;
      expect((call.args as { routing: unknown }).routing).toEqual({
        mode: "only",
        packages: ["com.example.browser"],
      });
    } finally {
      pretendUserAgent(baseUserAgent);
    }
  });

  test("Android keeps that routing choice after a relaunch and exposes the bypass proxy", async () => {
    pretendUserAgent(ANDROID_USER_AGENT);
    localStorage.setItem(
      "aetherclient.routing.v1",
      JSON.stringify({ mode: "except", packages: ["org.example.chat"] }),
    );
    clipboardReady = true;
    try {
      await boot();
      const mode = document.getElementById("routing-mode") as HTMLSelectElement;
      expect(mode.value).toBe("except");
      expect(document.getElementById("routing-count")!.textContent).toBe("1 selected");
      expect(document.getElementById("proxy")!.textContent).toBe("1 app bypass");
      const proxyBlock = document.getElementById("routing-proxy") as HTMLElement;
      expect(proxyBlock.hidden).toBe(false);
      expect(document.getElementById("routing-proxy-address")!.textContent).toBe(
        "127.0.0.1:1819",
      );

      // The readout follows the SOCKS5 listen port chosen in Connection.
      const bind = document.getElementById("f-bind") as HTMLInputElement;
      bind.value = "127.0.0.1:1900";
      bind.dispatchEvent(new Event("input"));
      expect(document.getElementById("routing-proxy-address")!.textContent).toBe(
        "127.0.0.1:1900",
      );
      document.getElementById("routing-copy-proxy")!.click();
      await vi.waitFor(() => {
        expect(
          invoked.some(
            (call) =>
              call.command === "copy_text" &&
              (call.args as { text?: string }).text === "127.0.0.1:1900",
          ),
        ).toBe(true);
      });

      document.getElementById("start")!.click();
      await vi.waitFor(() => {
        expect(invoked.some((call) => call.command === "start_tunnel")).toBe(true);
      });
      const call = invoked.find((entry) => entry.command === "start_tunnel")!;
      expect((call.args as { routing: unknown }).routing).toEqual({
        mode: "except",
        packages: ["org.example.chat"],
      });

      listeners.get("tunnel-state")!({
        payload: { phase: "connected", detail: "The VPN is live.", since: 1 },
      });
      expect(document.getElementById("tunnel-popup-detail")!.textContent).toContain(
        "127.0.0.1:1900",
      );
    } finally {
      pretendUserAgent(baseUserAgent);
    }
  });

  test("Android auto check streams method results and reports the working command", async () => {
    pretendUserAgent(ANDROID_USER_AGENT);
    clipboardReady = true;
    autoCheckDeferred = {
      resolve: () => {},
      reject: () => {},
    };
    try {
      await boot();
      document.querySelector<HTMLAnchorElement>('.rail-link[href="#view-autocheck"]')!.click();
      expect(document.getElementById("view-autocheck")!.hidden).toBe(false);
      const startButton = document.getElementById("auto-check-start") as HTMLButtonElement;
      const stopButton = document.getElementById("auto-check-stop") as HTMLButtonElement;
      expect(stopButton.disabled).toBe(true);
      startButton.click();

      await vi.waitFor(() => {
        expect(invoked.some((call) => call.command === "auto_check_methods")).toBe(true);
      });
      expect(startButton.disabled).toBe(true);
      expect(stopButton.disabled).toBe(false);
      const call = invoked.find((entry) => entry.command === "auto_check_methods")!;
      expect((call.args as { settings: Record<string, string> }).settings.protocol).toBe(
        "masque",
      );

      listeners.get("auto-check")!({
        payload: {
          id: "masque-h3",
          index: 0,
          total: 2,
          label: "MASQUE over HTTP/3 (QUIC)",
          protocol: "masque",
          transport: "h3",
          state: "running",
          detail: "Starting the engine and looking for a route…",
          elapsedMs: 0,
          command: "aether --masque --h3",
          loc: null,
          colo: null,
          ip: null,
        },
      });
      expect(document.querySelector(".check-row")?.getAttribute("data-state")).toBe("running");
      expect(document.querySelector(".check-row .check-badge")!.textContent).toBe("Testing");
      expect(document.getElementById("auto-check-progress-text")!.textContent).toContain(
        "MASQUE over HTTP/3",
      );

      listeners.get("auto-check")!({
        payload: {
          id: "wg",
          index: 1,
          total: 2,
          label: "WireGuard (WARP)",
          protocol: "wg",
          transport: null,
          state: "running",
          detail: "Starting the engine and looking for a route…",
          elapsedMs: 0,
          command: "aether --wg",
          loc: null,
          colo: null,
          ip: null,
        },
      });
      const runningRows = [...document.querySelectorAll(".check-row")];
      expect(runningRows.map((row) => row.getAttribute("data-state"))).toEqual([
        "running",
        "running",
      ]);
      expect(document.getElementById("auto-check-progress-text")!.textContent).toContain(
        "2 methods at once",
      );
      expect(document.getElementById("auto-check-progress-text")!.textContent).toContain(
        "MASQUE over HTTP/3",
      );

      autoCheckDeferred!.resolve({
        cancelled: false,
        results: [
          {
            id: "masque-h3",
            index: 0,
            total: 2,
            label: "MASQUE over HTTP/3 (QUIC)",
            protocol: "masque",
            transport: "h3",
            state: "ok",
            detail: "The tunnel carried a real request; WARP is on.",
            elapsedMs: 1840,
            command: "aether --masque --h3 --scan turbo",
            loc: "US",
            colo: "LAX",
            ip: "203.0.113.7",
          },
          {
            id: "wg",
            index: 1,
            total: 2,
            label: "WireGuard (WARP)",
            protocol: "wg",
            transport: null,
            state: "failed",
            detail: "Could not reach Cloudflare through the proxy.",
            elapsedMs: 2100,
            command: "aether --wg --scan turbo",
            loc: null,
            colo: null,
            ip: null,
          },
        ],
        workingCommands: ["aether --masque --h3 --scan turbo"],
        summary: "1 of 2 methods carried a real request. Use one of the working commands below.",
        elapsedMs: 3940,
      });

      await vi.waitFor(() => {
        expect(document.getElementById("auto-result")!.hidden).toBe(false);
      });
      expect(startButton.disabled).toBe(false);
      expect(stopButton.disabled).toBe(true);
      const rows = [...document.querySelectorAll<HTMLElement>(".check-row")];
      expect(rows.map((row) => row.dataset.state)).toEqual(["ok", "failed"]);
      expect(rows[0].querySelector(".check-command")!.textContent).toBe(
        "aether --masque --h3 --scan turbo",
      );
      expect(rows[0].textContent).toContain("US");
      expect(document.getElementById("auto-check-note")!.textContent).toContain("1 of 2");
      expect(document.getElementById("auto-result-summary")!.textContent).toContain("3.9 s");
      const command = document.querySelector<HTMLElement>("#auto-result-commands .command-item");
      expect(command?.querySelector("code")!.textContent).toBe(
        "aether --masque --h3 --scan turbo",
      );

      command!.querySelector<HTMLButtonElement>("button")!.click();
      await vi.waitFor(() => {
        expect(
          invoked.some(
            (call) =>
              call.command === "copy_text" &&
              (call.args as { text?: string }).text === "aether --masque --h3 --scan turbo",
          ),
        ).toBe(true);
      });
    } finally {
      pretendUserAgent(baseUserAgent);
    }
  });

  test("Android auto check can be stopped and is unavailable while the tunnel runs", async () => {
    pretendUserAgent(ANDROID_USER_AGENT);
    autoCheckDeferred = {
      resolve: () => {},
      reject: () => {},
    };
    try {
      await boot();
      const startButton = document.getElementById("auto-check-start") as HTMLButtonElement;
      const stopButton = document.getElementById("auto-check-stop") as HTMLButtonElement;

      listeners.get("tunnel-state")!({
        payload: { phase: "connected", detail: "The VPN is live.", since: 1 },
      });
      expect(startButton.disabled).toBe(true);

      listeners.get("tunnel-state")!({
        payload: { phase: "stopped", detail: "Stopped.", since: 2 },
      });
      startButton.click();
      await vi.waitFor(() => {
        expect(invoked.some((call) => call.command === "auto_check_methods")).toBe(true);
      });
      stopButton.click();
      await vi.waitFor(() => {
        expect(invoked.some((call) => call.command === "cancel_auto_check")).toBe(true);
      });
      expect(stopButton.disabled).toBe(true);

      autoCheckDeferred!.resolve({
        cancelled: true,
        results: [],
        workingCommands: [],
        summary: "Check stopped after 0 of 6 methods; 0 worked.",
        elapsedMs: 250,
      });
      await vi.waitFor(() => {
        expect(startButton.disabled).toBe(false);
      });
      expect(document.getElementById("auto-check-note")!.textContent).toContain("Check stopped");
      expect(document.getElementById("auto-result-commands")!.textContent).toContain(
        "No method carried a real request",
      );
    } finally {
      pretendUserAgent(baseUserAgent);
    }
  });
});
