import { mkdtemp, rm } from "node:fs/promises";
import os from "node:os";
import path from "node:path";

const INHERITED_KEYS = [
  "PATH",
  "Path",
  "SystemRoot",
  "WINDIR",
  "COMSPEC",
  "PATHEXT",
  "HOME",
  "USERPROFILE",
  "TMPDIR",
  "TMP",
  "TEMP",
  "XDG_RUNTIME_DIR",
  "LANG",
  "LC_ALL",
  "LC_CTYPE",
  "TZ",
  "TERM",
  "COLORTERM",
  "NO_COLOR",
  "FORCE_COLOR",
];

const OVERRIDE_KEYS = new Set(["BROWSER", "MOZ_APP_DATA", "MOZ_LOCAL_APP_DATA"]);

/**
 * Return the small, non-credential environment inherited by portal children.
 * Provider, cloud, package-registry, loader-injection, and unrelated project
 * variables are absent because this is an allowlist rather than a blacklist.
 */
export function hardenedChildEnvironment(source = process.env, overrides = {}) {
  const executablePath = source.PATH ?? source.Path;
  if (typeof executablePath !== "string" || executablePath.length === 0) {
    throw new Error("portal child process requires PATH");
  }

  const environment = { PATH: executablePath };
  for (const key of INHERITED_KEYS) {
    if (key === "PATH" || key === "Path") continue;
    if (typeof source[key] === "string" && source[key].length > 0) environment[key] = source[key];
  }
  for (const [key, value] of Object.entries(overrides)) {
    if (!OVERRIDE_KEYS.has(key)) throw new Error(`portal child environment override is not allowed: ${key}`);
    if (typeof value !== "string" || value.length === 0) throw new Error(`portal child environment override must be non-empty: ${key}`);
    environment[key] = value;
  }
  return environment;
}

/**
 * The environment one browser engine starts with. macOS 27 protects
 * `~/Library/Application Support/Firefox`, the data folder of an installed
 * Firefox. The Firefox of these checks looks there at start although it has a
 * profile of its own, and waits without end when it is refused. On macOS it
 * therefore gets `folder`, an empty folder the caller owns and removes.
 */
export function browserEnvironment(name, folder, platform = process.platform) {
  if (name !== "firefox" || platform !== "darwin") return hardenedChildEnvironment();
  return hardenedChildEnvironment(process.env, { MOZ_APP_DATA: folder, MOZ_LOCAL_APP_DATA: folder });
}

/** Start one headless engine. `close` ends it and removes its data folder. */
export async function launchEngine(name, engine, platform = process.platform) {
  const folder = await mkdtemp(path.join(os.tmpdir(), `codeflow-portal-${name}-data-`));
  const remove = () => rm(folder, { recursive: true, force: true });
  try {
    const browser = await engine.launch({ headless: true, env: browserEnvironment(name, folder, platform) });
    return { browser, close: async () => { try { await browser.close(); } finally { await remove(); } } };
  } catch (error) {
    await remove();
    throw error;
  }
}
