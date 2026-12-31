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

/** What a check says when the browser may not start with its protection. */
export const NOT_RUN = "not run: this machine does not let the browser start with its protection";
/** The exit code of a run in which a part did not run: neither 0 nor a failure's 1. */
export const NOT_RUN_EXIT = 3;
const NOT_RUN_CODE = "PORTAL_BROWSER_NOT_PROTECTED";
// Playwright's own heading for it, then what Chromium writes on Linux.
const REFUSED = /Chromium sandboxing failed!|No usable sandbox!|Failed to move to new namespace/u;

/** Whether `error` says that a browser may not start with its protection. */
export function isNotRun(error) {
  return error?.code === NOT_RUN_CODE;
}

// Playwright starts Chromium without its sandbox unless it is told otherwise,
// so every start goes through here. The option comes last: no caller can turn
// it off. A start the machine refuses is named and never tried without it.
async function protectedStart(name, start, options) {
  const chromium = name === "chromium";
  try {
    return await start({ headless: true, env: hardenedChildEnvironment(), ...options, ...(chromium ? { chromiumSandbox: true } : {}) });
  } catch (error) {
    if (!chromium || !REFUSED.test(String(error?.message ?? error))) throw error;
    throw Object.assign(new Error(NOT_RUN, { cause: error }), { code: NOT_RUN_CODE });
  }
}

/** Start one headless engine with its protection. */
export function startBrowser(name, engine, options = {}) {
  return protectedStart(name, (given) => engine.launch(given), options);
}

/** Start one headless engine with its protection on the profile folder `profile`. */
export function startBrowserProfile(name, engine, profile, options = {}) {
  return protectedStart(name, (given) => engine.launchPersistentContext(profile, given), options);
}

/** The body of a test that starts a browser: it is skipped, with the reason, where the browser may not start protected. */
export function browserPart(body) {
  return async (context) => {
    try {
      await body(context);
    } catch (error) {
      if (!isNotRun(error)) throw error;
      context.skip(error.message);
    }
  };
}

/** Start one headless engine. `close` ends it and removes its data folder. */
export async function launchEngine(name, engine, platform = process.platform) {
  const folder = await mkdtemp(path.join(os.tmpdir(), `codeflow-portal-${name}-data-`));
  const remove = () => rm(folder, { recursive: true, force: true });
  try {
    const browser = await startBrowser(name, engine, { env: browserEnvironment(name, folder, platform) });
    return { browser, close: async () => { try { await browser.close(); } finally { await remove(); } } };
  } catch (error) {
    await remove();
    throw error;
  }
}
