import { lstat, readFile } from "node:fs/promises";

export const moduleName = "shine-general";
export const moduleFile = "shine-general.sgmodule";
export type SurgeCommand = (args: readonly string[]) => Promise<string>;

export const runSurgeCommand: SurgeCommand = async (args) => {
  const cli = "/Applications/Surge.app/Contents/Applications/surge-cli";
  try {
    const child = Bun.spawn([cli, ...args], {
      stdin: "ignore", stdout: "pipe", stderr: "pipe",
      signal: AbortSignal.timeout(10_000),
    });
    const [code, stdout] = await Promise.all([
      child.exited, new Response(child.stdout).text(), new Response(child.stderr).text(),
    ]);
    if (code !== 0) throw new Error("nonzero exit");
    return stdout;
  } catch {
    // Do not print arbitrary controller output (module names/diagnostics can be private).
    throw new Error(`surge-cli ${args.join(" ")} failed; ensure Surge is running and supports module commands, then retry`);
  }
};

function isModuleNameList(value: unknown): value is string[] {
  return Array.isArray(value) && value.every((name) => typeof name === "string" && name.length > 0);
}

export function generalModuleState(output: string): boolean | undefined {
  let inventory: unknown;
  try {
    inventory = JSON.parse(output);
  } catch {
    throw new Error("Unrecognized Surge module inventory JSON");
  }
  if (inventory === null || typeof inventory !== "object"
    || !("available" in inventory) || !isModuleNameList(inventory.available)
    || !("enabled" in inventory) || !isModuleNameList(inventory.enabled)) {
    throw new Error("Unrecognized Surge module inventory JSON");
  }

  const available = inventory.available.filter((name) => name === moduleName).length;
  const enabled = inventory.enabled.filter((name) => name === moduleName).length;
  if (available > 1 || enabled > 1) throw new Error(`Duplicate Surge module identity: ${moduleName}`);
  if (enabled > available) throw new Error("Inconsistent Surge module inventory");
  const state = available === 0 ? undefined : enabled === 1;
  if ("modules" in inventory) {
    if (!Array.isArray(inventory.modules)) throw new Error("Unrecognized Surge module inventory JSON");
    let detailState: boolean | undefined;
    for (const entry of inventory.modules as unknown[]) {
      if (entry === null || typeof entry !== "object"
        || !("name" in entry) || typeof entry.name !== "string" || !entry.name
        || !("enabled" in entry) || typeof entry.enabled !== "boolean") {
        throw new Error("Unrecognized Surge module inventory JSON");
      }
      if (entry.name !== moduleName) continue;
      if (detailState !== undefined) throw new Error(`Duplicate Surge module identity: ${moduleName}`);
      detailState = entry.enabled;
    }
    if (detailState !== state) throw new Error("Inconsistent Surge module inventory");
  }
  return state;
}

export async function readGeneralModuleState(command: SurgeCommand): Promise<boolean | undefined> {
  return generalModuleState(await command(["--raw", "module", "list"]));
}

export async function validateGeneralModule(path: string, reviewed: string | Uint8Array): Promise<void> {
  const metadata = await lstat(path).catch((error) => {
    if (error.code === "ENOENT") throw new Error(`Missing ${moduleFile}; run: shine app install surge`);
    throw error;
  });
  if (!metadata.isFile() || metadata.isSymbolicLink()) throw new Error(`${moduleFile} must be a regular file, not a symbolic link`);
  const installed = await readFile(path);
  if (!installed.equals(Buffer.from(reviewed))) {
    throw new Error(
      `Installed ${moduleFile} differs from the reviewed preset.\n` +
      "This can happen after linking or updating an overlay, updating presets, or editing the installed file.\n" +
      "Review any local changes, then run:\n" +
      "  shine app install surge\n" +
      "  shine app artifact apply surge",
    );
  }
  const text = new TextDecoder("utf-8", { fatal: true }).decode(installed);
  const names = [...text.matchAll(/^#!name=(.*)$/gm)];
  if (names.length !== 1 || names[0]![1]!.trim() !== moduleName) {
    throw new Error(`${moduleFile} must keep exactly one #!name=${moduleName} declaration`);
  }
}

export async function setGeneralModule(enabled: boolean, command: SurgeCommand): Promise<void> {
  const state = await readGeneralModuleState(command);
  if (state === undefined) {
    if (enabled) throw new Error(`Surge has not discovered ${moduleFile}; install it in Surge's Profiles directory before applying`);
    // Native disable rejects missing modules. The caller must still reload to clear
    // a deleted file's cached effect; an absent file cannot clear remembered enable state.
    console.warn(`surge: ${moduleName} is not listed; remembered enable state can only be cleared after restoring its module file`);
    return;
  }
  if (state !== enabled) await command(["module", enabled ? "enable" : "disable", moduleName]);
  if (await readGeneralModuleState(command) !== enabled) {
    throw new Error(`Surge module ${moduleName} did not become ${enabled ? "enabled" : "disabled"}; retry after checking Surge`);
  }
  console.log(`surge: module ${moduleName} is ${enabled ? "enabled" : "disabled"}`);
}
