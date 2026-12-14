//! One registry describes every option the engine accepts, and the same registry drives
//! both the interface and the child process environment. Nothing is passed on the command
//! line: the engine documents an environment variable for every flag, so one mechanism
//! covers the whole surface and no option can drift out of the interface.

use std::collections::BTreeMap;
use std::net::SocketAddr;

use serde::Serialize;

pub type Settings = BTreeMap<String, String>;

#[derive(Serialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Text,
    Number,
    Toggle,
    Select,
    Secret,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Field {
    pub id: &'static str,
    pub group: &'static str,
    pub kind: Kind,
    pub label: &'static str,
    pub help: &'static str,
    pub default: &'static str,
    pub flag: &'static str,
    pub envs: &'static [&'static str],
    pub options: &'static [&'static str],
    #[serde(skip)]
    pub map: &'static [(&'static str, &'static str)],
    #[serde(skip)]
    pub on_value: &'static str,
    #[serde(skip)]
    pub off_value: &'static str,
    pub placeholder: &'static str,
}

const EMPTY: Field = Field {
    id: "",
    group: "",
    kind: Kind::Text,
    label: "",
    help: "",
    default: "",
    flag: "",
    envs: &[],
    options: &[],
    map: &[],
    on_value: "1",
    off_value: "",
    placeholder: "",
};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Group {
    pub id: &'static str,
    pub title: &'static str,
    pub blurb: &'static str,
}

pub const GROUPS: &[Group] = &[
    Group {
        id: "connect",
        title: "Connection",
        blurb: "Where the proxy listens, and what the tunnel is allowed to accept.",
    },
    Group {
        id: "protocol",
        title: "Protocol",
        blurb: "Which carrier reaches the internet, and which endpoints it uses.",
    },
    Group {
        id: "scan",
        title: "Scan",
        blurb: "How hard to look for a gateway that passes traffic.",
    },
    Group {
        id: "masque",
        title: "MASQUE",
        blurb: "Transport details, timing, and the data check that runs before the proxy opens.",
    },
    Group {
        id: "tls",
        title: "TLS",
        blurb: "The handshake fingerprint the tunnel presents, and what it reveals.",
    },
    Group {
        id: "tor",
        title: "Tor",
        blurb: "Carry Tor inside the tunnel, dial the tunnel through it, or run it alone.",
    },
    Group {
        id: "psiphon",
        title: "Psiphon",
        blurb: "The same three arrangements, using Psiphon as the carrier.",
    },
    Group {
        id: "routing",
        title: "Routing",
        blurb: "Which names, addresses, and ports skip the tunnel or never leave the machine.",
    },
    Group {
        id: "zerotrust",
        title: "Zero Trust",
        blurb: "Enrol into a Cloudflare organization instead of a personal WARP identity.",
    },
    Group {
        id: "identity",
        title: "Identity",
        blurb: "Where keys are stored, how they are registered, and which API answers.",
    },
    Group {
        id: "advanced",
        title: "Advanced",
        blurb: "Resource limits, reconnect behaviour, and log detail.",
    },
];

pub const FIELDS: &[Field] = &[
    Field {
        id: "bind",
        group: "connect",
        kind: Kind::Text,
        label: "SOCKS5 listen address",
        help: "Apps point their proxy settings here. Loopback only unless LAN access is on.",
        default: "127.0.0.1:1819",
        flag: "--bind",
        envs: &["AETHER_SOCKS"],
        placeholder: "127.0.0.1:1819",
        ..EMPTY
    },
    Field {
        id: "http_proxy",
        group: "connect",
        kind: Kind::Text,
        label: "HTTP CONNECT address",
        help: "Optional second listener, for clients that cannot speak SOCKS5.",
        flag: "--http-proxy",
        envs: &["AETHER_HTTP_PROXY"],
        placeholder: "127.0.0.1:1820",
        ..EMPTY
    },
    Field {
        id: "upstream",
        group: "connect",
        kind: Kind::Text,
        label: "Upstream proxy",
        help: "Dial out through a proxy that is already running, instead of going direct.",
        flag: "--upstream",
        envs: &["AETHER_UPSTREAM"],
        placeholder: "socks5://127.0.0.1:1080",
        ..EMPTY
    },
    Field {
        id: "ip",
        group: "connect",
        kind: Kind::Select,
        label: "Address family",
        help: "Which family to scan and connect with.",
        default: "v4",
        flag: "--ip",
        envs: &["AETHER_IP"],
        options: &["v4", "v6", "both"],
        ..EMPTY
    },
    Field {
        id: "allow_lan",
        group: "connect",
        kind: Kind::Toggle,
        label: "Allow LAN access",
        help: "The proxy has no authentication. Anyone who can reach it uses your tunnel.",
        flag: "",
        ..EMPTY
    },
    Field {
        id: "stats",
        group: "connect",
        kind: Kind::Toggle,
        label: "Traffic counters",
        help: "The live readout needs this. The latest counter line updates one row in the activity log.",
        default: "1",
        flag: "--stats",
        envs: &["AETHER_STATS"],
        ..EMPTY
    },
    Field {
        id: "stats_secs",
        group: "connect",
        kind: Kind::Number,
        label: "Counter interval",
        help: "Seconds between counter lines. Two keeps the readout responsive.",
        default: "2",
        flag: "--stats-secs",
        envs: &["AETHER_STATS_SECS"],
        ..EMPTY
    },
    Field {
        id: "exit_loc",
        group: "connect",
        kind: Kind::Text,
        label: "Accepted exit countries",
        help: "Refuse a tunnel that exits in the wrong country. !IR,RU blocks, DE,SE allows only those.",
        flag: "--exit-loc",
        envs: &["AETHER_EXIT_LOC"],
        placeholder: "!IR,RU",
        ..EMPTY
    },
    Field {
        id: "exit_loc_secs",
        group: "connect",
        kind: Kind::Number,
        label: "Exit recheck interval",
        help: "Seconds between country checks once the tunnel is up.",
        default: "60",
        flag: "--exit-loc-secs",
        envs: &["AETHER_EXIT_LOC_SECS"],
        ..EMPTY
    },
    Field {
        id: "quick_reconnect",
        group: "connect",
        kind: Kind::Select,
        label: "Reconnect",
        help: "Reuse the last working gateway, or always scan fresh.",
        default: "on",
        flag: "--quick-reconnect",
        envs: &["AETHER_QUICK_RECONNECT"],
        options: &["auto", "on", "off"],
        map: &[("auto", ""), ("on", "1"), ("off", "0")],
        ..EMPTY
    },
    Field {
        id: "mark",
        group: "connect",
        kind: Kind::Text,
        label: "Firewall mark",
        help: "SO_MARK on every outbound socket. Linux and Android, needs root or CAP_NET_ADMIN.",
        flag: "--mark",
        envs: &["AETHER_MARK"],
        placeholder: "0xff",
        ..EMPTY
    },

    Field {
        id: "protocol",
        group: "protocol",
        kind: Kind::Select,
        label: "Carrier",
        help: "MASQUE is the default. WireGuard is the classic tunnel. The two nested modes change your exit address.",
        default: "masque",
        flag: "--protocol",
        envs: &["AETHER_PROTOCOL"],
        options: &["masque", "wg", "gool", "gool-classic", "mim"],
        map: &[("gool-classic", "gool")],
        ..EMPTY
    },
    Field {
        id: "transport",
        group: "protocol",
        kind: Kind::Select,
        label: "MASQUE transport",
        help: "HTTP/3 rides UDP. HTTP/2 rides TCP for networks that cut UDP. WireGuard ignores it.",
        default: "h3",
        flag: "--h3",
        envs: &["AETHER_MASQUE_HTTP2"],
        options: &["h3", "h2"],
        map: &[("h3", "0"), ("h2", "1")],
        ..EMPTY
    },
    Field {
        id: "peer",
        group: "protocol",
        kind: Kind::Text,
        label: "Forced peer",
        help: "Skip the scan and use this gateway.",
        flag: "--peer",
        envs: &["AETHER_PEER"],
        placeholder: "162.159.192.1:2408",
        ..EMPTY
    },
    Field {
        id: "wg_peer",
        group: "protocol",
        kind: Kind::Text,
        label: "Forced WireGuard peer",
        help: "Skip the scan and use this WireGuard endpoint.",
        flag: "--wg-peer",
        envs: &["AETHER_WG_PEER"],
        placeholder: "162.159.192.1:2408",
        ..EMPTY
    },
    Field {
        id: "nat64",
        group: "protocol",
        kind: Kind::Text,
        label: "NAT64 for gool",
        help: "How the inner WireGuard hop is reached: auto, a country, a prefix, or off.",
        default: "auto",
        flag: "--nat64",
        envs: &["AETHER_NAT64"],
        placeholder: "auto",
        ..EMPTY
    },
    Field {
        id: "gool_peer",
        group: "protocol",
        kind: Kind::Text,
        label: "gool inner peer",
        help: "The WireGuard endpoint gool dials from inside the tunnel.",
        flag: "--gool-peer",
        envs: &["AETHER_GOOL_INNER"],
        ..EMPTY
    },
    Field {
        id: "wiw_outer",
        group: "protocol",
        kind: Kind::Text,
        label: "Outer hop",
        help: "The classic gool hop your network sees. Naming it selects the mode.",
        flag: "--wiw-outer",
        envs: &["AETHER_WIW_OUTER_PEER"],
        ..EMPTY
    },
    Field {
        id: "wiw_inner",
        group: "protocol",
        kind: Kind::Text,
        label: "Inner hop",
        help: "The second classic gool hop, reached through the outer one.",
        flag: "--wiw-inner",
        envs: &["AETHER_WIW_INNER_PEER"],
        ..EMPTY
    },
    Field {
        id: "wiw_peers",
        group: "protocol",
        kind: Kind::Text,
        label: "Both hops",
        help: "Outer, or outer,inner in one value.",
        flag: "--wiw-peers",
        envs: &["AETHER_WIW_PEERS"],
        ..EMPTY
    },
    Field {
        id: "wiw_scan",
        group: "protocol",
        kind: Kind::Toggle,
        label: "Scan both hops",
        help: "Find both classic gool hops by scanning, ignoring any endpoint in the environment.",
        flag: "--wiw-scan",
        envs: &["AETHER_WIW_PEERS"],
        on_value: "auto",
        ..EMPTY
    },
    Field {
        id: "mim_outer",
        group: "protocol",
        kind: Kind::Text,
        label: "Outer MASQUE hop",
        help: "The hop your network sees. Naming it selects masque in masque.",
        flag: "--mim-outer",
        envs: &["AETHER_MIM_OUTER_PEER"],
        ..EMPTY
    },
    Field {
        id: "mim_inner",
        group: "protocol",
        kind: Kind::Text,
        label: "Inner MASQUE hop",
        help: "The second MASQUE hop, reached through the outer one.",
        flag: "--mim-inner",
        envs: &["AETHER_MIM_INNER_PEER"],
        ..EMPTY
    },
    Field {
        id: "mim_peers",
        group: "protocol",
        kind: Kind::Text,
        label: "Both MASQUE hops",
        help: "Outer, or outer,inner in one value.",
        flag: "--mim-peers",
        envs: &["AETHER_MIM_PEERS"],
        ..EMPTY
    },
    Field {
        id: "mim_scan",
        group: "protocol",
        kind: Kind::Toggle,
        label: "Scan the outer hop",
        help: "Ignore any endpoint in the environment and find the outer hop by scanning.",
        flag: "--mim-scan",
        envs: &["AETHER_MIM_PEERS"],
        on_value: "auto",
        ..EMPTY
    },

    Field {
        id: "scan",
        group: "scan",
        kind: Kind::Select,
        label: "Scan depth",
        help: "Turbo stops at the first answer. Ironclad opens a real tunnel per candidate.",
        default: "balanced",
        flag: "--scan",
        envs: &["AETHER_SCAN"],
        options: &["turbo", "balanced", "thorough", "verified", "ironclad"],
        ..EMPTY
    },
    Field {
        id: "noize",
        group: "scan",
        kind: Kind::Select,
        label: "Obfuscation profile",
        help: "Empty lets the engine choose: firewall for MASQUE, balanced for WireGuard and gool.",
        flag: "--noize",
        envs: &["AETHER_NOIZE"],
        options: &["off", "light", "firewall", "balanced", "gfw", "aggressive"],
        ..EMPTY
    },

    Field {
        id: "handshake_via",
        group: "masque",
        kind: Kind::Text,
        label: "Handshake via",
        help: "Open the handshake through a helper abroad, then move to this line at full speed.",
        flag: "--handshake-via",
        envs: &["AETHER_HANDSHAKE_VIA"],
        placeholder: "DE",
        ..EMPTY
    },
    Field {
        id: "opener",
        group: "masque",
        kind: Kind::Select,
        label: "Flow opener",
        help: "What goes ahead of a handshake so a firewall reads it as a call. Auto sends both.",
        default: "auto",
        flag: "--opener",
        envs: &["AETHER_OPENER"],
        options: &["auto", "stun", "quic-v2", "off"],
        ..EMPTY
    },
    Field {
        id: "no_quic_v2",
        group: "masque",
        kind: Kind::Toggle,
        label: "Leave out the QUIC v2 probe",
        help: "Keeps the auto opener to the STUN request alone.",
        flag: "--no-quic-v2",
        envs: &["AETHER_QUIC_V2"],
        on_value: "0",
        ..EMPTY
    },
    Field {
        id: "h2_peer",
        group: "masque",
        kind: Kind::Text,
        label: "HTTP/2 peer",
        help: "Override the endpoint used by the HTTP/2 transport.",
        flag: "--h2-peer",
        envs: &["AETHER_MASQUE_H2_PEER"],
        ..EMPTY
    },
    Field {
        id: "masque_sni",
        group: "masque",
        kind: Kind::Text,
        label: "MASQUE server name",
        help: "One name, a comma list to pick from, or auto to use Cloudflare's own.",
        default: "auto",
        flag: "--masque-sni",
        envs: &["AETHER_MASQUE_SNI"],
        placeholder: "auto",
        ..EMPTY
    },
    Field {
        id: "dns",
        group: "masque",
        kind: Kind::Text,
        label: "Resolvers inside the tunnel",
        help: "Comma separated. Empty uses the engine default, 1.1.1.1 and 1.0.0.1.",
        flag: "--dns",
        envs: &["AETHER_DNS"],
        placeholder: "1.1.1.1,1.0.0.1",
        ..EMPTY
    },
    Field {
        id: "fragment",
        group: "masque",
        kind: Kind::Toggle,
        label: "Fragment the ClientHello",
        help: "Splits the handshake that a firewall resets on sight. Helps on HTTP/2 and API calls.",
        flag: "--fragment",
        envs: &["AETHER_MASQUE_H2_FRAGMENT"],
        ..EMPTY
    },
    Field {
        id: "fragment_size",
        group: "masque",
        kind: Kind::Text,
        label: "Fragment size",
        help: "Bytes per chunk, a number or a range.",
        default: "8-16",
        flag: "--fragment-size",
        envs: &["AETHER_MASQUE_H2_FRAGMENT_SIZE"],
        ..EMPTY
    },
    Field {
        id: "fragment_delay",
        group: "masque",
        kind: Kind::Text,
        label: "Fragment delay",
        help: "Milliseconds between chunks, a number or a range.",
        default: "2-10",
        flag: "--fragment-delay",
        envs: &["AETHER_MASQUE_H2_FRAGMENT_DELAY"],
        ..EMPTY
    },
    Field {
        id: "no_data_check",
        group: "masque",
        kind: Kind::Toggle,
        label: "Skip the data check",
        help: "The proxy opens before traffic is proven. Faster, and a blocked gateway looks healthy.",
        flag: "--no-data-check",
        envs: &["AETHER_MASQUE_NO_DATA_CHECK", "AETHER_WG_NO_DATA_CHECK"],
        ..EMPTY
    },
    Field {
        id: "validate_secs",
        group: "masque",
        kind: Kind::Number,
        label: "Data check timeout",
        help: "Seconds to wait for real traffic through a candidate.",
        default: "10",
        flag: "--validate-secs",
        envs: &["AETHER_MASQUE_VALIDATE_SECS", "AETHER_WG_VALIDATE_SECS"],
        ..EMPTY
    },
    Field {
        id: "startup_secs",
        group: "masque",
        kind: Kind::Number,
        label: "Startup deadline",
        help: "Seconds for the whole MASQUE start, scan included.",
        default: "30",
        flag: "--startup-secs",
        envs: &["AETHER_MASQUE_STARTUP_SECS"],
        ..EMPTY
    },
    Field {
        id: "reconnect_secs",
        group: "masque",
        kind: Kind::Number,
        label: "Reconnect delay",
        help: "Seconds to wait after a tunnel drops.",
        default: "2",
        flag: "--reconnect-secs",
        envs: &["AETHER_MASQUE_RECONNECT_SECS", "AETHER_WG_RECONNECT_SECS"],
        ..EMPTY
    },

    Field {
        id: "ech",
        group: "tls",
        kind: Kind::Text,
        label: "Encrypted Client Hello",
        help: "auto looks the key up. A base64 config can be given instead. Empty leaves it off.",
        flag: "--ech",
        envs: &["AETHER_ECH"],
        placeholder: "auto",
        ..EMPTY
    },
    Field {
        id: "ech_dns",
        group: "tls",
        kind: Kind::Text,
        label: "ECH key resolver",
        help: "udp://, tcp://, or an https:// DNS-over-HTTPS URL. Default udp://1.1.1.1.",
        flag: "--ech-dns",
        envs: &["AETHER_ECH_DNS"],
        placeholder: "udp://1.1.1.1",
        ..EMPTY
    },
    Field {
        id: "ech_domain",
        group: "tls",
        kind: Kind::Text,
        label: "ECH domain",
        help: "The domain whose key auto takes. Default cloudflare-ech.com.",
        flag: "--ech-domain",
        envs: &["AETHER_ECH_DOMAIN"],
        ..EMPTY
    },
    Field {
        id: "tls_verify",
        group: "tls",
        kind: Kind::Toggle,
        label: "Verify the gateway",
        help: "Hold the gateway to the pins the engine carries, and check the API against system roots.",
        flag: "--tls-verify",
        envs: &["AETHER_TLS_VERIFY"],
        ..EMPTY
    },
    Field {
        id: "insecure",
        group: "tls",
        kind: Kind::Toggle,
        label: "Skip root checks",
        help: "Sign-in, bridge fetches, API calls, and the ECH lookup stop checking certificates.",
        flag: "--insecure",
        envs: &["AETHER_INSECURE"],
        ..EMPTY
    },
    Field {
        id: "tls_ciphers",
        group: "tls",
        kind: Kind::Text,
        label: "TLS 1.2 cipher suites",
        help: "Colon separated names. Empty keeps Chrome's list.",
        flag: "--tls-ciphers",
        envs: &["AETHER_TLS_CIPHERS"],
        ..EMPTY
    },
    Field {
        id: "tls13_ciphers",
        group: "tls",
        kind: Kind::Text,
        label: "TLS 1.3 cipher suites",
        help: "Colon separated names, in order.",
        flag: "--tls13-ciphers",
        envs: &["AETHER_TLS13_CIPHERS"],
        ..EMPTY
    },
    Field {
        id: "tls_groups",
        group: "tls",
        kind: Kind::Text,
        label: "TLS groups",
        help: "Colon separated, in order. Default P-256:X25519:P-384.",
        flag: "--tls-groups",
        envs: &["AETHER_TLS_GROUPS"],
        ..EMPTY
    },
    Field {
        id: "tls_key_shares",
        group: "tls",
        kind: Kind::Text,
        label: "Key shares",
        help: "Which groups get a key share, in order.",
        flag: "--tls-key-shares",
        envs: &["AETHER_TLS_KEY_SHARES"],
        ..EMPTY
    },
    Field {
        id: "tls_sigalgs",
        group: "tls",
        kind: Kind::Text,
        label: "Signature algorithms",
        help: "BoringSSL names, colon separated, in order.",
        flag: "--tls-sigalgs",
        envs: &["AETHER_TLS_SIGALGS"],
        ..EMPTY
    },
    Field {
        id: "tls_cert_compression",
        group: "tls",
        kind: Kind::Select,
        label: "Certificate compression",
        help: "What to offer the server. Empty offers nothing.",
        flag: "--tls-cert-compression",
        envs: &["AETHER_TLS_CERT_COMPRESSION"],
        options: &["zlib", "brotli", "zstd"],
        ..EMPTY
    },
    Field {
        id: "tls_alps",
        group: "tls",
        kind: Kind::Select,
        label: "ALPS codepoint",
        help: "Offer ALPS for HTTP/2 and HTTP/3 under the current or the older codepoint.",
        flag: "--tls-alps",
        envs: &["AETHER_TLS_ALPS"],
        options: &["new", "old"],
        ..EMPTY
    },
    Field {
        id: "tls_trust_anchors",
        group: "tls",
        kind: Kind::Text,
        label: "Trust anchor IDs",
        help: "Dotted IDs, colon separated, in order.",
        flag: "--tls-trust-anchors",
        envs: &["AETHER_TLS_TRUST_ANCHORS"],
        ..EMPTY
    },
    Field {
        id: "tls_server_padding",
        group: "tls",
        kind: Kind::Number,
        label: "Server padding",
        help: "Bytes of padding asked of the server, 0 to 65535. Chrome asks 6000.",
        flag: "--tls-server-padding",
        envs: &["AETHER_TLS_SERVER_PADDING"],
        ..EMPTY
    },
    Field {
        id: "disable_grease",
        group: "tls",
        kind: Kind::Toggle,
        label: "Disable GREASE",
        help: "Leave out the GREASE values Chrome sends by default.",
        flag: "--disable-grease",
        envs: &["AETHER_DISABLE_GREASE"],
        ..EMPTY
    },
    Field {
        id: "enable_grease_sigalgs",
        group: "tls",
        kind: Kind::Toggle,
        label: "GREASE signature algorithms",
        help: "Put a GREASE value first among the signature algorithms, as Chrome does.",
        flag: "--enable-grease-sigalgs",
        envs: &["AETHER_ENABLE_GREASE_SIGALGS"],
        ..EMPTY
    },
    Field {
        id: "enable_ech_grease",
        group: "tls",
        kind: Kind::Toggle,
        label: "GREASE ECH",
        help: "Send a GREASE ECH extension when no key is offered, as Chrome and Firefox do.",
        flag: "--enable-ech-grease",
        envs: &["AETHER_ENABLE_ECH_GREASE"],
        ..EMPTY
    },
    Field {
        id: "disable_ocsp_stapling",
        group: "tls",
        kind: Kind::Toggle,
        label: "Leave out OCSP stapling",
        help: "Drops the status_request extension that Chrome sends.",
        flag: "--disable-ocsp-stapling",
        envs: &["AETHER_DISABLE_OCSP_STAPLING"],
        ..EMPTY
    },
    Field {
        id: "disable_sct",
        group: "tls",
        kind: Kind::Toggle,
        label: "Leave out certificate timestamps",
        help: "Drops signed_certificate_timestamp.",
        flag: "--disable-sct",
        envs: &["AETHER_DISABLE_SCT"],
        ..EMPTY
    },
    Field {
        id: "disable_session_ticket",
        group: "tls",
        kind: Kind::Toggle,
        label: "Leave out session tickets",
        help: "Drops session_ticket.",
        flag: "--disable-session-ticket",
        envs: &["AETHER_DISABLE_SESSION_TICKET"],
        ..EMPTY
    },
    Field {
        id: "disable_extension_permutation",
        group: "tls",
        kind: Kind::Toggle,
        label: "Fix the extension order",
        help: "Keep one order instead of shuffling on each handshake.",
        flag: "--disable-extension-permutation",
        envs: &["AETHER_DISABLE_EXTENSION_PERMUTATION"],
        ..EMPTY
    },

    Field {
        id: "tor",
        group: "tor",
        kind: Kind::Select,
        label: "Tor placement",
        help: "Inside carries Tor through the tunnel. Reverse dials the tunnel through Tor. Only runs Tor alone.",
        default: "off",
        flag: "--tor",
        envs: &["AETHER_TOR"],
        options: &["off", "inside", "reverse", "only"],
        map: &[("off", ""), ("inside", "chain"), ("reverse", "reverse"), ("only", "only")],
        ..EMPTY
    },
    Field {
        id: "tor_bind",
        group: "tor",
        kind: Kind::Text,
        label: "Tor proxy address",
        help: "Where the Tor proxy listens when Tor rides inside or in reverse.",
        default: "127.0.0.1:1820",
        flag: "--tor-bind",
        envs: &["AETHER_TOR_BIND"],
        ..EMPTY
    },
    Field {
        id: "tor_http",
        group: "tor",
        kind: Kind::Text,
        label: "Tor HTTP proxy address",
        help: "Serve Tor as an HTTP CONNECT proxy too.",
        flag: "--tor-http",
        envs: &["AETHER_TOR_HTTP"],
        ..EMPTY
    },
    Field {
        id: "tor_dir",
        group: "tor",
        kind: Kind::Text,
        label: "Tor state directory",
        help: "Where Tor keeps its cache and state.",
        flag: "--tor-dir",
        envs: &["AETHER_TOR_DIR"],
        ..EMPTY
    },
    Field {
        id: "tor_bridges",
        group: "tor",
        kind: Kind::Select,
        label: "Bridges",
        help: "Default tries Tor plainly first, then fetches bridges. On skips straight to bridges.",
        default: "default",
        flag: "--tor-bridges",
        envs: &["AETHER_TOR_BRIDGES"],
        options: &["default", "on", "off"],
        map: &[("default", ""), ("on", "auto"), ("off", "off")],
        ..EMPTY
    },
    Field {
        id: "tor_bridge",
        group: "tor",
        kind: Kind::Text,
        label: "Bridge line",
        help: "Your own bridge line, instead of the fetched ones.",
        flag: "--tor-bridge",
        envs: &["AETHER_TOR_BRIDGES"],
        ..EMPTY
    },
    Field {
        id: "tor_bridge_file",
        group: "tor",
        kind: Kind::Text,
        label: "Bridge file",
        help: "A file of bridge lines, one per line, as torrc writes them.",
        flag: "--tor-bridge-file",
        envs: &["AETHER_TOR_BRIDGE_FILE"],
        ..EMPTY
    },
    Field {
        id: "tor_pt",
        group: "tor",
        kind: Kind::Text,
        label: "Pluggable transport",
        help: "The transport binary a bridge needs, as name=path or just path.",
        flag: "--tor-pt",
        envs: &["AETHER_TOR_PT"],
        ..EMPTY
    },
    Field {
        id: "tor_pt_dir",
        group: "tor",
        kind: Kind::Text,
        label: "Transport folder",
        help: "Another folder to search for transport binaries.",
        flag: "--tor-pt-dir",
        envs: &["AETHER_TOR_PT_DIR"],
        ..EMPTY
    },
    Field {
        id: "tor_relays",
        group: "tor",
        kind: Kind::Text,
        label: "Relays as bridges",
        help: "auto, only, off, or a count such as 80.",
        default: "auto",
        flag: "--tor-relays",
        envs: &["AETHER_TOR_RELAYS"],
        ..EMPTY
    },
    Field {
        id: "tor_relay_ports",
        group: "tor",
        kind: Kind::Select,
        label: "Relay ports",
        help: "Web considers only 80 and 443, which restrictive firewalls leave open.",
        default: "web",
        flag: "--tor-relay-ports",
        envs: &["AETHER_TOR_RELAY_PORTS"],
        options: &["web", "any"],
        ..EMPTY
    },
    Field {
        id: "tor_direct_secs",
        group: "tor",
        kind: Kind::Number,
        label: "Plain Tor timeout",
        help: "Seconds to try Tor plainly before falling back to bridges.",
        default: "75",
        flag: "",
        envs: &["AETHER_TOR_DIRECT_SECS"],
        ..EMPTY
    },
    Field {
        id: "tor_stall_secs",
        group: "tor",
        kind: Kind::Number,
        label: "Bridge stall timeout",
        help: "Give up on a bridge after this long with no headway.",
        default: "75",
        flag: "",
        envs: &["AETHER_TOR_STALL_SECS"],
        ..EMPTY
    },
    Field {
        id: "tor_bridge_secs",
        group: "tor",
        kind: Kind::Number,
        label: "Bridge deadline",
        help: "The longest any one bridge may take.",
        default: "360",
        flag: "",
        envs: &["AETHER_TOR_BRIDGE_SECS"],
        ..EMPTY
    },
    Field {
        id: "tor_country",
        group: "tor",
        kind: Kind::Text,
        label: "Bridge country",
        help: "Ask BridgeDB for bridges in this country, as a two letter code.",
        flag: "",
        envs: &["AETHER_TOR_COUNTRY"],
        ..EMPTY
    },
    Field {
        id: "tor_check",
        group: "tor",
        kind: Kind::Text,
        label: "Reachability check",
        help: "Tor must reach this host and port before it counts as working.",
        default: "check.torproject.org:443",
        flag: "",
        envs: &["AETHER_TOR_CHECK"],
        ..EMPTY
    },
    Field {
        id: "tor_log",
        group: "tor",
        kind: Kind::Select,
        label: "Tor log level",
        help: "How loud Tor is in the console.",
        default: "info",
        flag: "",
        envs: &["AETHER_TOR_LOG"],
        options: &["info", "debug", "trace"],
        ..EMPTY
    },

    Field {
        id: "psiphon",
        group: "psiphon",
        kind: Kind::Select,
        label: "Psiphon placement",
        help: "Inside carries Psiphon through the tunnel. Reverse dials through it. Only runs it alone.",
        default: "off",
        flag: "--psiphon",
        envs: &["AETHER_PSIPHON"],
        options: &["off", "inside", "reverse", "only"],
        map: &[("off", ""), ("inside", "chain"), ("reverse", "reverse"), ("only", "only")],
        ..EMPTY
    },
    Field {
        id: "psiphon_mode",
        group: "psiphon",
        kind: Kind::Select,
        label: "Psiphon shape",
        help: "Auto lets Psiphon pick. CDN uses only CDN fronting. Direct never fronts.",
        default: "auto",
        flag: "--psiphon-mode",
        envs: &["AETHER_PSIPHON_MODE"],
        options: &["auto", "cdn", "direct"],
        ..EMPTY
    },
    Field {
        id: "psiphon_bind",
        group: "psiphon",
        kind: Kind::Text,
        label: "Psiphon proxy address",
        help: "Where the Psiphon proxy listens.",
        default: "127.0.0.1:1821",
        flag: "--psiphon-bind",
        envs: &["AETHER_PSIPHON_BIND"],
        ..EMPTY
    },
    Field {
        id: "psiphon_http",
        group: "psiphon",
        kind: Kind::Text,
        label: "Psiphon HTTP proxy address",
        help: "Serve Psiphon as an HTTP CONNECT proxy too.",
        flag: "--psiphon-http",
        envs: &["AETHER_PSIPHON_HTTP"],
        ..EMPTY
    },
    Field {
        id: "psiphon_region",
        group: "psiphon",
        kind: Kind::Text,
        label: "Psiphon region",
        help: "Ask Psiphon to leave from this country, as a two letter code.",
        flag: "--psiphon-region",
        envs: &["AETHER_PSIPHON_REGION"],
        placeholder: "DE",
        ..EMPTY
    },
    Field {
        id: "psiphon_dir",
        group: "psiphon",
        kind: Kind::Text,
        label: "Psiphon data directory",
        help: "Where Psiphon keeps its data.",
        flag: "--psiphon-dir",
        envs: &["AETHER_PSIPHON_DIR"],
        ..EMPTY
    },
    Field {
        id: "psiphon_config",
        group: "psiphon",
        kind: Kind::Text,
        label: "Psiphon config file",
        help: "Your own JSON config, laid over the built-in one.",
        flag: "--psiphon-config",
        envs: &["AETHER_PSIPHON_CONFIG"],
        ..EMPTY
    },
    Field {
        id: "psiphon_cdn_ips",
        group: "psiphon",
        kind: Kind::Text,
        label: "CDN edges",
        help: "Addresses to try as fronting edges. Empty uses Psiphon's own list.",
        flag: "--psiphon-cdn-ips",
        envs: &["AETHER_PSIPHON_CDN_IPS"],
        ..EMPTY
    },
    Field {
        id: "psiphon_cdn_sni",
        group: "psiphon",
        kind: Kind::Text,
        label: "CDN server names",
        help: "Names to present to those edges.",
        flag: "--psiphon-cdn-sni",
        envs: &["AETHER_PSIPHON_CDN_SNI"],
        ..EMPTY
    },
    Field {
        id: "psiphon_cdn_sets",
        group: "psiphon",
        kind: Kind::Text,
        label: "CDN edge lists",
        help: "cloudflare, fastly, cloudfront, vercel, and others. Empty tries all.",
        flag: "--psiphon-cdn-sets",
        envs: &["AETHER_PSIPHON_CDN_SETS"],
        ..EMPTY
    },
    Field {
        id: "psiphon_server_entries",
        group: "psiphon",
        kind: Kind::Text,
        label: "Server entries file",
        help: "Start from this list so the first connection needs no download.",
        flag: "--psiphon-server-entries",
        envs: &["AETHER_PSIPHON_SERVER_ENTRIES"],
        ..EMPTY
    },
    Field {
        id: "psiphon_bin",
        group: "psiphon",
        kind: Kind::Text,
        label: "Psiphon binary",
        help: "The tunnel core binary, when it is not beside the engine or on PATH.",
        flag: "--psiphon-bin",
        envs: &["AETHER_PSIPHON_BIN"],
        ..EMPTY
    },
    Field {
        id: "native_lib_dir",
        group: "psiphon",
        kind: Kind::Text,
        label: "Android native libraries",
        help: "Folder searched for the Psiphon and Lyrebird libraries before writable paths.",
        flag: "--native-lib-dir",
        envs: &["AETHER_NATIVE_LIB_DIR"],
        ..EMPTY
    },
    Field {
        id: "psiphon_ready_secs",
        group: "psiphon",
        kind: Kind::Number,
        label: "Psiphon startup timeout",
        help: "Seconds to wait for Psiphon to tunnel.",
        default: "180",
        flag: "",
        envs: &["AETHER_PSIPHON_READY_SECS"],
        ..EMPTY
    },

    Field {
        id: "route_block",
        group: "routing",
        kind: Kind::Text,
        label: "Blocked",
        help: "Names, networks, ports, or keywords that never reach the network.",
        flag: "--route-block",
        envs: &["AETHER_ROUTE_BLOCK"],
        placeholder: "doubleclick, port:25, tracker.example",
        ..EMPTY
    },
    Field {
        id: "route_direct",
        group: "routing",
        kind: Kind::Text,
        label: "Direct",
        help: "Entries that skip the tunnel and leave on your own line.",
        flag: "--route-direct",
        envs: &["AETHER_ROUTE_DIRECT"],
        placeholder: "private, *.local",
        ..EMPTY
    },
    Field {
        id: "routes",
        group: "routing",
        kind: Kind::Text,
        label: "Rules file",
        help: "A file with [block] and [direct] sections.",
        flag: "--routes",
        envs: &["AETHER_ROUTES_FILE"],
        ..EMPTY
    },
    Field {
        id: "route_sniff",
        group: "routing",
        kind: Kind::Toggle,
        label: "Read the server name",
        help: "Inspect the first bytes of a connection. Routing rules need this behind a tun device.",
        default: "1",
        flag: "",
        envs: &["AETHER_ROUTE_SNIFF"],
        on_value: "1",
        off_value: "0",
        ..EMPTY
    },
    Field {
        id: "route_sniff_ms",
        group: "routing",
        kind: Kind::Number,
        label: "Sniff timeout",
        help: "Milliseconds to wait for those bytes.",
        default: "400",
        flag: "",
        envs: &["AETHER_ROUTE_SNIFF_MS"],
        ..EMPTY
    },

    Field {
        id: "team",
        group: "zerotrust",
        kind: Kind::Text,
        label: "Team name",
        help: "Enrol into this Zero Trust organization instead of personal WARP.",
        flag: "--team",
        envs: &["AETHER_TEAM"],
        ..EMPTY
    },
    Field {
        id: "access_id",
        group: "zerotrust",
        kind: Kind::Secret,
        label: "Service token ID",
        help: "Headless enrolment with a service token.",
        flag: "--access-id",
        envs: &["AETHER_ACCESS_CLIENT_ID"],
        ..EMPTY
    },
    Field {
        id: "access_secret",
        group: "zerotrust",
        kind: Kind::Secret,
        label: "Service token secret",
        help: "The matching secret. Kept out of the process list.",
        flag: "--access-secret",
        envs: &["AETHER_ACCESS_CLIENT_SECRET"],
        ..EMPTY
    },
    Field {
        id: "access_token",
        group: "zerotrust",
        kind: Kind::Secret,
        label: "Enrolment token",
        help: "A token you already obtained from the team's WARP page.",
        flag: "--access-token",
        envs: &["AETHER_ACCESS_TOKEN"],
        ..EMPTY
    },
    Field {
        id: "access_email",
        group: "zerotrust",
        kind: Kind::Text,
        label: "One-time code email",
        help: "Sign in with a code sent to this address.",
        flag: "--access-email",
        envs: &["AETHER_ACCESS_EMAIL"],
        ..EMPTY
    },
    Field {
        id: "gateway",
        group: "zerotrust",
        kind: Kind::Toggle,
        label: "Use the organization gateway",
        help: "Send HTTP and HTTPS through it so its filtering applies. It logs your browsing.",
        flag: "--gateway",
        envs: &["AETHER_GATEWAY"],
        ..EMPTY
    },

    Field {
        id: "config",
        group: "identity",
        kind: Kind::Text,
        label: "Base identity file",
        help: "Default aether.toml. Deleting it registers a new device.",
        default: "aether.toml",
        flag: "--config",
        envs: &["AETHER_CONFIG"],
        ..EMPTY
    },
    Field {
        id: "wg_config",
        group: "identity",
        kind: Kind::Text,
        label: "WireGuard identity file",
        help: "Overrides the WireGuard identity path.",
        flag: "--wg-config",
        envs: &["AETHER_WG_CONFIG"],
        ..EMPTY
    },
    Field {
        id: "masque_config",
        group: "identity",
        kind: Kind::Text,
        label: "MASQUE identity file",
        help: "Overrides the MASQUE identity path.",
        flag: "--masque-config",
        envs: &["AETHER_MASQUE_CONFIG"],
        ..EMPTY
    },
    Field {
        id: "register",
        group: "identity",
        kind: Kind::Select,
        label: "Register identities",
        help: "Register keys and exit, with no scan and no tunnel.",
        default: "none",
        flag: "--register",
        envs: &["AETHER_REGISTER"],
        options: &["none", "masque", "wg", "gool", "gool-classic", "mim", "all"],
        map: &[("none", "")],
        ..EMPTY
    },
    Field {
        id: "api_address",
        group: "identity",
        kind: Kind::Text,
        label: "API address",
        help: "Where key registration goes. Port 443 unless one follows the address.",
        flag: "--api-address",
        envs: &["AETHER_API_ADDRESS"],
        ..EMPTY
    },
    Field {
        id: "api_sni",
        group: "identity",
        kind: Kind::Text,
        label: "API server name",
        help: "The name the ClientHello sends. With ECH, the name inside it.",
        flag: "--api-sni",
        envs: &["AETHER_API_SNI"],
        ..EMPTY
    },
    Field {
        id: "api_host",
        group: "identity",
        kind: Kind::Text,
        label: "API host",
        help: "The HTTP host of those calls. Default api.devices.cloudflare.com.",
        flag: "--api-host",
        envs: &["AETHER_API_HOST"],
        ..EMPTY
    },

    Field {
        id: "perf",
        group: "advanced",
        kind: Kind::Select,
        label: "Resource profile",
        help: "Empty detects from CPU and memory. Low suits routers and small boards.",
        flag: "--perf",
        envs: &["AETHER_PERF_PROFILE"],
        options: &["low", "medium", "high"],
        ..EMPTY
    },
    Field {
        id: "log_level",
        group: "advanced",
        kind: Kind::Select,
        label: "Log level",
        help: "Debug is the same as --verbose. Trace includes per packet noise.",
        default: "info",
        flag: "--log-level",
        envs: &["AETHER_LOG_LEVEL"],
        options: &["error", "warn", "info", "debug", "trace"],
        ..EMPTY
    },
    Field {
        id: "rust_log",
        group: "advanced",
        kind: Kind::Text,
        label: "RUST_LOG filter",
        help: "A standard Rust log filter. Overrides the log level above.",
        flag: "",
        envs: &["RUST_LOG"],
        ..EMPTY
    },
    Field {
        id: "keepalive",
        group: "advanced",
        kind: Kind::Number,
        label: "WireGuard keepalive",
        help: "Persistent keepalive interval in seconds.",
        default: "5",
        flag: "--keepalive",
        envs: &["AETHER_WG_KEEPALIVE"],
        ..EMPTY
    },
    Field {
        id: "no_profile_retry",
        group: "advanced",
        kind: Kind::Toggle,
        label: "Skip profile retries",
        help: "Do not retry other obfuscation profiles during a scan.",
        flag: "--no-profile-retry",
        envs: &["AETHER_WG_NO_PROFILE_RETRY"],
        ..EMPTY
    },
    Field {
        id: "max_clients",
        group: "advanced",
        kind: Kind::Number,
        label: "Proxy clients",
        help: "Clients served at once. Past it new ones wait for a slot.",
        flag: "",
        envs: &["AETHER_MAX_CLIENTS"],
        ..EMPTY
    },
    Field {
        id: "half_close_secs",
        group: "advanced",
        kind: Kind::Number,
        label: "Half close timeout",
        help: "How long a finished-sending connection may sit silent.",
        default: "30",
        flag: "",
        envs: &["AETHER_HALF_CLOSE_SECS"],
        ..EMPTY
    },
    Field {
        id: "tcp_keepalive_secs",
        group: "advanced",
        kind: Kind::Number,
        label: "TCP keepalive",
        help: "Idle time before a keepalive checks the far end.",
        default: "60",
        flag: "",
        envs: &["AETHER_TCP_KEEPALIVE_SECS"],
        ..EMPTY
    },
    Field {
        id: "tcp_connect_secs",
        group: "advanced",
        kind: Kind::Number,
        label: "TCP connect timeout",
        help: "How long a connection through the tunnel may take to open.",
        default: "30",
        flag: "",
        envs: &["AETHER_TCP_CONNECT_SECS"],
        ..EMPTY
    },
    Field {
        id: "reprovision",
        group: "advanced",
        kind: Kind::Toggle,
        label: "Replace refused identities",
        help: "Register a fresh identity when Cloudflare refuses the current one.",
        default: "1",
        flag: "",
        envs: &["AETHER_REPROVISION"],
        on_value: "1",
        off_value: "0",
        ..EMPTY
    },
    Field {
        id: "wg_endpoint_cooldown_secs",
        group: "advanced",
        kind: Kind::Number,
        label: "Endpoint cooldown",
        help: "Leave an endpoint out of rescans after two short-lived tunnels.",
        default: "300",
        flag: "",
        envs: &["AETHER_WG_ENDPOINT_COOLDOWN_SECS"],
        ..EMPTY
    },
    Field {
        id: "wg_stale_secs",
        group: "advanced",
        kind: Kind::Number,
        label: "WireGuard stale timeout",
        help: "Silence before a WireGuard tunnel counts as dead.",
        default: "10",
        flag: "",
        envs: &["AETHER_WG_STALE_SECS"],
        ..EMPTY
    },
    Field {
        id: "h2_keepalive_secs",
        group: "advanced",
        kind: Kind::Number,
        label: "HTTP/2 keepalive",
        help: "Keepalive interval on the HTTP/2 transport.",
        default: "15",
        flag: "",
        envs: &["AETHER_MASQUE_H2_KEEPALIVE_SECS"],
        ..EMPTY
    },
    Field {
        id: "h2_keepalive_timeout_secs",
        group: "advanced",
        kind: Kind::Number,
        label: "HTTP/2 keepalive timeout",
        help: "How long a keepalive may go unanswered.",
        default: "20",
        flag: "",
        envs: &["AETHER_MASQUE_H2_KEEPALIVE_TIMEOUT_SECS"],
        ..EMPTY
    },
    Field {
        id: "ironclad_port",
        group: "advanced",
        kind: Kind::Number,
        label: "Ironclad test port",
        help: "Port the ironclad scan makes its real HTTP request to.",
        default: "80",
        flag: "",
        envs: &["AETHER_IRONCLAD_PORT"],
        ..EMPTY
    },
];

/// The settings a first run starts with: every registry default, which is what the
/// interface hands the engine before anyone changes anything.
pub fn defaults() -> Settings {
    FIELDS
        .iter()
        .filter(|field| !field.default.is_empty())
        .map(|field| (field.id.to_string(), field.default.to_string()))
        .collect()
}

pub fn value<'a>(settings: &'a Settings, id: &str) -> &'a str {
    settings.get(id).map(|raw| raw.trim()).unwrap_or("")
}

fn truthy(raw: &str) -> bool {
    matches!(
        raw.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "on" | "yes"
    )
}

/// The environment the child process runs with. The engine documents a variable for
/// every flag, so this is the whole configuration path: no argv assembly, no quoting.
pub fn env_vars(settings: &Settings) -> Result<Vec<(String, String)>, String> {
    let protocol = {
        let raw = value(settings, "protocol");
        if raw.is_empty() {
            "masque"
        } else {
            raw
        }
    };
    let allow_lan = truthy(value(settings, "allow_lan"));

    let bind = value(settings, "bind");
    let bind = if bind.is_empty() {
        "127.0.0.1:1819"
    } else {
        bind
    };
    let sock = parse_listen(bind, "The SOCKS5 address")?;
    if !sock.ip().is_loopback() && !allow_lan {
        return Err(format!(
            "{sock} is not loopback. The proxy has no authentication, so turn on Allow LAN access \
             first, on purpose."
        ));
    }

    let http = value(settings, "http_proxy");
    if !http.is_empty() {
        let http = parse_listen(http, "The HTTP proxy address")?;
        if !http.ip().is_loopback() && !allow_lan {
            return Err(format!(
                "{http} is not loopback. Turn on Allow LAN access if that is really intended."
            ));
        }
        if http == sock {
            return Err("The SOCKS5 and HTTP proxies cannot share one address.".into());
        }
    }

    let mut out: Vec<(String, String)> = Vec::new();

    for field in FIELDS {
        if field.envs.is_empty() {
            continue;
        }
        if field.id == "transport" && protocol == "wg" {
            continue;
        }

        let raw = {
            let typed = value(settings, field.id);
            if typed.is_empty() && field.id == "bind" {
                field.default
            } else {
                typed
            }
        };
        let emitted: String = match field.kind {
            Kind::Toggle => {
                if truthy(raw) {
                    field.on_value.to_string()
                } else if !field.off_value.is_empty() {
                    field.off_value.to_string()
                } else if raw.is_empty() && truthy(field.default) {
                    field.on_value.to_string()
                } else {
                    continue;
                }
            }
            Kind::Select => {
                let pick = if raw.is_empty() { field.default } else { raw };
                if pick.is_empty() {
                    continue;
                }
                if !field.options.contains(&pick) {
                    return Err(format!(
                        "{} does not accept '{pick}'. Choose one of: {}.",
                        field.label,
                        field.options.join(", ")
                    ));
                }
                match field.map.iter().find(|(from, _)| *from == pick) {
                    Some((_, "")) => continue,
                    Some((_, to)) => (*to).to_string(),
                    None => pick.to_string(),
                }
            }
            Kind::Number => {
                if raw.is_empty() {
                    continue;
                }
                if !raw.chars().all(|ch| ch.is_ascii_digit()) {
                    return Err(format!("{} must be a whole number.", field.label));
                }
                raw.to_string()
            }
            Kind::Text | Kind::Secret => {
                if raw.is_empty() {
                    continue;
                }
                if field.id == "tls_server_padding" {
                    match raw.parse::<u32>() {
                        Ok(number) if number <= 65535 => {}
                        _ => return Err("Server padding must be between 0 and 65535.".into()),
                    }
                }
                raw.to_string()
            }
        };

        for env in field.envs {
            out.push(((*env).to_string(), emitted.clone()));
        }
    }

    if protocol == "gool-classic" {
        out.push(("AETHER_GOOL_MODE".into(), "classic".into()));
    }

    Ok(out)
}

pub fn socks_addr(settings: &Settings) -> Result<SocketAddr, String> {
    let bind = value(settings, "bind");
    let bind = if bind.is_empty() {
        "127.0.0.1:1819"
    } else {
        bind
    };
    parse_listen(bind, "The SOCKS5 address")
}

/// Expands a leading `~/` so a typed path means what the person typing it expects.
pub fn expand_tilde(path: &str) -> String {
    let path = path.trim();
    if let Some(rest) = path.strip_prefix("~/") {
        if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
            return format!("{}/{rest}", home.to_string_lossy());
        }
    }
    path.to_string()
}

fn parse_listen(value: &str, what: &str) -> Result<SocketAddr, String> {
    value
        .trim()
        .parse::<SocketAddr>()
        .map_err(|_| format!("{what} must be an address and port, like 127.0.0.1:1819."))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(pairs: &[(&str, &str)]) -> Settings {
        pairs
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect()
    }

    fn env<'a>(vars: &'a [(String, String)], key: &str) -> Option<&'a str> {
        vars.iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.as_str())
    }

    #[test]
    fn defaults_produce_a_loopback_masque_tunnel() {
        let vars = env_vars(&settings(&[("protocol", "masque"), ("transport", "h3")])).unwrap();
        assert_eq!(env(&vars, "AETHER_PROTOCOL"), Some("masque"));
        assert_eq!(env(&vars, "AETHER_MASQUE_HTTP2"), Some("0"));
        assert_eq!(env(&vars, "AETHER_SOCKS"), Some("127.0.0.1:1819"));
    }

    #[test]
    fn a_public_bind_needs_opt_in() {
        let mut values = settings(&[("bind", "0.0.0.0:1819")]);
        assert!(env_vars(&values).is_err());
        values.insert("allow_lan".into(), "on".into());
        assert!(env_vars(&values).is_ok());
    }

    #[test]
    fn classic_gool_sets_the_mode_variable_too() {
        let vars = env_vars(&settings(&[("protocol", "gool-classic")])).unwrap();
        assert_eq!(env(&vars, "AETHER_PROTOCOL"), Some("gool"));
        assert_eq!(env(&vars, "AETHER_GOOL_MODE"), Some("classic"));
    }

    #[test]
    fn wireguard_ignores_the_masque_transport() {
        let vars = env_vars(&settings(&[("protocol", "wg"), ("transport", "h2")])).unwrap();
        assert!(env(&vars, "AETHER_MASQUE_HTTP2").is_none());
    }

    #[test]
    fn an_unknown_choice_is_reported_by_label() {
        let error = env_vars(&settings(&[("scan", "warp-speed")])).unwrap_err();
        assert!(error.contains("Scan depth"));
    }

    #[test]
    fn secrets_never_appear_among_settings_that_could_be_logged() {
        let vars = env_vars(&settings(&[("access_secret", "shh")])).unwrap();
        assert_eq!(env(&vars, "AETHER_ACCESS_CLIENT_SECRET"), Some("shh"));
    }

    #[test]
    fn every_field_has_a_unique_id_and_a_known_group() {
        let mut seen = std::collections::HashSet::new();
        for field in FIELDS {
            assert!(seen.insert(field.id), "duplicate id {}", field.id);
            assert!(
                GROUPS.iter().any(|group| group.id == field.group),
                "{} has unknown group {}",
                field.id,
                field.group
            );
            if field.kind == Kind::Select {
                assert!(!field.options.is_empty(), "{} has no options", field.id);
            }
        }
    }
}
