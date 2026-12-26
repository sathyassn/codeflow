// One folder can have two names. Windows keeps a short form beside the long one
// (`C:\Users\RUNNER~1` for `C:\Users\runneradmin`), and a project may be opened
// through either. The adapter must know its own portal by both.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync } from "node:fs";
import { appendFile, cp, readFile, realpath, rm, symlink, unlink, writeFile } from "node:fs/promises";
import path from "node:path";
import test from "node:test";
import { commitFixture, portalFixture, starterRoot } from "./portal-fixture.mjs";

// Windows can hold a fixture briefly after a child exits; retry busy removals.
const treeRemoval = { recursive: true, force: true, maxRetries: 10, retryDelay: 100 };
const RUNTIME = [".gitignore", ".node-version", "astro.config.mjs", "package.json", "package-lock.json", "scripts", "src", "public", "tsconfig.json"];

// A complete project whose portal is its own, under its long name.
async function project() {
  const root = await realpath(await portalFixture());
  try {
    for (const item of RUNTIME) await cp(path.join(starterRoot, item), path.join(root, item), { recursive: true });
    await writeFile(path.join(root, "docs/product.md"), "# Product\n");
    commitFixture(root, "add the runtime and a page");
    await symlink(path.join(starterRoot, "node_modules"), path.join(root, "node_modules"), "junction");
    return root;
  } catch (error) {
    await rm(root, treeRemoval);
    throw error;
  }
}

// The absolute path matters: a relative one is resolved against the child's
// working directory, whose name some systems turn into the long one first.
function startThrough(name, nodeFlags = []) {
  return spawnSync(process.execPath, [...nodeFlags, path.join(name, "scripts/adapter.mjs")], { cwd: name, encoding: "utf8" });
}

async function assertKnowsItsPortal(root, name, nodeFlags) {
  const accepted = startThrough(name, nodeFlags);
  assert.equal(accepted.status, 0, accepted.stderr);
  assert.deepEqual(await readFile(path.join(root, "public/favicon.svg")), await readFile(path.join(starterRoot, "public/favicon.svg")));

  // Knowing the portal as its own also means checking its runtime: a changed
  // file is refused under this name as under the long one.
  await appendFile(path.join(root, "astro.config.mjs"), "\n// not committed\n");
  for (const [start, flags] of [[root, []], [name, nodeFlags]]) {
    const refused = startThrough(start, flags);
    assert.notEqual(refused.status, 0, `${start} accepted a changed runtime file`);
    assert.match(refused.stderr, /configured portal input must match HEAD exactly: astro\.config\.mjs/);
  }
}

test("the adapter accepts its portal through the Windows short folder name", { skip: process.platform !== "win32" }, async (t) => {
  const root = await project();
  try {
    // `%~sI` is the short form; cmd.exe needs the quotes exactly as written.
    const asked = spawnSync("cmd.exe", ["/d", "/s", "/c", `"for %I in ("${root}") do @echo %~sI"`], { encoding: "utf8", windowsVerbatimArguments: true });
    assert.equal(asked.status, 0, asked.stderr);
    const short = asked.stdout.trim();
    if (short.toLowerCase() === root.toLowerCase()) return t.skip("this drive keeps no short names");
    assert.match(short, /~/);
    assert.equal((await realpath(short)).toLowerCase(), root.toLowerCase());
    await assertKnowsItsPortal(root, short);
  } finally { await rm(root, treeRemoval); }
});

test("the adapter accepts its portal through another spelling of the folder name", { skip: process.platform !== "darwin" }, async (t) => {
  const root = await project();
  try {
    const other = path.join(path.dirname(root), path.basename(root).toUpperCase());
    if (!existsSync(other)) return t.skip("this drive tells upper and lower case apart");
    await assertKnowsItsPortal(root, other);
  } finally { await rm(root, treeRemoval); }
});

// A link is a second name on every system. Node resolves the link of a started
// script by itself, so the flag is what keeps this name, as Windows keeps the
// short form without any flag.
test("the adapter accepts its portal through a linked folder", async () => {
  const root = await project();
  const linked = `${root}-linked`;
  try {
    await symlink(root, linked, "junction");
    await assertKnowsItsPortal(root, linked, ["--preserve-symlinks-main"]);
  } finally {
    await unlink(linked).catch(() => {});
    await rm(root, treeRemoval);
  }
});
