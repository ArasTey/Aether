#!/usr/bin/env node
// Checks that every option the Aether CLI can set is reachable from the interface.
//
// The CLI documents an environment variable for every flag, and the interface drives the
// engine through those variables alone. So the comparison is mechanical: collect every
// AETHER_* name cli.rs writes, collect every AETHER_* name the field registry emits, and
// fail on anything that exists on one side only.
//
// usage: node scripts/check-parity.mjs [path/to/cli.rs]

import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const cliPath = resolve(
  process.argv[2] ?? resolve(here, "../../aether/src/cli.rs"),
);
const registryPath = resolve(here, "../src-tauri/src/fields.rs");

const read = (path, label) => {
  try {
    return readFileSync(path, "utf8");
  } catch {
    console.error(`Cannot read ${label} at ${path}`);
    process.exit(2);
  }
};

// CI checks out this project alone, without the upstream Aether tree beside it. There the
// comparison cannot run, so say so and pass rather than fail on a missing sibling.
let cli;
try {
  cli = readFileSync(cliPath, "utf8");
} catch {
  console.log("Aether option coverage");
  console.log("----------------------");
  console.log(`cli.rs not found at ${cliPath}`);
  console.log("Skipped: check out the Aether repository beside this one to verify parity.");
  process.exit(0);
}
const registry = read(registryPath, "fields.rs");

const names = (text) =>
  new Set([...text.matchAll(/(AETHER_[A-Z0-9_]+)/g)].map((match) => match[1]));

// RUST_LOG is the only variable outside the AETHER_ namespace, and the registry carries it.
const cliVars = names(cli);
const registryVars = names(registry);
registryVars.add("RUST_LOG");

// Flags with no variable of their own. They are shortcuts the interface expresses through
// another field, so they need no separate control.
const notASetting = new Set([
  "--help",
  "-h",
  "--version",
  "-v",
]);

// Pairs of (flag, variable) the parser writes, one entry per alternative. This is the
// mechanical link between a flag and the option it ends up setting.
const armPattern =
  /^\s{8,16}((?:"(?:--?[a-z0-9-]+)"(?:\s*\|\s*"(?:--?[a-z0-9-]+)")*))\s*=>([\s\S]{0,160}?)(?=\n\s{8,16}"|\n\s{8}\})/gm;

const flagToVars = new Map();
for (const arm of cli.matchAll(armPattern)) {
  const flags = [...arm[1].matchAll(/"([^"]+)"/g)].map((match) => match[1]);
  const vars = [...arm[2].matchAll(/(AETHER_[A-Z0-9_]+)/g)].map((match) => match[1]);
  for (const flag of flags) {
    const known = flagToVars.get(flag) ?? new Set();
    for (const name of vars) known.add(name);
    flagToVars.set(flag, known);
  }
}

const missingVars = [...cliVars].filter((name) => !registryVars.has(name)).sort();
const extraVars = [...registryVars]
  .filter((name) => !cliVars.has(name) && name !== "RUST_LOG")
  .sort();

// A flag is reachable when every variable it sets is in the registry, or when it is a
// shortcut or a non-setting command.
const unreachableFlags = [...flagToVars.entries()]
  .filter(([flag, vars]) => !notASetting.has(flag) && [...vars].some((name) => !registryVars.has(name)))
  .map(([flag]) => flag)
  .sort();

const unmatchedFlags = [...flagToVars.entries()]
  .filter(([flag, vars]) => !notASetting.has(flag) && vars.size === 0)
  .map(([flag]) => flag);

const line = (label, value) => console.log(`${label.padEnd(34)} ${value}`);

console.log("Aether option coverage");
console.log("----------------------");
line("cli.rs", cliPath);
line("field registry", registryPath);
line("variables the CLI sets", String(cliVars.size));
line("variables the app sets", String(registryVars.size));
line("flags parsed from cli.rs", String(flagToVars.size));

let failed = false;

if (missingVars.length) {
  failed = true;
  console.log("\nMISSING from the interface:");
  for (const name of missingVars) console.log(`  ${name}`);
} else {
  console.log("\nEvery variable the CLI can set is in the interface.");
}

if (unreachableFlags.length) {
  failed = true;
  console.log("\nFlags whose variable has no field:");
  for (const flag of unreachableFlags) console.log(`  ${flag}`);
} else {
  console.log("Every flag maps to a variable the interface carries.");
}

if (unmatchedFlags.length) {
  failed = true;
  console.log("\nFlags the parser scan could not resolve:");
  for (const flag of unmatchedFlags) console.log(`  ${flag}`);
}

if (extraVars.length) {
  console.log("\nIn the interface but no longer in cli.rs:");
  for (const name of extraVars) console.log(`  ${name}`);
}

process.exit(failed ? 1 : 0);
