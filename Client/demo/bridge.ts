// A stand-in for the Tauri bridge, so the real interface can be rendered and clicked in a
// browser for review. It is not shipped: the demo build alone maps the bridge to this file.
import schema from "../schema.json";

type Args = Record<string, unknown>;

const log: string[] = [
  "info  aether 2.5.0 (masque)",
  "info  scan mode=balanced family=v4",
  "info  hunting for a gateway",
  "+ peer 162.159.192.7:2408 rtt 21ms",
  "info  registering device",
  "info  masque tunnel up",
  "info  data plane validated in 1180ms",
  "info  socks5 listening on 127.0.0.1:1819",
  "info  stats up=0 down=0",
];

let phase = "stopped";
let tunOn = false;
// Tauri hands a listener an event envelope, not a bare payload. The stand-in must do the same.
type Handler = (event: { payload: unknown }) => void;

let onLog: Handler | null = null;
let onStats: Handler | null = null;
let onState: Handler | null = null;

const emit = (handler: Handler | null, payload: unknown) => handler?.({ payload });

const bytes = (value: number) => {
  if (value < 1024) return `${value} B`;
  if (value < 1024 ** 2) return `${(value / 1024).toFixed(1)} KiB`;
  return `${(value / 1024 ** 2).toFixed(1)} MiB`;
};

export async function invoke(command: string, args: Args = {}): Promise<unknown> {
  switch (command) {
    case "field_schema":
      return schema;
    case "tunnel_status":
      return { phase, detail: "Nothing is proxied yet.", since: Date.now() };
    case "binary_status":
      return {
        found: true,
        path: "/Users/you/Library/Application Support/Aether - Client/bin/aether",
        version: "aether 2.5.0",
        source: "downloaded",
        note: null,
      };
    case "preview_command": {
      const settings = (args.settings ?? {}) as Record<string, string>;
      const env = Object.entries(settings)
        .filter(([, value]) => value !== "")
        .map(([key, value]) => `# ${key} = ${value}`);
      return {
        program: "/Users/you/Library/Application Support/Aether - Client/bin/aether",
        env: [
          "AETHER_SOCKS=127.0.0.1:1819",
          "AETHER_PROTOCOL=masque",
          "AETHER_MASQUE_HTTP2=0",
          "AETHER_SCAN=balanced",
          "AETHER_STATS=1",
          "AETHER_STATS_SECS=2",
          ...(env.length ? ["# 4 more at engine defaults"] : []),
        ],
        cwd: "/Users/you/Library/Application Support/Aether - Client",
        error: null,
      };
    }
    case "start_tunnel":
      phase = "starting";
      emit(onState, { phase, detail: "Scanning for a gateway.", since: Date.now() });
      window.setTimeout(() => {
        for (const line of log) {
          emit(onLog, { stream: line.startsWith("+") ? "system" : "stdout", line, ts: Date.now() });
        }
        phase = "connected";
        emit(onState, {
          phase,
          detail: "Proxying through 162.159.192.7, exit DE.",
          since: Date.now(),
        });
        emit(onStats, {
          up: "184 KiB",
          down: "2.4 MiB",
          uptime: "00:01:42",
          uptimeSecs: 102,
          upBytes: 188_416,
          downBytes: 2_516_582,
        });
      }, 900);
      return undefined;
    case "stop_tunnel":
      phase = "stopped";
      emit(onState, { phase, detail: "Nothing is proxied yet.", since: Date.now() });
      return undefined;
    case "tun_status":
      return {
        supported: true,
        installed: true,
        active: tunOn,
        detail: tunOn
          ? "Every app uses the tunnel. Local networks stay direct."
          : "Off. Apps use the tunnel only when you point them at the proxy.",
        version: "sing-box version 1.14.9",
      };
    case "start_system_route":
      tunOn = true;
      return {
        supported: true,
        installed: true,
        active: true,
        detail: "Every app uses the tunnel. Local networks stay direct.",
        version: "sing-box version 1.14.9",
      };
    case "stop_system_route":
      tunOn = false;
      return {
        supported: true,
        installed: true,
        active: false,
        detail: "Off. Apps use the tunnel only when you point them at the proxy.",
        version: "sing-box version 1.14.9",
      };
    case "test_proxy":
      return {
        ok: true,
        warp: "on",
        loc: "DE",
        ip: "2a09:bac5:0:0::1",
        colo: "FRA",
        elapsedMs: 214,
        detail: "A request left through the proxy and returned.",
      };
    case "download_binary":
      return { found: true, path: "", version: "aether 2.5.0", source: "downloaded", note: null };
    case "open_data_dir":
    case "open_project":
    case "register_identities":
      return undefined;
    default:
      return undefined;
  }
}

export async function listen(
  event: string,
  handler: Handler,
): Promise<() => void> {
  if (event === "tunnel-log") onLog = handler;
  if (event === "tunnel-stats") onStats = handler;
  if (event === "tunnel-state") onState = handler;
  return () => {};
}

export const helper = {
  bytes,
  push(line: string): void {
    emit(onLog, { stream: "stdout", line, ts: Date.now() });
  },
};
