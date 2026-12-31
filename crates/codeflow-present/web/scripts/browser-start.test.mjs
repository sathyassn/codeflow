import assert from "node:assert/strict";
import { mkdtemp, readFile, readdir, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

// TSK-1552 AC-2: a Firefox or WebKit start that fails or times out names the
// browser, its version, the Playwright build, the host system and the launch
// log, and still fails the check. The helper is loaded inside each test so
// the first test reports its own assertion even where the helper is absent.
const here = dirname(fileURLToPath(import.meta.url));
const helper = () => import("./browser-start.mjs");

const FIREFOX = "/cache/ms-playwright/firefox-1538/firefox/Nightly.app/Contents/MacOS/firefox";
const WEBKIT = "/cache/ms-playwright/webkit-2210/pw_run.sh";
const PLIST = "<plist><dict><key>ProductBuildVersion</key>\n\t<string>26B131</string>\n\t<key>ProductVersion</key>\n\t<string>27.2.1</string></dict></plist>";
const WEBKIT_INFO = "<plist version=\"1.0\"><dict>\n\t<key>CFBundleIdentifier</key>\n\t<string>com.apple.WebKit</string>\n\t<key>CFBundleShortVersionString</key>\n\t<string>626+</string>\n</dict></plist>";
const TIMEOUT ="browserType.launch: Timeout 180000ms exceeded.\nCall log:\n  - <launching> firefox -no-remote -headless\n  - <launched> pid=4242";
const FIREFOX_CLOSING = "This is a browser start failure before any page. One possible cause, on macOS 27 or later, is that the system protects the folder "
  + "~/Library/Application Support/Firefox and Firefox waits without end when it is refused there. The check gives it a folder of its own through "
  + "MOZ_APP_DATA and MOZ_LOCAL_APP_DATA: see whether both reached the browser. The launch log above names any other cause. The target fails.";

function files(entries) {
  return async (path) => {
    if (path in entries) return entries[path];
    throw Object.assign(new Error(`ENOENT: ${path}`), { code: "ENOENT" });
  };
}

function failingEngine(executable, failure, seen = []) {
  return {
    executablePath: () => executable,
    launch: async (...args) => { seen.push(args); throw failure; },
  };
}

function clock(...times) {
  return () => times.shift();
}

test("browser-check.mjs starts Firefox and WebKit through the start-failure message", async () => {
  const source = await readFile(join(here, "browser-check.mjs"), "utf8");
  assert.ok(
    source.includes('from "./browser-start.mjs"'),
    "browser-check.mjs launches Firefox and WebKit without the start-failure message, so a failed start ends in a bare timeout",
  );
  assert.ok(!/engine\.launch\(/u.test(source), "browser-check.mjs still calls engine.launch directly");
  assert.equal(source.split("launchOrExplain(name, engine, await engineOptions(name, browserHome))").length - 1, 2, "both engine launches use the start-failure message and this host's options");
  const conversation = await readFile(join(here, "conversation-browser-check.mjs"), "utf8");
  assert.ok(conversation.includes("...await engineOptions(engine,root)"), "conversation-browser-check.mjs starts Firefox without this host's options");
});

test("a Firefox start that times out names the browser, the build, the system and the launch log", async () => {
  const { launchOrExplain } = await helper();
  const seen = [];
  const cause = new Error(TIMEOUT);
  const host = {
    platform: "darwin",
    now: clock(1_000, 181_250),
    readText: files({
      "/cache/ms-playwright/firefox-1538/firefox/Nightly.app/Contents/Resources/application.ini": "[App]\nVendor=Mozilla\nVersion=153.0\nBuildID=20260722115600\n",
      "/System/Library/CoreServices/SystemVersion.plist": PLIST,
    }),
  };
  const error = await launchOrExplain("firefox", failingEngine(FIREFOX, cause, seen), undefined, host).then(
    () => assert.fail("a failed start returned a browser"),
    (thrown) => thrown,
  );
  assert.equal(
    error.message,
    "present-browser: Firefox 153.0 (Playwright build 1538) did not start on macOS 27.2.1 (26B131) within 180250 ms. "
      + `Playwright's launch log: ${TIMEOUT}. `
      + FIREFOX_CLOSING,
  );
  assert.equal(error.cause, cause, "the original launch error is kept as the cause");
  assert.deepEqual(seen, [[]], "the launch took no option the check did not give");
});

test("a Firefox that fails on an older macOS is not blamed on the folder macOS 27 protects", async () => {
  const { startFailureMessage } = await helper();
  const log = "browserType.launch: Executable doesn't exist at /cache/firefox";
  const text = await startFailureMessage("firefox", { executablePath: () => FIREFOX }, 3, new Error(log), {
    platform: "darwin",
    readText: files({ "/System/Library/CoreServices/SystemVersion.plist": PLIST.replace("27.2.1", "15.6").replace("26B131", "24G84") }),
  });
  assert.ok(text.includes(`did not start on macOS 15.6 (24G84) within 3 ms. Playwright's launch log: ${log}. `), text);
  assert.ok(!/known cause|the cause is/iu.test(text), text);
  assert.ok(text.includes("One possible cause, on macOS 27 or later, is "), text);
  assert.ok(text.includes("The launch log above names any other cause."), text);
});

test("a WebKit start that fails uses the same text, with the version from WebKit.framework", async () => {
  const { launchOrExplain } = await helper();
  const host = {
    platform: "darwin",
    now: clock(0, 42),
    readText: files({
      "/cache/ms-playwright/webkit-2210/WebKit.framework/Resources/Info.plist": WEBKIT_INFO,
      "/System/Library/CoreServices/SystemVersion.plist": PLIST,
    }),
  };
  await assert.rejects(
    launchOrExplain("webkit", failingEngine(WEBKIT, new Error("spawn ENOENT")), undefined, host),
    {
      message: "present-browser: WebKit 626+ (Playwright build 2210) did not start on macOS 27.2.1 (26B131) within 42 ms. "
        + "Playwright's launch log: spawn ENOENT. "
        + "This is a browser start failure before any page; the host or session is a known candidate, see TSK-348 AC-7. The target fails.",
    },
  );
});

test("a WebKit build without its Info.plist reads as version unknown", async () => {
  const { startFailureMessage } = await helper();
  const text = await startFailureMessage("webkit", { executablePath: () => WEBKIT }, 1, new Error("closed"), {
    platform: "darwin",
    readText: files({ "/System/Library/CoreServices/SystemVersion.plist": PLIST }),
  });
  assert.ok(text.startsWith("present-browser: WebKit version unknown (Playwright build 2210) did not start on macOS 27.2.1 (26B131) within 1 ms. "), text);
});

test("an executable path that is not a string reads as unknown and keeps the launch log and cause", async () => {
  const { launchOrExplain } = await helper();
  for (const malformed of [null, undefined, 42, { path: FIREFOX }, ""]) {
    const cause = new Error(TIMEOUT);
    const host = { platform: "darwin", now: clock(0, 7), readText: files({ "/System/Library/CoreServices/SystemVersion.plist": PLIST }) };
    const error = await launchOrExplain("firefox", failingEngine(malformed, cause), undefined, host).then(
      () => assert.fail("a failed start returned a browser"),
      (thrown) => thrown,
    );
    assert.equal(
      error.message,
      "present-browser: Firefox version unknown (Playwright build unknown) did not start on macOS 27.2.1 (26B131) within 7 ms. "
        + `Playwright's launch log: ${TIMEOUT}. `
        + FIREFOX_CLOSING,
      `executable path ${String(malformed)}`,
    );
    assert.equal(error.cause, cause, "the original launch error is kept as the cause");
  }
});

test("a stalled metadata read cannot hold back the launch error", async () => {
  const { launchOrExplain } = await helper();
  const cause = new Error(TIMEOUT);
  const host = { platform: "darwin", now: clock(0, 9), metadataLimitMs: 50, readText: () => new Promise(() => {}) };
  let timer;
  const stalled = Symbol("stalled");
  const outcome = await Promise.race([
    launchOrExplain("firefox", failingEngine(FIREFOX, cause), undefined, host).then(
      () => assert.fail("a failed start returned a browser"),
      (thrown) => thrown,
    ),
    new Promise((resolve) => { timer = setTimeout(() => resolve(stalled), 60_000); }),
  ]);
  clearTimeout(timer);
  assert.notEqual(outcome, stalled, "the launch error waited on a stalled metadata read");
  assert.equal(
    outcome.message,
    "present-browser: Firefox version unknown (Playwright build 1538) did not start on macOS (version unknown) within 9 ms. "
      + `Playwright's launch log: ${TIMEOUT}. `
      + FIREFOX_CLOSING,
  );
  assert.equal(outcome.cause, cause, "the original launch error is kept as the cause");
});

test("a failure while building the message still throws the engine, the launch log and the cause", async () => {
  const { launchOrExplain } = await helper();
  const cause = new Error(TIMEOUT);
  const host = {
    platform: "linux",
    now: clock(0, 11),
    osType: () => { throw new Error("os type unavailable"); },
    osRelease: () => "6.8.0",
    readText: files({}),
  };
  const error = await launchOrExplain("webkit", failingEngine(WEBKIT, cause), undefined, host).then(
    () => assert.fail("a failed start returned a browser"),
    (thrown) => thrown,
  );
  assert.equal(
    error.message,
    "present-browser: WebKit did not start within 11 ms; its version and the host details could not be read (os type unavailable). "
      + `Playwright's launch log: ${TIMEOUT}. `
      + "This is a browser start failure before any page; the host or session is a known candidate, see TSK-348 AC-7. The target fails.",
  );
  assert.equal(error.cause, cause, "the original launch error is kept as the cause");
});

test("browser-check.mjs runs its cleanup through cleanUpAfter, so a cleanup failure cannot replace a start failure", async () => {
  const source = await readFile(join(here, "browser-check.mjs"), "utf8");
  assert.ok(
    source.includes("await cleanUpAfter(checkOutcome, async () => {"),
    "browser-check.mjs cleans up in a bare finally, so a cleanup failure replaces a Firefox or WebKit start failure",
  );
  assert.ok(!source.includes('} finally {\n  await closeOwned("chromium", browser);'), "the cleanup still runs in a bare finally");
});

test("a cleanup failure after a check failure keeps the check failure first and names both", async () => {
  const { cleanUpAfter } = await helper();
  assert.equal(typeof cleanUpAfter, "function", "browser-start.mjs has no cleanup helper, so a cleanup failure replaces the start failure");
  const startFailure = new Error("present-browser: Firefox 153.0 (Playwright build 1538) did not start");
  const cleanupFailure = new Error("chromium: its profile outlived the browser: playwright_chromiumdev_profile-x");
  const error = await cleanUpAfter({ failed: true, error: startFailure }, async () => { throw cleanupFailure; }).then(
    () => assert.fail("a failed check passed"),
    (thrown) => thrown,
  );
  assert.ok(error instanceof AggregateError, "both failures are kept");
  assert.deepEqual(error.errors, [startFailure, cleanupFailure], "the start failure comes first");
  assert.equal(error.cause, startFailure);
  assert.equal(
    error.message,
    "present-browser: Firefox 153.0 (Playwright build 1538) did not start\nThe cleanup after it also failed: chromium: its profile outlived the browser: playwright_chromiumdev_profile-x",
  );
});

test("the cleanup helper still fails on either failure alone and passes when both succeed", async () => {
  const { cleanUpAfter } = await helper();
  assert.equal(typeof cleanUpAfter, "function", "browser-start.mjs has no cleanup helper");
  const startFailure = new Error("start failed");
  const cleanupFailure = new Error("close failed");
  let cleaned = 0;
  await assert.rejects(cleanUpAfter({ failed: true, error: startFailure }, async () => { cleaned += 1; }), (thrown) => thrown === startFailure);
  await assert.rejects(cleanUpAfter({ failed: false, error: undefined }, async () => { throw cleanupFailure; }), (thrown) => thrown === cleanupFailure);
  assert.equal(await cleanUpAfter({ failed: false, error: undefined }, async () => { cleaned += 1; }), undefined);
  assert.equal(cleaned, 2, "the cleanup runs in every case");
});

test("on a host other than macOS the message names the system type and release", async () => {
  const { startFailureMessage } = await helper();
  const text = await startFailureMessage("firefox", { executablePath: () => "/pw/firefox-1538/firefox/firefox" }, 5, new Error("closed"), {
    platform: "linux",
    osType: () => "Linux",
    osRelease: () => "6.8.0",
    readText: files({ "/pw/firefox-1538/firefox/application.ini": "Version=153.0\n" }),
  });
  assert.ok(text.startsWith("present-browser: Firefox 153.0 (Playwright build 1538) did not start on Linux 6.8.0 within 5 ms. "), text);
});

test("a start that succeeds returns the browser and passes the options through unchanged", async () => {
  const { launchOrExplain } = await helper();
  const browser = { name: "stub browser" };
  const seen = [];
  const engine = { executablePath: () => FIREFOX, launch: async (...args) => { seen.push(args); return browser; } };
  assert.equal(await launchOrExplain("firefox", engine), browser);
  const options = { headless: true };
  assert.equal(await launchOrExplain("firefox", engine, options), browser);
  assert.deepEqual(seen, [[], [options]]);
  assert.equal(seen[1][0], options, "the options object is passed as given");
});

test("Firefox on macOS starts with an empty data folder inside the check's own folder", async () => {
  const { engineOptions } = await helper();
  assert.equal(typeof engineOptions, "function", "Firefox starts in ~/Library/Application Support/Firefox, which macOS 27 protects");
  const home = await mkdtemp(join(tmpdir(), "cf-present-engine-options-"));
  try {
    const { env, ...rest } = await engineOptions("firefox", home, "darwin");
    assert.deepEqual(rest, {}, "nothing but the environment changes");
    assert.equal(dirname(env.MOZ_APP_DATA), home);
    assert.equal(env.MOZ_LOCAL_APP_DATA, env.MOZ_APP_DATA);
    assert.deepEqual(await readdir(env.MOZ_APP_DATA), []);
    assert.equal(env.PATH, process.env.PATH, "the rest of the environment stays");
    for (const [name, platform] of [["firefox", "linux"], ["firefox", "win32"], ["webkit", "darwin"], ["chromium", "darwin"]]) {
      assert.equal(await engineOptions(name, home, platform), undefined, `${name} on ${platform}`);
    }
    assert.equal((await readdir(home)).length, 1);
  } finally {
    await rm(home, { recursive: true, force: true });
  }
});

function namedEngine(name, start) {
  return { name: () => name, launch: start, launchPersistentContext: (profile, options) => start({ profile, ...options }) };
}

// The process a check runs in, as far as the ending needs it.
function fakeHost() {
  const written = [];
  const host = {
    once: (event, listener) => { host.event = event; host.end = listener; },
    stdout: { write: (text) => written.push(["out", text]) },
    stderr: { write: (text) => written.push(["err", text]) },
    exit: (code) => written.push(["exit", code]),
    written,
  };
  return host;
}

test("Chrome starts with its protection, whatever a caller asks for", async () => {
  const { startBrowser, startBrowserProfile, launchOrExplain } = await helper();
  const seen = [];
  const engine = (name) => namedEngine(name, async (options) => { seen.push(options); return name; });
  assert.equal(await startBrowser(engine("chromium"), { executablePath: "/chrome", chromiumSandbox: null }), "chromium");
  await startBrowserProfile(engine("chromium"), "/profile", { args: ["--no-first-run"] });
  await startBrowserProfile(engine("webkit"), "/profile", {});
  assert.deepEqual(seen, [
    { headless: true, executablePath: "/chrome", chromiumSandbox: true },
    { profile: "/profile", headless: true, args: ["--no-first-run"], chromiumSandbox: true },
    { profile: "/profile", headless: true },
  ]);
  await assert.rejects(launchOrExplain("chromium", engine("chromium")), /with its protection/u);
  assert.equal(seen.length, 3);
});

test("a machine that refuses the protection ends the check as not run, never with a second start", async () => {
  const { isNotRun, notRunLine, NOT_RUN, NOT_RUN_EXIT, startBrowser } = await helper();
  let starts = 0;
  const failing = (name, message) => namedEngine(name, async () => { starts += 1; throw new Error(message); });
  for (const message of ["Browser logs:\n\nChromium sandboxing failed!\n===", "FATAL: No usable sandbox!", "Failed to move to new namespace: Operation not permitted"]) {
    starts = 0;
    const host = fakeHost();
    const error = await startBrowser(failing("chromium", message), {}, host).then(() => assert.fail("must reject"), (reason) => reason);
    assert.ok(isNotRun(error) && error.message === NOT_RUN && error.cause.message === message);
    assert.equal(starts, 1, message);
    assert.equal(host.event, "uncaughtException");
    host.end(error);
    assert.deepEqual(host.written, [["out", notRunLine(["Chrome"])], ["exit", NOT_RUN_EXIT]]);
  }
  assert.equal(notRunLine(["chrome 375px", "chrome 1280px"], 4), `cf-present browser check is not complete, 4 passed, 2 not run (chrome 375px, chrome 1280px: ${NOT_RUN})\n`);
  assert.ok(![0, 1].includes(NOT_RUN_EXIT));

  // Another start failure stays a failure and leaves the process alone.
  for (const [name, message] of [["chromium", "Timeout 180000ms exceeded."], ["firefox", "No usable sandbox!"]]) {
    const host = fakeHost();
    await assert.rejects(startBrowser(failing(name, message), {}, host), (error) => !isNotRun(error) && error.message === message);
    assert.equal(host.event, undefined);
  }
  // So does a cleanup that fails after the refusal: both errors are printed.
  const host = fakeHost();
  const refused = await startBrowser(failing("chromium", "No usable sandbox!"), {}, host).catch((error) => error);
  host.end(new AggregateError([refused, new Error("folder left behind")], "cleanup failed"));
  assert.match(host.written[0][1], /cleanup failed[\s\S]*not run[\s\S]*folder left behind/u);
  assert.deepEqual(host.written.slice(1), [["exit", 1]]);
});

// A test browser without its protection must not come back. Only a package's
// helper may start one, and no test program, target or workflow names a way to
// switch the protection off. `ui/skill/scripts/test_behaviour.py` ships an
// option of that name for its users; nothing here may pass it. The programs
// under `docs/verification` are the evidence of closed tasks and never run.
test("only the helpers start a browser, and nothing switches the protection off", async () => {
  const repo = join(here, "../../../..");
  const words = [["--no", "sandbox"], ["--disable", "setuid", "sandbox"], ["--disable", "namespace", "sandbox"]].map((parts) => parts.join("-"));
  const start = /\.(?:launch|launchPersistentContext|launchServer)\s*\(/u;
  const helpers = new Set(["crates/codeflow-present/web/scripts/browser-start.mjs", "assets/docs-portal/starter/scripts/process-environment.mjs", "docs-portal/scripts/process-environment.mjs"]);
  const own = "ui/skill/scripts/test_behaviour.py";
  const files = [".codeflow/test-config.json", "crates/codeflow-present/web/package.json", "docs-portal/package.json", "assets/docs-portal/starter/package.json"];
  for (const folder of [
    "crates/codeflow-present/web/scripts", "crates/codeflow-present/src", "crates/codeflow-present/tests", "crates/codeflow-cli/tests",
    "assets/docs-portal/starter/scripts", "assets/docs-portal/starter/tests", "docs-portal/scripts", "docs-portal/tests",
    "scripts", "evals/model-artifacts", "ui/skill/scripts", ".github/workflows",
  ]) {
    for (const entry of await readdir(join(repo, folder), { withFileTypes: true })) {
      if (entry.isFile() && /\.(?:[cm]?[jt]s|py|sh|rs|ya?ml)$/u.test(entry.name)) files.push(`${folder}/${entry.name}`);
    }
  }
  assert.ok(files.includes(own) && [...helpers].every((name) => files.includes(name)), "the search lost a folder");
  const found = [];
  for (const file of files) {
    const source = await readFile(join(repo, file), "utf8");
    if (file !== own && (words.some((word) => source.includes(word)) || /chromiumSandbox["']?\s*:\s*false/u.test(source))) found.push(`${file} switches the protection off`);
    if (/js$/u.test(file) && !helpers.has(file) && start.test(source)) found.push(`${file} starts a browser past the helper`);
  }
  assert.deepEqual(found, []);
});
