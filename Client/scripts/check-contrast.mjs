#!/usr/bin/env node
// WCAG AA contrast check for the token pairs the interface actually renders.
// usage: node scripts/check-contrast.mjs

const hex = (value) => {
  const clean = value.replace("#", "");
  return [0, 2, 4].map((at) => Number.parseInt(clean.slice(at, at + 2), 16));
};

const channel = (value) => {
  const ratio = value / 255;
  return ratio <= 0.04045 ? ratio / 12.92 : ((ratio + 0.055) / 1.055) ** 2.4;
};

const luminance = (value) => {
  const [r, g, b] = hex(value).map(channel);
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
};

const ratio = (a, b) => {
  const [x, y] = [luminance(a), luminance(b)].sort((m, n) => n - m);
  return (x + 0.05) / (y + 0.05);
};

const themes = {
  light: {
    paper: "#f5f4f0",
    surface: "#fcfbf8",
    ink: "#17191b",
    ink2: "#4b5158",
    accent: "#8a3d0b",
    accentInk: "#fffaf4",
    accentPress: "#6f3108",
    wash: "#f0e4d8",
    ok: "#0b6b46",
    bad: "#a4211a",
  },
  dark: {
    paper: "#101214",
    surface: "#15181b",
    ink: "#e7e4dd",
    ink2: "#a4a9af",
    accent: "#e59a52",
    accentInk: "#1a1208",
    accentPress: "#f3b46f",
    wash: "#2a2119",
    ok: "#5fce9b",
    bad: "#ff9d94",
  },
};

const pairs = [
  ["body text", "ink", "paper", 4.5],
  ["secondary text", "ink2", "paper", 4.5],
  ["secondary text on panel", "ink2", "surface", 4.5],
  ["body text on panel", "ink", "surface", 4.5],
  ["accent link", "accent", "paper", 4.5],
  ["primary button label", "accentInk", "accent", 4.5],
  ["pressed button label", "accentInk", "accentPress", 4.5],
  ["note text", "ink", "wash", 4.5],
  ["note secondary", "ink2", "wash", 4.5],
  ["passing state", "ok", "paper", 3],
  ["failing state", "bad", "paper", 3],
];

let failed = false;
for (const [theme, tokens] of Object.entries(themes)) {
  console.log(`\n${theme}`);
  for (const [label, front, back, minimum] of pairs) {
    const value = ratio(tokens[front], tokens[back]);
    const pass = value >= minimum;
    failed = failed || !pass;
    console.log(
      `  ${label.padEnd(24)} ${value.toFixed(2)}:1  ${pass ? "pass" : "FAIL"} (needs ${minimum})`,
    );
  }
}

process.exit(failed ? 1 : 0);
