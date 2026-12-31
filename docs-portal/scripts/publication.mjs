import { createHash, randomBytes } from "node:crypto";
import { constants as fsConstants } from "node:fs";
import { link, lstat, mkdir, open, readdir, realpath, rename, rm } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { pathToFileURL } from "node:url";
import { Worker } from "node:worker_threads";
import { gunzipSync } from "node:zlib";
import { compareDeterministicText, portablePathKey, safeRelative, sha256 } from "./lib.mjs";
import { hardenedChildEnvironment } from "./process-environment.mjs";

const PUBLICATION_LIVE_PATHS = new Set([".portal/generated", "src/content/docs", "public"]);
const COMMITTED_FILE_MODES = new Set([0o644, 0o755]);
const RESERVED_PUBLIC_FILES = new Set(["llms.txt"]);
const RESERVED_PUBLIC_PREFIXES = ["markdown", "media"];
const MAX_PRESERVED_UNKNOWN_BYTES = 64 * 1024 * 1024;
const MAX_PRESERVED_UNKNOWN_FILES = 10_000;
const MAX_PRESERVED_UNKNOWN_ENTRIES = 10_000;
const MAX_PRESERVED_UNKNOWN_DEPTH = 32;
const PUBLICATION_LEASE_MAX_AGE_MS = 30 * 60 * 1000;
const WORKFLOW_LEASE_MAX_AGE_MS = 4 * 60 * 60 * 1000;
const INCOMPLETE_WORKFLOW_LEASE_MAX_AGE_MS = 5_000;

export async function withWorkflowLease(portalRoot, action, testHooks = {}) {
  if (typeof action !== "function") throw new Error("workflow lease action must be a function");
  if (!testHooks || typeof testHooks !== "object" || Array.isArray(testHooks)
    || Object.keys(testHooks).some((key) => !["afterCandidateReady", "afterClaimMoved", "afterClaimPublished", "afterRecoverySnapshot", "afterStaleRename", "beforeClaimRetirement", "probeProcess"].includes(key))
    || Object.values(testHooks).some((hook) => hook !== undefined && typeof hook !== "function")) {
    throw new Error("workflow lease testHooks are invalid");
  }
  await assertNoSymlink(portalRoot, ".portal");
  const portalDirectory = path.join(portalRoot, ".portal");
  const claim = path.join(portalDirectory, "workflow.lock");
  await mkdir(portalDirectory, { recursive: true });
  await recoverWorkflowLeaseDebris(portalDirectory, testHooks);
  let lease;
  for (let attempt = 0; attempt < 8; attempt += 1) {
    const now = Date.now();
    lease = {
      schema_version: 1,
      token: randomBytes(24).toString("hex"),
      created_at_ms: now,
      heartbeat_at_ms: now,
      owner: { pid: process.pid, host: os.hostname(), writers: [], starting: 0, groups: process.platform !== "win32" },
    };
    const candidate = path.join(portalDirectory, `.workflow-lock-candidate-${lease.token}`);
    try {
      await mkdir(candidate, { mode: 0o700 });
      await writeDurableJson(path.join(candidate, "owner.json"), lease, { exclusive: true });
      await syncDirectory(portalDirectory);
      if (testHooks.afterCandidateReady) await testHooks.afterCandidateReady(candidate, structuredClone(lease));
      await link(path.join(candidate, "owner.json"), claim);
      await syncDirectory(portalDirectory);
      if (testHooks.afterClaimPublished) await testHooks.afterClaimPublished(candidate, structuredClone(lease));
      break;
    } catch (error) {
      if (error?.code === "ENOENT") continue;
      if (error?.code !== "EEXIST") throw error;
      await removeVerifiedWorkflowDirectory(candidate, lease.token);
      let existing;
      // A holder reclaimed or released since the failed link is gone, or is
      // being removed while it is read: take another attempt instead of
      // failing the contender. An unreadable holder that is still the claim
      // stays an error.
      const seen = await currentWorkflowClaimToken(portalDirectory).catch(() => undefined);
      try { existing = await readWorkflowLeaseClaimIdentity(portalDirectory, claim); }
      catch (readError) {
        const now = await currentWorkflowClaimToken(portalDirectory).catch(() => undefined);
        if (readError?.code === "ENOENT" || (seen !== undefined && now !== undefined && now !== seen)) continue;
        throw readError;
      }
      const owner = await workflowOwnerVerdict(portalDirectory, existing.lease, testHooks.probeProcess ?? probeProcess);
      if (owner.state === "gone") continue;
      if (owner.state === "unstable") {
        throw new Error("portal build/check workflow already in progress (its owner record kept changing, so no stable proof of exit exists; retry, or remove .portal/workflow.lock once no portal process runs)");
      }
      // The decision rests on the lease the verdict was settled on, not the first read.
      const decided = owner.lease ?? existing.lease;
      if (owner.state === "dead") {
        const age = Math.max(0, Math.round((Date.now() - decided.created_at_ms) / 1000));
        process.stderr.write(`portal workflow lease owner (process ${decided.owner.pid} on ${decided.owner.host}) has exited with no writer running; reclaiming its ${age}s old lease\n`);
      } else if (owner.state === "live") {
        // Proven liveness blocks whatever the lease age.
        throw new Error(`portal build/check workflow already in progress (live process ids: ${owner.live.join(", ")})`);
      } else if (Date.now() - decided.heartbeat_at_ms <= WORKFLOW_LEASE_MAX_AGE_MS) {
        const starting = owner.starting || owner.untracked
          ? ` (its owner exited while starting a writer, or workers a writer left behind cannot be seen here, so a running writer cannot be ruled out; wait for the lease to expire, or remove .portal/workflow.lock once no portal process runs)`
          : "";
        throw new Error(`portal build/check workflow already in progress${starting}`);
      }
      let stale;
      // A claim another contender retired first can vanish while it is being
      // verified (Windows reports it so): the race is lost, not an error.
      try { stale = await retireWorkflowClaim(portalDirectory, claim, existing.claim, "reclaim", testHooks); }
      catch (retireError) {
        if (retireError?.code === "CODEFLOW_WORKFLOW_CLAIM_QUARANTINED" && retireError.disappeared === true) continue;
        throw retireError;
      }
      if (stale === null) continue;
      if (testHooks.afterStaleRename) await testHooks.afterStaleRename(stale, structuredClone(existing.lease));
      await removeVerifiedWorkflowClaim(stale, existing.lease.token);
      await removeVerifiedWorkflowDirectory(workflowCandidate(portalDirectory, existing.lease.token), existing.lease.token);
    }
  }
  const acquired = lease !== undefined
    && await readWorkflowLeaseClaim(portalDirectory, claim).then((current) => current.token === lease.token, () => false);
  if (!acquired) {
    if (lease !== undefined) await repairFailedWorkflowCreator(portalDirectory, claim, lease.token, testHooks);
    throw new Error("could not acquire portal build/check workflow lease");
  }
  let heartbeatError = null;
  let leaseWrite = Promise.resolve();
  // Every write of the lease record is serialized here: the heartbeat and the
  // writer list share one file. Heartbeat failures are kept and rethrown when
  // the action ends; a writer update reports its own failure to its caller.
  const persist = () => {
    const write = leaseWrite.then(async () => {
      const current = await readWorkflowLeaseClaim(portalDirectory, claim);
      if (current.token !== lease.token) throw new Error("portal workflow lease was lost");
      await writeDurableJson(path.join(workflowCandidate(portalDirectory, lease.token), "owner.json"), lease);
    });
    leaseWrite = write.catch(() => {});
    return write;
  };
  const heartbeat = setInterval(() => {
    // A wall clock that moved back must not write a heartbeat older than the
    // lease itself, which the lease reader would reject.
    lease.heartbeat_at_ms = Math.max(Date.now(), lease.created_at_ms);
    persist().catch((error) => { heartbeatError = error; });
  }, 30_000);
  heartbeat.unref();
  // The coordinator records each writer it starts, so a contender can tell a
  // coordinator that died from a workflow that has stopped writing.
  let keepLease = false;
  const writers = {
    // A writer that could not be proven stopped keeps the lease: it is not
    // released when the workflow ends, so the record keeps naming that writer.
    keepLease() { keepLease = true; },
    // Recorded and durable before a writer is spawned: a coordinator killed
    // between the spawn and the record leaves a marker, not a silent gap.
    beginWriter() {
      lease.owner.starting += 1;
      return persist().catch((error) => { lease.owner.starting -= 1; throw error; });
    },
    abandonWriter() {
      lease.owner.starting = Math.max(0, lease.owner.starting - 1);
      return persist();
    },
    recordWriter(pid) {
      if (!Number.isSafeInteger(pid) || pid < 1) return writers.abandonWriter();
      if (!lease.owner.writers.includes(pid)) lease.owner.writers.push(pid);
      lease.owner.starting = Math.max(0, lease.owner.starting - 1);
      return persist();
    },
    forgetWriter(pid) {
      lease.owner.writers = lease.owner.writers.filter((recorded) => recorded !== pid);
      return persist().catch(() => {});
    },
  };
  try {
    const result = await action(writers);
    if (heartbeatError) throw heartbeatError;
    return result;
  } finally {
    clearInterval(heartbeat);
    await leaseWrite;
    if (!keepLease) await releaseWorkflowLease(portalDirectory, claim, lease, testHooks);
  }
}

// Decides whether the workflow that holds a lease has stopped: its coordinator
// and every writer it recorded, each writer with the process group it leads
// (so workers a writer leaves behind count). "dead" means all are gone, "live"
// means one runs, and "unknown" covers a lease with no owner, another host, a
// writer that was being started, or a check that cannot answer. A reused
// process id reads as live, which blocks.
async function judgeWorkflowOwner(lease, probe) {
  const owner = { ...lease.owner, starting: lease.owner?.starting ?? 0 };
  if (lease.owner === undefined || owner.host !== os.hostname()) return { state: "unknown", live: [], starting: false };
  const live = [];
  let undecided = false;
  // Group members are only visible when the lease says each writer led a group.
  const grouped = owner.groups === true && process.platform !== "win32";
  const check = async (pid, isWriter) => {
    const state = pid === process.pid ? "live" : await probe(pid);
    if (state === "live") { live.push(String(pid)); return; }
    const group = isWriter && grouped ? await probe(-pid) : "dead";
    if (group === "live") live.push(`group ${pid}`);
    else if (state !== "dead" || group !== "dead") undecided = true;
  };
  await check(owner.pid, false);
  for (const pid of owner.writers) await check(pid, true);
  if (live.length > 0) return { state: "live", live, starting: false };
  const starting = owner.starting > 0;
  // Without groups the workers a writer left behind cannot be seen, so a
  // recorded writer that is gone proves nothing about them.
  const untracked = owner.writers.length > 0 && !grouped;
  return { state: undecided || starting || untracked ? "unknown" : "dead", live, starting, untracked };
}

// A verdict that allows a reclaim, a dead owner or an expired unknown one, is
// final only against the owner's last record: a coordinator can record a
// writer after the contender read the lease and die before it probes. Nothing
// of such an owner runs, so its record cannot change; it is read again and
// judged again until it stops changing. A record that never settles is no proof.
async function workflowOwnerVerdict(portalDirectory, lease, probe, { restoring = false } = {}) {
  let judged = lease;
  for (let round = 0; round < 5; round += 1) {
    const verdict = await judgeWorkflowOwner(judged, probe);
    if (verdict.state === "live") return verdict;
    let final;
    try { final = await readWorkflowLeaseDirectory(workflowCandidate(portalDirectory, judged.token)); }
    catch (error) {
      // The holder was reclaimed or released while it was read: not a proof either way.
      // Restoring a displaced holder: its claim is absent because this contender
      // moved it, so a different or missing claim says nothing about the owner.
      // Only a candidate proven absent counts; any other read error stops the
      // restoration with the holder still recoverable.
      if (error?.code === "ENOENT") return { state: "gone", live: [], starting: false };
      if (!restoring) {
        const now = await currentWorkflowClaimToken(portalDirectory).catch(() => undefined);
        if (now !== undefined && now !== judged.token) return { state: "gone", live: [], starting: false };
      }
      throw error;
    }
    // Every field the decision uses must hold still, the heartbeat included.
    if (final.token === judged.token && JSON.stringify(final.owner) === JSON.stringify(judged.owner) && final.heartbeat_at_ms === judged.heartbeat_at_ms) return { ...verdict, lease: final };
    judged = final;
  }
  return { state: "unstable", live: [], starting: false };
}

function probeProcess(pid) {
  try { process.kill(pid, 0); return "live"; }
  catch (error) { return error?.code === "ESRCH" ? "dead" : "unknown"; }
}

async function readWorkflowLeaseDirectory(directory) {
  return (await readWorkflowLeaseDirectoryIdentity(directory)).lease;
}

async function readWorkflowLeaseDirectoryIdentity(directory) {
  const before = await lstat(directory, { bigint: true });
  if (before.isSymbolicLink() || !before.isDirectory()) throw new Error("unsafe portal workflow lease");
  const owner = path.join(directory, "owner.json");
  const value = JSON.parse(await readBoundedRegularFile(owner, 4096, "portal workflow lease owner"));
  validateWorkflowLease(value);
  const after = await lstat(directory, { bigint: true });
  if (after.isSymbolicLink() || !after.isDirectory() || !sameFile(before, after)) throw new Error("portal workflow lease directory changed while it was being verified");
  return { lease: value, stat: after };
}

async function readWorkflowLeaseClaim(portalDirectory, claim) {
  return (await readWorkflowLeaseClaimIdentity(portalDirectory, claim)).lease;
}

async function readWorkflowLeaseClaimIdentity(portalDirectory, claim) {
  const claimed = await readWorkflowClaimIdentity(claim, "portal workflow lease claim");
  const current = await readWorkflowLeaseDirectory(workflowCandidate(portalDirectory, claimed.lease.token));
  if (current.token !== claimed.lease.token) throw new Error("portal workflow lease claim identity does not match");
  return { lease: current, claim: claimed };
}

async function readWorkflowClaim(claim, label) {
  const value = JSON.parse(await readBoundedRegularFile(claim, 4096, label));
  validateWorkflowLease(value);
  return value;
}

async function readWorkflowClaimIdentity(claim, label) {
  const before = await lstat(claim, { bigint: true });
  if (before.isSymbolicLink() || !before.isFile()) throw new Error(`${label} is not a stable regular file`);
  const lease = await readWorkflowClaim(claim, label);
  const after = await lstat(claim, { bigint: true });
  if (after.isSymbolicLink() || !after.isFile() || !sameFile(before, after)) throw new Error(`${label} changed while it was being identified`);
  return { lease, stat: after };
}

async function currentWorkflowClaimToken(portalDirectory) {
  try { return (await readWorkflowClaim(path.join(portalDirectory, "workflow.lock"), "portal workflow lease claim")).token; }
  catch (error) { if (error?.code === "ENOENT") return null; throw error; }
}

async function releaseWorkflowLease(portalDirectory, claim, lease, testHooks) {
  await removeVerifiedWorkflowDirectory(workflowCandidate(portalDirectory, lease.token), lease.token);
  let current;
  try { current = await readWorkflowClaimIdentity(claim, "portal workflow lease release claim"); }
  catch (error) { if (error?.code === "ENOENT") return; throw error; }
  if (current.lease.token !== lease.token) return;
  const released = await retireWorkflowClaim(portalDirectory, claim, current, "release", testHooks);
  if (released === null) return;
  await removeVerifiedWorkflowClaim(released, lease.token);
}

async function removeVerifiedWorkflowDirectory(directory, expectedToken) {
  let current;
  try { current = await readWorkflowLeaseDirectory(directory); }
  catch (error) { if (error?.code === "ENOENT") return; throw error; }
  if (current.token !== expectedToken || !path.basename(directory).endsWith(`-${expectedToken}`)) {
    throw new Error("portal workflow lease cleanup identity does not match");
  }
  await rm(directory, { recursive: true });
  await syncDirectory(path.dirname(directory));
}

async function removeVerifiedWorkflowClaim(claim, expectedToken) {
  let lease;
  try { lease = await readWorkflowClaim(claim, "portal workflow lease cleanup claim"); }
  catch (error) { if (error?.code === "ENOENT") return; throw error; }
  const cleanupName = new RegExp(`^\\.workflow-lock-(?:failed|reclaim|release)-${expectedToken}(?:-[a-f0-9]{24})?\\.json$`);
  if (lease.token !== expectedToken || !cleanupName.test(path.basename(claim))) throw new Error("portal workflow lease cleanup claim identity does not match");
  await rm(claim);
  await syncDirectory(path.dirname(claim));
}

function workflowCandidate(portalDirectory, token) {
  return path.join(portalDirectory, `.workflow-lock-candidate-${token}`);
}

async function repairFailedWorkflowCreator(portalDirectory, claim, token, testHooks) {
  let claimed = null;
  try { claimed = await readWorkflowClaimIdentity(claim, "portal workflow lease failed-creator claim"); }
  catch (error) { if (error?.code !== "ENOENT") throw error; }
  if (claimed?.lease.token === token) {
    const failed = await retireWorkflowClaim(portalDirectory, claim, claimed, "failed", testHooks);
    if (failed !== null) await removeVerifiedWorkflowClaim(failed, token);
  }
  await removeVerifiedWorkflowDirectory(workflowCandidate(portalDirectory, token), token);
  await recoverQuarantinedWorkflowCandidate(portalDirectory, token);
}

async function retireWorkflowClaim(portalDirectory, claim, expected, reason, testHooks = {}) {
  if (testHooks.beforeClaimRetirement) await testHooks.beforeClaimRetirement({ reason, expected: structuredClone(expected.lease) });
  const retired = path.join(portalDirectory, `.workflow-lock-${reason}-${expected.lease.token}-${randomBytes(12).toString("hex")}.json`);
  try { await rename(claim, retired); }
  catch (error) { if (error?.code === "ENOENT") return null; throw error; }
  await syncDirectory(portalDirectory);
  if (testHooks.afterClaimMoved) await testHooks.afterClaimMoved({ reason, retired, expected: structuredClone(expected.lease) });
  let moved;
  try { moved = await readWorkflowClaimIdentity(retired, "portal workflow retired claim"); }
  catch (error) {
    throw await quarantineSuspectWorkflowClaim(portalDirectory, retired, expected.lease.token, error);
  }
  if (moved.lease.token === expected.lease.token && sameFile(moved.stat, expected.stat)) return retired;
  if (moved.lease.token === expected.lease.token) {
    throw await quarantineSuspectWorkflowClaim(portalDirectory, retired, expected.lease.token,
      new Error("portal workflow retired claim inode does not match the expected owner"));
  }
  await restoreDisplacedWorkflowClaim(portalDirectory, claim, retired, moved, testHooks.probeProcess ?? probeProcess);
  return null;
}

async function quarantineSuspectWorkflowClaim(portalDirectory, retired, expectedToken, cause) {
  const suspect = path.join(portalDirectory, `.workflow-lock-suspect-${expectedToken}-${randomBytes(12).toString("hex")}`);
  let quarantined = false;
  try {
    await rename(retired, suspect);
    await syncDirectory(portalDirectory);
    quarantined = true;
  } catch (error) { if (error?.code !== "ENOENT") throw error; }
  const detail = quarantined ? `quarantined as ${path.basename(suspect)}` : "disappeared before quarantine";
  const error = new Error(`portal workflow retired claim failed identity verification and was not restored; ${detail}`, { cause });
  error.code = "CODEFLOW_WORKFLOW_CLAIM_QUARANTINED";
  error.disappeared = !quarantined;
  return error;
}

async function restoreDisplacedWorkflowClaim(portalDirectory, claim, retired, moved, probe = probeProcess) {
  const candidateBefore = await liveWorkflowCandidateIdentity(portalDirectory, moved.lease.token, probe);
  if (candidateBefore === null) {
    await removeMovedWorkflowClaim(retired, moved);
    return false;
  }
  try {
    await link(retired, claim);
    await syncDirectory(portalDirectory);
  } catch (error) {
    if (error?.code !== "EEXIST") throw error;
    const current = await readWorkflowClaimIdentity(claim, "portal workflow replacement claim");
    if (current.lease.token !== moved.lease.token || !sameFile(current.stat, moved.stat)) return false;
  }
  const candidateAfter = await liveWorkflowCandidateIdentity(portalDirectory, moved.lease.token, probe);
  if (candidateAfter !== null && sameFile(candidateBefore.stat, candidateAfter.stat)) {
    await removeMovedWorkflowClaim(retired, moved);
    return true;
  }
  await removeLiveWorkflowClaimIdentity(portalDirectory, claim, moved, probe);
  await removeMovedWorkflowClaim(retired, moved);
  return false;
}

// A displaced holder is kept unless it is proven gone. The owner is judged with
// the same settle-and-rejudge loop as the main path, and expiry uses the lease
// that settled, so a heartbeat that became durable during the probe counts. A
// holder whose record cannot be settled is kept.
async function liveWorkflowCandidateIdentity(portalDirectory, token, probe = probeProcess) {
  try {
    const candidate = await readWorkflowLeaseDirectoryIdentity(workflowCandidate(portalDirectory, token));
    if (candidate.lease.token !== token) return null;
    const verdict = await workflowOwnerVerdict(portalDirectory, candidate.lease, probe, { restoring: true });
    if (verdict.state === "gone" || verdict.state === "dead") return null;
    if (verdict.state === "live" || verdict.state === "unstable") return candidate;
    const settled = verdict.lease ?? candidate.lease;
    return Date.now() - settled.heartbeat_at_ms > WORKFLOW_LEASE_MAX_AGE_MS ? null : candidate;
  } catch (error) { if (error?.code === "ENOENT") return null; throw error; }
}

async function removeLiveWorkflowClaimIdentity(portalDirectory, claim, expected, probe = probeProcess) {
  const cleanup = path.join(portalDirectory, `.workflow-lock-release-${expected.lease.token}-${randomBytes(12).toString("hex")}.json`);
  try { await rename(claim, cleanup); }
  catch (error) { if (error?.code === "ENOENT") return; throw error; }
  await syncDirectory(portalDirectory);
  const moved = await readWorkflowClaimIdentity(cleanup, "portal workflow restored-claim cleanup");
  if (moved.lease.token === expected.lease.token && sameFile(moved.stat, expected.stat)) {
    await removeMovedWorkflowClaim(cleanup, moved);
    return;
  }
  await restoreDisplacedWorkflowClaim(portalDirectory, claim, cleanup, moved, probe);
}

async function removeMovedWorkflowClaim(file, expected) {
  let current;
  try { current = await readWorkflowClaimIdentity(file, "portal workflow moved-claim cleanup"); }
  catch (error) { if (error?.code === "ENOENT") return; throw error; }
  if (current.lease.token !== expected.lease.token || !sameFile(current.stat, expected.stat)) throw new Error("portal workflow moved claim identity changed before cleanup");
  await rm(file);
  await syncDirectory(path.dirname(file));
}

async function quarantineStaleWorkflowCandidate(portalDirectory, candidate, token) {
  const current = await readWorkflowLeaseDirectory(candidate);
  if (current.token !== token) throw new Error("portal workflow candidate identity changed before reclamation");
  if (await currentWorkflowClaimToken(portalDirectory) === token) return false;
  const quarantine = path.join(portalDirectory, `.workflow-lock-recovery-${token}`);
  try { await rename(candidate, quarantine); }
  catch (error) { if (error?.code === "ENOENT") return false; throw error; }
  await syncDirectory(portalDirectory);
  return recoverQuarantinedWorkflowCandidate(portalDirectory, token);
}

async function recoverQuarantinedWorkflowCandidate(portalDirectory, token) {
  const quarantine = path.join(portalDirectory, `.workflow-lock-recovery-${token}`);
  let current;
  try { current = await readWorkflowLeaseDirectory(quarantine); }
  catch (error) { if (error?.code === "ENOENT") return false; throw error; }
  if (current.token !== token) throw new Error("portal workflow recovery candidate identity does not match");
  if (await currentWorkflowClaimToken(portalDirectory) === token) {
    const candidate = workflowCandidate(portalDirectory, token);
    try { await rename(quarantine, candidate); }
    catch (error) {
      if (error?.code !== "EEXIST" && error?.code !== "ENOTEMPTY") throw error;
      const restored = await readWorkflowLeaseDirectory(candidate);
      if (restored.token !== token) throw new Error("portal workflow recovery destination identity does not match");
      await removeVerifiedWorkflowDirectory(quarantine, token);
    }
    await syncDirectory(portalDirectory);
    return false;
  }
  await removeVerifiedWorkflowDirectory(quarantine, token);
  return true;
}

async function recoverWorkflowLeaseDebris(portalDirectory, testHooks = {}) {
  const entries = await readdir(portalDirectory, { withFileTypes: true });
  if (entries.length > 4096) throw new Error("portal workflow lease recovery entry budget exceeded");
  let candidates = 0;
  const activeToken = await currentWorkflowClaimToken(portalDirectory);
  if (testHooks.afterRecoverySnapshot) await testHooks.afterRecoverySnapshot({ activeToken, entries: entries.map((entry) => entry.name) });
  // Retired claims come first: one may identify a displaced live holder whose
  // candidate must be judged by liveness before any cleanup touches it.
  for (const entry of [...entries].sort((a, b) => Number(b.name.endsWith(".json")) - Number(a.name.endsWith(".json")))) {
    const suspect = entry.name.match(/^\.workflow-lock-suspect-([a-f0-9]{48})-([a-f0-9]{24})$/);
    if (suspect) {
      candidates += 1;
      if (candidates > 64) throw new Error("portal workflow lease recovery contains too many candidates");
      continue;
    }
    const match = entry.name.match(/^\.workflow-lock-(candidate|recovery|failed|reclaim|release)-([a-f0-9]{48})(?:-([a-f0-9]{24}))?(\.json)?$/);
    if (!match) continue;
    candidates += 1;
    if (candidates > 64) throw new Error("portal workflow lease recovery contains too many candidates");
    const target = path.join(portalDirectory, entry.name);
    if (match[1] === "candidate") {
      if (match[3] || match[4] || entry.isSymbolicLink() || !entry.isDirectory()) throw new Error(`unsafe portal workflow lease recovery entry: ${entry.name}`);
      // A retired claim handled first may have removed this candidate.
      let lease;
      try { lease = await readWorkflowLeaseDirectory(target); }
      catch (error) { if (error?.code === "ENOENT") continue; throw error; }
      if (lease.token !== match[2]) throw new Error("portal workflow lease recovery identity does not match");
      if (activeToken === lease.token || Date.now() - lease.heartbeat_at_ms <= INCOMPLETE_WORKFLOW_LEASE_MAX_AGE_MS) continue;
      // A candidate whose owner is alive is never cleaned up as incomplete.
      if (lease.owner !== undefined && (await judgeWorkflowOwner(lease, testHooks.probeProcess ?? probeProcess)).state === "live") continue;
      await quarantineStaleWorkflowCandidate(portalDirectory, target, match[2]);
    } else if (match[1] === "recovery") {
      if (match[3] || match[4] || entry.isSymbolicLink() || !entry.isDirectory()) throw new Error(`unsafe portal workflow lease recovery entry: ${entry.name}`);
      await recoverQuarantinedWorkflowCandidate(portalDirectory, match[2]);
    } else {
      if (match[4] !== ".json") throw new Error(`unsafe portal workflow lease recovery entry: ${entry.name}`);
      if (entry.isSymbolicLink() || !entry.isFile()) {
        throw await quarantineSuspectWorkflowClaim(portalDirectory, target, match[2],
          new Error(`unsafe portal workflow lease recovery entry: ${entry.name}`));
      }
      let retired;
      try { retired = await readWorkflowClaimIdentity(target, "portal workflow recovery claim"); }
      catch (error) { throw await quarantineSuspectWorkflowClaim(portalDirectory, target, match[2], error); }
      if (retired.lease.token !== match[2]) {
        await restoreDisplacedWorkflowClaim(portalDirectory, path.join(portalDirectory, "workflow.lock"), target, retired, testHooks.probeProcess ?? probeProcess);
        continue;
      }
      await removeVerifiedWorkflowClaim(target, match[2]);
      await removeVerifiedWorkflowDirectory(workflowCandidate(portalDirectory, match[2]), match[2]);
    }
  }
  await removeOrphanedWorkflowClaim(portalDirectory, testHooks);
}

async function removeOrphanedWorkflowClaim(portalDirectory, testHooks = {}) {
  const claim = path.join(portalDirectory, "workflow.lock");
  let current;
  try { current = await readWorkflowClaimIdentity(claim, "portal workflow orphan check claim"); }
  catch (error) { if (error?.code === "ENOENT") return; throw error; }
  try {
    const candidate = await readWorkflowLeaseDirectory(workflowCandidate(portalDirectory, current.lease.token));
    if (candidate.token !== current.lease.token) throw new Error("portal workflow orphan candidate identity does not match");
    return;
  } catch (error) { if (error?.code !== "ENOENT") throw error; }
  const orphan = await retireWorkflowClaim(portalDirectory, claim, current, "release", testHooks);
  if (orphan !== null) await removeVerifiedWorkflowClaim(orphan, current.lease.token);
}

async function acquirePublicationLease(portalRoot) {
  await assertNoSymlink(portalRoot, ".portal");
  const portalDirectory = path.join(portalRoot, ".portal");
  const lockDirectory = path.join(portalDirectory, "publish.lock");
  await mkdir(portalDirectory, { recursive: true });
  await assertNoSymlink(portalRoot, ".portal");
  for (let attempt = 0; attempt < 4; attempt += 1) {
    const now = Date.now();
    const lease = {
      schema_version: 1,
      token: randomBytes(24).toString("hex"),
      created_at_ms: now,
      heartbeat_at_ms: now,
    };
    try {
      await mkdir(lockDirectory, { mode: 0o700 });
      try {
        await writeDurableJson(path.join(lockDirectory, "owner.json"), lease, { exclusive: true });
        await syncDirectory(portalDirectory);
        return lease;
      } catch (error) {
        await rm(lockDirectory, { recursive: true, force: true });
        throw error;
      }
    } catch (error) {
      if (error?.code !== "EEXIST") throw error;
      const existing = await readPublicationLease(lockDirectory);
      const heartbeat = existing?.heartbeat_at_ms ?? (await lstat(lockDirectory)).mtimeMs;
      if (Date.now() - heartbeat <= PUBLICATION_LEASE_MAX_AGE_MS) {
        throw new Error("portal publication already in progress");
      }
      const staleDirectory = path.join(portalDirectory, `.stale-publish-lock-${process.pid}-${Date.now()}-${randomBytes(8).toString("hex")}`);
      try { await rename(lockDirectory, staleDirectory); }
      catch (renameError) {
        if (["ENOENT", "EEXIST", "ENOTEMPTY"].includes(renameError?.code)) continue;
        throw renameError;
      }
      await rm(staleDirectory, { recursive: true, force: true });
      await syncDirectory(portalDirectory);
    }
  }
  throw new Error("could not acquire portal publication lease");
}

async function readPublicationLease(lockDirectory) {
  const metadata = await lstat(lockDirectory);
  if (metadata.isSymbolicLink() || !metadata.isDirectory()) throw new Error(`unsafe portal publication lock: ${lockDirectory}`);
  const owner = path.join(lockDirectory, "owner.json");
  try {
    const lease = JSON.parse(await readBoundedRegularFile(owner, 4096, "portal publication lease"));
    validatePublicationLease(lease);
    return lease;
  } catch (error) {
    if (error?.code === "ENOENT") return null;
    throw error;
  }
}

// A workflow lease is the publication lease shape plus an optional owner. A
// lease written before the owner existed has none and is still read.
function validateWorkflowLease(lease) {
  if (lease && typeof lease === "object" && !Array.isArray(lease) && Object.hasOwn(lease, "owner")) {
    const { owner, ...rest } = lease;
    const keys = owner && typeof owner === "object" && !Array.isArray(owner) ? Object.keys(owner) : [];
    const shape = keys.length >= 3 && ["host", "pid", "writers"].every((key) => keys.includes(key))
      && keys.every((key) => ["host", "pid", "writers", "starting", "groups"].includes(key))
      && (owner.groups === undefined || typeof owner.groups === "boolean")
      && (owner.starting === undefined || (Number.isSafeInteger(owner.starting) && owner.starting >= 0 && owner.starting <= 64))
      && Number.isSafeInteger(owner.pid) && owner.pid > 0
      && typeof owner.host === "string" && owner.host.length > 0 && owner.host.length <= 255
      && Array.isArray(owner.writers) && owner.writers.length <= 64
      && owner.writers.every((pid) => Number.isSafeInteger(pid) && pid > 0);
    if (!shape) throw new Error("invalid portal workflow lease owner");
    validatePublicationLease(rest);
    return;
  }
  validatePublicationLease(lease);
}

function validatePublicationLease(lease) {
  if (!lease || typeof lease !== "object" || Array.isArray(lease) || Object.keys(lease).sort().join(",") !== "created_at_ms,heartbeat_at_ms,schema_version,token" || lease.schema_version !== 1 || typeof lease.token !== "string" || !/^[a-f0-9]{48}$/.test(lease.token) || !Number.isSafeInteger(lease.created_at_ms) || !Number.isSafeInteger(lease.heartbeat_at_ms) || lease.created_at_ms < 0 || lease.heartbeat_at_ms < lease.created_at_ms) {
    throw new Error("invalid portal publication lease");
  }
}

async function assertPublicationLease(portalRoot, lease) {
  validatePublicationLease(lease);
  const current = await readPublicationLease(path.join(portalRoot, ".portal/publish.lock"));
  if (!current || current.token !== lease.token) throw new Error("portal publication lease was lost");
  if (Date.now() - current.heartbeat_at_ms > PUBLICATION_LEASE_MAX_AGE_MS) throw new Error("portal publication lease expired");
}

async function refreshPublicationLease(portalRoot, lease) {
  await assertPublicationLease(portalRoot, lease);
  lease.heartbeat_at_ms = Date.now();
  await writeDurableJson(path.join(portalRoot, ".portal/publish.lock/owner.json"), lease);
}

async function releasePublicationLease(portalRoot, lease) {
  const lockDirectory = path.join(portalRoot, ".portal/publish.lock");
  let current;
  try { current = await readPublicationLease(lockDirectory); }
  catch (error) { if (error?.code === "ENOENT") return; throw error; }
  if (!current || current.token !== lease.token) return;
  await rm(lockDirectory, { recursive: true, force: true });
  await syncDirectory(path.dirname(lockDirectory));
}

export async function recoverOwnedCorpus(portalRoot) {
  await withPublicationLeaseLocked(portalRoot, async () => {});
}

export async function withPublicationLease(portalRoot, action) {
  if (typeof action !== "function") throw new Error("publication lease action must be a function");
  return withPublicationLeaseLocked(portalRoot, (_lease, refresh) => action({ refresh }));
}

async function withPublicationLeaseLocked(portalRoot, action) {
  const lease = await acquirePublicationLease(portalRoot);
  try {
    await recoverOwnedCorpusLocked(portalRoot, lease);
    return await action(lease, () => refreshPublicationLease(portalRoot, lease));
  } finally { await releasePublicationLease(portalRoot, lease); }
}

async function recoverOwnedCorpusLocked(portalRoot, lease) {
  await assertPublicationLease(portalRoot, lease);
  const journalRelative = ".portal/publish-transaction.json";
  const journal = path.join(portalRoot, journalRelative);
  await assertNoSymlink(portalRoot, ".portal");
  let journalBytes;
  try { journalBytes = await readBoundedRegularFile(journal, 64 * 1024, "portal publication journal"); }
  catch (error) { if (error?.code === "ENOENT") return; throw error; }
  const transaction = JSON.parse(journalBytes);
  validateTransaction(transaction);
  if (transaction.phase === "committed") {
    await rm(path.join(portalRoot, transaction.stage_root), { recursive: true, force: true });
    await rm(path.join(portalRoot, transaction.backup_root), { recursive: true, force: true });
    await rm(journal, { force: true });
    return;
  }
  for (const group of [...transaction.groups].reverse()) {
    const live = path.join(portalRoot, group.live);
    const stage = path.join(portalRoot, group.stage);
    const backup = path.join(portalRoot, group.backup);
    if (await exists(backup)) {
      await rm(live, { recursive: true, force: true });
      await mkdir(path.dirname(live), { recursive: true });
      await rename(backup, live);
    } else if (!group.had_live) await rm(live, { recursive: true, force: true });
    await rm(stage, { recursive: true, force: true });
  }
  await rm(path.join(portalRoot, transaction.stage_root), { recursive: true, force: true });
  await rm(path.join(portalRoot, transaction.backup_root), { recursive: true, force: true });
  await rm(journal, { force: true });
}

export async function publishOwnedCorpus(portalRoot, groups, options = {}) {
  return withPublicationLeaseLocked(portalRoot, (lease) => publishOwnedCorpusLocked(portalRoot, groups, options, lease));
}

async function publishOwnedCorpusLocked(portalRoot, groups, { faultAt = null, simulateCrash = false, testHooks = {} } = {}, lease) {
  await assertPublicationLease(portalRoot, lease);
  if (!testHooks || typeof testHooks !== "object" || Array.isArray(testHooks)
    || Object.keys(testHooks).some((key) => key !== "afterPreservedOpen")
    || testHooks.afterPreservedOpen !== undefined && typeof testHooks.afterPreservedOpen !== "function") {
    throw new Error("publication testHooks are invalid");
  }
  if (!Array.isArray(groups) || groups.length < 1 || groups.length > 3 || new Set(groups.map((group) => group.live)).size !== groups.length) {
    throw new Error("generated corpus must contain 1 to 3 unique live groups");
  }
  const nonce = `${process.pid}-${Date.now()}-${randomBytes(12).toString("hex")}`;
  const stageRoot = `.portal/.publish-stage-${nonce}`;
  const backupRoot = `.portal/.publish-backup-${nonce}`;
  const transactionGroups = [];
  const preparedGroups = [];
  try {
    for (const [index, group] of groups.entries()) {
      if (!PUBLICATION_LIVE_PATHS.has(group.live)) throw new Error(`unsupported generated corpus path: ${group.live}`);
      const planned = new Map();
      const plannedKeys = new Set();
      for (const [relative, content] of group.files) {
        const safe = safeRelative(relative, "generated file");
        const portable = portablePathKey(safe, "generated file");
        if (planned.has(safe) || plannedKeys.has(portable)) throw new Error(`duplicate or case-colliding generated file: ${safe}`);
        plannedKeys.add(portable);
        planned.set(safe, content);
      }
      // A committed file keeps its git mode when published, so generation
      // leaves the checkout it was read from unchanged.
      const modes = new Map();
      for (const [relative, mode] of group.modes ?? []) {
        const safe = safeRelative(relative, "generated file mode");
        if (!planned.has(safe) || !COMMITTED_FILE_MODES.has(mode)) throw new Error(`invalid generated file mode: ${safe}`);
        modes.set(safe, mode);
      }
      const live = path.join(portalRoot, group.live);
      const stageRelative = `${stageRoot}/${index}`;
      const backupRelative = `${backupRoot}/${index}`;
      transactionGroups.push({ live: group.live, stage: stageRelative, backup: backupRelative, had_live: await exists(live) });
      preparedGroups.push({ logicalLive: group.live, live, stage: path.join(portalRoot, stageRelative), planned, modes, preserveUnknown: group.preserveUnknown === true });
    }
    const transaction = { schema_version: 1, phase: "preparing", stage_root: stageRoot, backup_root: backupRoot, groups: transactionGroups };
    validateTransaction(transaction);
    const journal = path.join(portalRoot, ".portal/publish-transaction.json");
    await mkdir(path.dirname(journal), { recursive: true });
    await writeDurableJson(journal, transaction, { exclusive: true });
    maybeFault("after-journal", faultAt);
    for (const [index, group] of preparedGroups.entries()) {
      await refreshPublicationLease(portalRoot, lease);
      await prepareOwnedStage(group.logicalLive, group.live, group.stage, group.planned, group.modes, group.preserveUnknown, testHooks);
      maybeFault(`after-prepare-${index}`, faultAt);
    }
    transaction.phase = "prepared";
    await writeDurableJson(journal, transaction);
    maybeFault("after-prepared", faultAt);
    for (const [index, group] of transactionGroups.entries()) {
      await refreshPublicationLease(portalRoot, lease);
      const live = path.join(portalRoot, group.live);
      const stage = path.join(portalRoot, group.stage);
      const backup = path.join(portalRoot, group.backup);
      await assertNoSymlink(portalRoot, path.posix.dirname(group.live));
      await assertNoSymlink(portalRoot, path.posix.dirname(group.stage));
      await assertNoSymlink(portalRoot, path.posix.dirname(group.backup));
      await mkdir(path.dirname(backup), { recursive: true });
      if (group.had_live) await rename(live, backup);
      maybeFault(`after-backup-${index}`, faultAt);
      await mkdir(path.dirname(live), { recursive: true });
      await rename(stage, live);
      maybeFault(`after-publish-${index}`, faultAt);
    }
    transaction.phase = "committed";
    await writeDurableJson(journal, transaction);
    maybeFault("after-commit", faultAt);
    await rm(path.join(portalRoot, backupRoot), { recursive: true, force: true });
    await rm(path.join(portalRoot, stageRoot), { recursive: true, force: true });
    await rm(journal, { force: true });
  } catch (error) {
    if (!(simulateCrash && error?.code === "CODEFLOW_SIMULATED_CRASH")) {
      await recoverOwnedCorpusLocked(portalRoot, lease);
      await rm(path.join(portalRoot, stageRoot), { recursive: true, force: true });
      await rm(path.join(portalRoot, backupRoot), { recursive: true, force: true });
    }
    throw error;
  }
}

async function prepareOwnedStage(logicalLive, live, stage, planned, modes, preserveUnknown, testHooks) {
  const { inventory } = await inspectOwnedDirectory(live, preserveUnknown, logicalLive === "public");
  const owned = new Set(inventory ?? []);
  await rm(stage, { recursive: true, force: true });
  await mkdir(stage, { recursive: true });
  let preservedBytes = 0;
  for (const relative of await walkFiles(live)) {
    if (relative === ".codeflow-generated.json" || owned.has(relative)) continue;
    if (logicalLive === "public" && isReservedPublicPath(relative)) continue;
    if (logicalLive === "public" && planned.has(relative)) continue;
    if (!preserveUnknown) throw new Error(`refusing uncommitted portal file: ${path.join(live, relative)}`);
    if (planned.has(relative)) throw new Error(`refusing to overwrite unowned generated path: ${path.join(live, relative)}`);
    const source = path.join(live, relative);
    const remaining = MAX_PRESERVED_UNKNOWN_BYTES - preservedBytes;
    const { bytes, mode } = await readStableRegularFile(source, remaining, "preserved unknown portal file", {
      afterOpen: testHooks.afterPreservedOpen === undefined ? undefined : () => testHooks.afterPreservedOpen(source),
    });
    preservedBytes += bytes.length;
    const destination = path.join(stage, relative);
    await assertNoSymlink(live, path.posix.dirname(relative));
    await assertNoSymlink(stage, path.posix.dirname(relative));
    await mkdir(path.dirname(destination), { recursive: true });
    // Keep the preserved file's mode, read from the validated open file.
    await writeText(destination, bytes, mode);
  }
  for (const [relative, content] of planned) await writeText(path.join(stage, relative), content, modes.get(relative));
  await writeText(path.join(stage, ".codeflow-generated.json"), `${JSON.stringify({ schema_version: 1, files: [...planned.keys()].sort(compareDeterministicText) }, null, 2)}\n`);
}

export function isReservedPublicPath(relative) {
  const key = portablePathKey(relative, "public file");
  return [...RESERVED_PUBLIC_FILES].some((reserved) => key === portablePathKey(reserved, "reserved public file"))
    || RESERVED_PUBLIC_PREFIXES.some((prefix) => {
      const prefixKey = portablePathKey(prefix, "reserved public prefix");
      return key === prefixKey || key.startsWith(`${prefixKey}/`);
    });
}

async function inspectOwnedDirectory(dir, preserveUnknown, allowPlannedExisting = false) {
  const marker = path.join(dir, ".codeflow-generated.json");
  let inventory = null;
  try {
    const rootMetadata = await lstat(dir);
    if (rootMetadata.isSymbolicLink() || !rootMetadata.isDirectory()) throw new Error(`generated corpus root is not a regular directory: ${dir}`);
    const entries = await readdir(dir);
    if (!preserveUnknown && !allowPlannedExisting && entries.length && !entries.includes(".codeflow-generated.json")) throw new Error(`refusing to manage unowned generated directory: ${dir}`);
    if (entries.includes(".codeflow-generated.json")) {
      const parsed = JSON.parse(await readBoundedRegularFile(marker, 1024 * 1024, "generated ownership inventory"));
      if (!parsed || typeof parsed !== "object" || Array.isArray(parsed) || Object.keys(parsed).sort().join(",") !== "files,schema_version" || parsed.schema_version !== 1 || !Array.isArray(parsed.files) || parsed.files.length > MAX_PRESERVED_UNKNOWN_FILES) throw new Error(`invalid generated ownership inventory: ${marker}`);
      inventory = parsed.files.map((file) => safeRelative(file, "generated file"));
      if (new Set(inventory.map((file) => portablePathKey(file, "generated file"))).size !== inventory.length) throw new Error(`duplicate or case-colliding generated ownership entry: ${marker}`);
    }
  } catch (error) { if (error?.code !== "ENOENT") throw error; }
  return { inventory };
}

async function walkFiles(root, relative = "", state = { count: 0 }) {
  const depth = relative ? relative.split("/").length : 0;
  if (depth > MAX_PRESERVED_UNKNOWN_DEPTH) throw new Error(`generated corpus depth exceeds ${MAX_PRESERVED_UNKNOWN_DEPTH}: ${root}`);
  let entries;
  try { entries = await readdir(path.join(root, relative), { withFileTypes: true }); }
  catch (error) { if (error?.code === "ENOENT") return []; throw error; }
  const files = [];
  for (const entry of entries.sort((a, b) => compareDeterministicText(a.name, b.name))) {
    state.count += 1;
    if (state.count > MAX_PRESERVED_UNKNOWN_ENTRIES) throw new Error(`generated corpus entry count exceeds ${MAX_PRESERVED_UNKNOWN_ENTRIES}: ${root}`);
    const next = path.posix.join(relative, entry.name);
    if (entry.isSymbolicLink()) throw new Error(`symlink refused in generated corpus: ${path.join(root, next)}`);
    if (entry.isDirectory()) files.push(...await walkFiles(root, next, state));
    else if (entry.isFile()) {
      files.push(next);
    } else throw new Error(`non-regular entry refused in generated corpus: ${path.join(root, next)}`);
  }
  return files;
}

async function exists(target) {
  try { await lstat(target); return true; }
  catch (error) { if (error?.code === "ENOENT") return false; throw error; }
}

function validateTransaction(transaction) {
  const keys = Object.keys(transaction).sort().join(",");
  if (keys !== "backup_root,groups,phase,schema_version,stage_root" || transaction.schema_version !== 1 || !["preparing", "prepared", "committed"].includes(transaction.phase) || !Array.isArray(transaction.groups) || transaction.groups.length < 1 || transaction.groups.length > 3) {
    throw new Error("invalid portal publication journal");
  }
  const rootPattern = /^\.portal\/\.publish-(stage|backup)-[a-zA-Z0-9-]+$/;
  for (const [label, value, expected] of [["stage_root", transaction.stage_root, "stage"], ["backup_root", transaction.backup_root, "backup"]]) {
    safeRelative(value, label);
    const match = value.match(rootPattern);
    if (!match || match[1] !== expected) throw new Error(`invalid portal publication ${label}`);
  }
  const lives = new Set();
  transaction.groups.forEach((group, index) => {
    if (!group || typeof group !== "object" || Object.keys(group).sort().join(",") !== "backup,had_live,live,stage" || !PUBLICATION_LIVE_PATHS.has(group.live) || typeof group.had_live !== "boolean" || lives.has(group.live)) throw new Error("invalid portal publication group");
    lives.add(group.live);
    if (group.stage !== `${transaction.stage_root}/${index}` || group.backup !== `${transaction.backup_root}/${index}`) throw new Error("portal publication group is not bound to its transaction root");
    safeRelative(group.stage, "stage"); safeRelative(group.backup, "backup");
  });
}

function maybeFault(boundary, requested) {
  if (boundary !== requested) return;
  const error = new Error(`injected publication failure at ${boundary}`);
  error.code = "CODEFLOW_SIMULATED_CRASH";
  throw error;
}

async function writeDurableJson(file, value, { exclusive = false } = {}) {
  const encoded = `${JSON.stringify(value, null, 2)}\n`;
  if (exclusive) {
    const handle = await open(file, "wx", 0o600);
    try { await handle.writeFile(encoded, "utf8"); await handle.sync(); }
    finally { await handle.close(); }
    await syncDirectory(path.dirname(file));
    return;
  }
  const temporary = `${file}.${process.pid}.${Date.now()}.tmp`;
  try {
    const handle = await open(temporary, "wx", 0o600);
    try {
      await handle.writeFile(encoded, "utf8");
      await handle.sync();
    } finally { await handle.close(); }
    await rename(temporary, file);
    await syncDirectory(path.dirname(file));
  } catch (error) {
    await rm(temporary, { force: true });
    throw error;
  }
}

async function syncDirectory(directory) {
  if (process.platform === "win32") return;
  try { const handle = await open(directory, "r"); try { await handle.sync(); } finally { await handle.close(); } }
  catch (error) { if (!["EINVAL", "ENOTSUP", "EISDIR"].includes(error?.code)) throw error; }
}

export async function writeText(file, text, mode) {
  await mkdir(path.dirname(file), { recursive: true });
  const temporary = path.join(path.dirname(file), `.${path.basename(file)}.${process.pid}.${Date.now()}.tmp`);
  try {
    const handle = await open(temporary, "wx", 0o600);
    try {
      await handle.writeFile(text, "utf8");
      // An explicit mode is exact, whatever the umask; the default is private.
      if (mode !== undefined && process.platform !== "win32") await handle.chmod(mode);
      await handle.sync();
    }
    finally { await handle.close(); }
    await rename(temporary, file);
    await syncDirectory(path.dirname(file));
  } catch (error) {
    await rm(temporary, { force: true });
    throw error;
  }
}

export async function assertNoSymlink(root, relative) {
  let current = root;
  try {
    if ((await lstat(current)).isSymbolicLink()) throw new Error(`symlink refused: ${current}`);
  } catch (error) { if (error?.code !== "ENOENT") throw error; }
  if (relative === ".") return;
  for (const part of safeRelative(relative).split("/")) {
    if (part === ".") continue;
    current = path.join(current, part);
    try {
      if ((await lstat(current)).isSymbolicLink()) throw new Error(`symlink refused: ${relative}`);
    } catch (error) {
      if (error?.code !== "ENOENT") throw error;
    }
  }
}

export async function assertToolOutputRoots(root, relatives, maximumEntries = 50_000) {
  if (!Array.isArray(relatives) || !relatives.length) throw new Error("tool output roots must be a non-empty array");
  if (!Number.isSafeInteger(maximumEntries) || maximumEntries < 1) throw new Error("maximumEntries: expected a positive safe integer");
  let entriesSeen = 0;
  for (const relative of relatives) {
    const safe = safeRelative(relative, "tool output root");
    await assertNoSymlink(root, safe);
    const output = path.join(root, safe);
    let metadata;
    try { metadata = await lstat(output); }
    catch (error) { if (error?.code === "ENOENT") continue; throw error; }
    if (!metadata.isDirectory()) throw new Error(`tool output root is not a regular directory: ${safe}`);
    const pending = [output];
    while (pending.length) {
      const directory = pending.pop();
      for (const entry of await readdir(directory, { withFileTypes: true })) {
        entriesSeen += 1;
        if (entriesSeen > maximumEntries) throw new Error(`tool output roots contain more than ${maximumEntries} total entries`);
        const candidate = path.join(directory, entry.name);
        if (entry.isSymbolicLink()) throw new Error(`symlink refused in tool output root: ${path.relative(root, candidate)}`);
        if (entry.isDirectory()) pending.push(candidate);
        else if (!entry.isFile()) throw new Error(`non-regular entry refused in tool output root: ${path.relative(root, candidate)}`);
      }
    }
  }
}

export async function collectBuiltArtifacts(root, limits = {}) {
  const maximumFiles = limits.maximumFiles ?? 50_000;
  const maximumEntries = limits.maximumEntries ?? 50_000;
  const maximumDepth = limits.maximumDepth ?? 32;
  const maximumFileBytes = limits.maximumFileBytes ?? 64 * 1024 * 1024;
  const maximumTotalBytes = limits.maximumTotalBytes ?? 512 * 1024 * 1024;
  const onProgress = limits.onProgress;
  for (const [label, value] of Object.entries({ maximumFiles, maximumEntries, maximumDepth, maximumFileBytes, maximumTotalBytes })) {
    if (!Number.isSafeInteger(value) || value < 1) throw new Error(`${label}: expected a positive safe integer`);
  }
  if (onProgress !== undefined && typeof onProgress !== "function") throw new Error("onProgress: expected a function");
  const rootMetadata = await lstat(root);
  if (rootMetadata.isSymbolicLink() || !rootMetadata.isDirectory()) throw new Error(`built artifact root is not a regular directory: ${root}`);
  const state = { count: 0, entries: 0, bytes: 0, portableKeys: new Set() };
  const files = [];
  async function visit(relative = "") {
    const depth = relative ? relative.split("/").length : 0;
    if (depth > maximumDepth) throw new Error(`built artifact depth exceeds ${maximumDepth}: ${root}`);
    const entries = await readdir(path.join(root, relative), { withFileTypes: true });
    for (const entry of entries.sort((a, b) => compareDeterministicText(a.name, b.name))) {
      state.entries += 1;
      if (state.entries > maximumEntries) throw new Error(`built artifact entry count exceeds ${maximumEntries}: ${root}`);
      const next = path.posix.join(relative, entry.name);
      if (entry.isSymbolicLink()) throw new Error(`built artifact symlink refused: ${next}`);
      if (entry.isDirectory()) { if (onProgress) await onProgress(); await visit(next); }
      else if (entry.isFile()) {
        state.count += 1;
        if (state.count > maximumFiles) throw new Error(`built artifact count exceeds ${maximumFiles}: ${root}`);
        const file = path.join(root, next);
        const result = await hashBoundedRegularFile(file, maximumFileBytes, "built artifact");
        state.bytes += result.bytes;
        if (state.bytes > maximumTotalBytes) throw new Error(`built artifact corpus exceeds ${maximumTotalBytes} bytes: ${root}`);
        const artifactPath = `dist/${safeRelative(next, "built artifact")}`;
        const portable = portablePathKey(artifactPath, "built artifact");
        if (state.portableKeys.has(portable)) throw new Error(`built artifact path collides case-insensitively: ${artifactPath}`);
        state.portableKeys.add(portable);
        files.push({ path: artifactPath, sha256: result.sha256 });
        if (onProgress && state.count % 128 === 0) await onProgress();
      } else throw new Error(`non-regular built artifact refused: ${next}`);
    }
  }
  await visit();
  return files;
}

export function assertExpectedPageArtifacts(pages, artifacts) {
  if (!Array.isArray(pages) || !Array.isArray(artifacts)) throw new Error("page artifact evidence must be arrays");
  const paths = new Set(artifacts.map((artifact) => safeRelative(artifact?.path, "built artifact")));
  for (const page of pages) {
    const route = safeRelative(page?.route, "page route");
    const expected = route === "index" ? "dist/index.html" : `dist/${route}/index.html`;
    if (!paths.has(expected)) throw new Error(`built artifacts omit the exact page route: ${expected}`);
  }
}

// Pagefind can report success and leave a file empty or unwritten, and then
// the search box finds nothing. `search` is the site's setting (SITE_SEARCH in
// lib.mjs): while it is on, a build without an index is a fault too. Files that
// are all there can still fail to search, so each language also gets a search
// with the script the search box loads, for words of its own pages.
export async function assertSearchIndex(root, artifacts, search) {
  if (typeof search !== "boolean") throw new Error("the search setting must be true or false");
  if (!search) return;
  const written = new Map(artifacts.map((artifact) => [artifact.path, artifact.sha256]));
  const refuse = (file, what) => { throw new Error(`the search index is not usable: dist/pagefind/${file} ${what}. Run the build again; if it fails again, delete dist first`); };
  const requireFile = (file, why) => {
    if (!written.has(`dist/pagefind/${file}`)) refuse(file, `is missing, but ${why}`);
    if (written.get(`dist/pagefind/${file}`) === sha256("")) refuse(file, "is empty");
  };
  const name = "pagefind-entry.json";
  requireFile(name, "search is on (SITE_SEARCH in scripts/lib.mjs)");
  requireFile("pagefind.js", "the search box loads it");
  const text = (await readBoundedRegularFile(path.join(root, "pagefind", name), 1024 * 1024, "search index entry")).toString("utf8");
  if (text.trim() === "") refuse(name, "is empty");
  let entry;
  try { entry = JSON.parse(text); } catch { refuse(name, "is not valid JSON"); }
  const languages = Object.entries(entry?.languages ?? {});
  if (languages.length === 0) refuse(name, "names no language");
  if (typeof entry.version !== "string" || entry.version.trim() === "") refuse(name, "names no version");
  for (const [language, record] of languages) {
    if (typeof record?.hash !== "string" || record.hash === "") refuse(name, `names no index for the language ${language}`);
    requireFile(`pagefind.${record.hash}.pf_meta`, `the language ${language} needs it`);
    // Pagefind loads its general runtime where a language names none.
    requireFile(`wasm.${record.wasm || "unknown"}.pagefind`, `the language ${language} needs it`);
  }
  for (const [language] of languages) {
    const pages = await searchablePages(root, artifacts, language, refuse);
    const problem = await trySearch(root, language, pages);
    if (problem !== null) refuse("pagefind.js", `cannot search in the language ${language}: ${problem}`);
  }
}

const SEARCH_TRIAL = { pages: 3, words: 5, pageBytes: 64 * 1024 * 1024, hangMs: 60_000 };
const PAGEFIND_SIGNATURE = Buffer.from("pagefind_dcd");

// The first pages of the index that hold a word, each with its longest words:
// they are the least likely to stand on every page.
async function searchablePages(root, artifacts, language, refuse) {
  const pages = [];
  const prefix = `dist/pagefind/fragment/${language}_`;
  for (const { path: artifact } of artifacts) {
    if (pages.length === SEARCH_TRIAL.pages) break;
    if (!artifact.startsWith(prefix) || !artifact.endsWith(".pf_fragment")) continue;
    const id = path.posix.basename(artifact, ".pf_fragment");
    let content;
    try {
      let bytes = await readBoundedRegularFile(path.join(root, "pagefind/fragment", `${id}.pf_fragment`), SEARCH_TRIAL.pageBytes, "search index page");
      if (!bytes.subarray(0, PAGEFIND_SIGNATURE.length).equals(PAGEFIND_SIGNATURE)) bytes = gunzipSync(bytes, { maxOutputLength: SEARCH_TRIAL.pageBytes });
      content = JSON.parse(bytes.subarray(PAGEFIND_SIGNATURE.length).toString("utf8")).content;
    } catch { refuse(`fragment/${id}.pf_fragment`, "is not a readable page of the index"); }
    // Pagefind separates the words of a language without spaces by U+200B.
    const pieces = [...new Set(String(content ?? "").split(/[\s\u200B]+/u))];
    const isWord = (word) => /^[\p{L}\p{M}\p{N}]+$/u.test(word);
    let words = pieces.filter(isWord);
    // A page whose words all touch punctuation, such as `Ready.`, gives them
    // without it. A word with punctuation inside, such as `read-only`, is
    // left out.
    if (words.length === 0) words = [...new Set(pieces.map((piece) => piece.replace(/^[^\p{L}\p{M}\p{N}]+|[^\p{L}\p{M}\p{N}]+$/gu, "")))].filter(isWord);
    words.sort((left, right) => right.length - left.length);
    if (words.length) pages.push({ id, words: words.slice(0, SEARCH_TRIAL.words) });
  }
  if (pages.length === 0) refuse("pagefind-entry.json", `names the language ${language}, but no page of it holds a word to search for`);
  return pages;
}

// Resolves to null when a search finds one of `pages`, and to the reason when
// none does. The search has a worker of its own, so nothing the script sets up
// or leaves running stays in the build.
async function trySearch(root, language, pages) {
  const base = `${pathToFileURL(path.join(await realpath(root), "pagefind")).href}/`;
  return new Promise((resolve) => {
    const worker = new Worker(`(${searchInWorker})();`, { eval: true, env: hardenedChildEnvironment(), workerData: { base, language, pages } });
    // The first answer counts. The time only ends a script that hangs.
    const settle = (problem) => { clearTimeout(hang); resolve(worker.terminate().then(() => problem)); };
    const hang = setTimeout(() => settle(`it gave no answer within ${SEARCH_TRIAL.hangMs / 1000} seconds`), SEARCH_TRIAL.hangMs);
    worker.once("message", settle);
    worker.once("error", (error) => settle(String(error?.message ?? error)));
    worker.once("exit", () => settle("it ended without an answer"));
  });
}

// The worker gets this function as text, so it names nothing outside itself.
// The script asks a browser for two things: the language of the page and the
// files beside it. Here it gets those files from the disk, and nothing else.
async function searchInWorker() {
  const { parentPort, workerData: { base, language, pages } } = await import("node:worker_threads");
  const { readFile } = await import("node:fs/promises");
  const { fileURLToPath } = await import("node:url");
  globalThis.document = { currentScript: null, querySelector: () => ({ getAttribute: () => language }) };
  globalThis.fetch = async (input) => {
    const url = new URL(input);
    url.search = "";
    if (!url.href.startsWith(base)) throw new Error(`it asked for ${url.href}, which is outside the index`);
    return new Response(await readFile(fileURLToPath(url)));
  };
  const attempt = async () => {
    const { search } = await import(`${base}pagefind.js`);
    if (typeof search !== "function") return "it exports no search";
    for (const { id, words } of pages) {
      for (const word of words) {
        const found = (await search(word)).results.find((result) => result.id === id);
        if (!found) continue;
        const page = await found.data();
        return typeof page?.url === "string" && page.url !== "" ? null : `its result for ${JSON.stringify(word)} names no page`;
      }
    }
    return `it did not find the page of any of these words: ${pages.flatMap(({ words }) => words).join(", ")}`;
  };
  parentPort.postMessage(await attempt().catch((error) => String(error?.message ?? error)));
}

export async function hashBoundedRegularFile(file, maximumBytes, label = "file", testHooks = {}) {
  if (!Number.isSafeInteger(maximumBytes) || maximumBytes < 0) throw new Error("maximumBytes: expected a non-negative safe integer");
  if (testHooks.afterOpen !== undefined && typeof testHooks.afterOpen !== "function") throw new Error("afterOpen: expected a function");
  const { handle, opened } = await openStableRegularFile(file, maximumBytes, label);
  try {
    if (testHooks.afterOpen) await testHooks.afterOpen();
    const hash = createHash("sha256");
    let bytes = 0;
    for await (const chunk of handle.createReadStream({ autoClose: false })) {
      bytes += chunk.length;
      if (bytes > maximumBytes) throw new Error(`${label} exceeds ${maximumBytes} bytes: ${file}`);
      hash.update(chunk);
    }
    await assertStableRegularFile(file, handle, opened, bytes, label);
    return { bytes, sha256: hash.digest("hex") };
  } finally { await handle.close(); }
}

export async function readBoundedRegularFile(file, maximumBytes, label = "file", testHooks = {}) {
  return (await readStableRegularFile(file, maximumBytes, label, testHooks)).bytes;
}

async function readStableRegularFile(file, maximumBytes, label, testHooks) {
  if (!Number.isSafeInteger(maximumBytes) || maximumBytes < 0) throw new Error("maximumBytes: expected a non-negative safe integer");
  if (testHooks.afterOpen !== undefined && typeof testHooks.afterOpen !== "function") throw new Error("afterOpen: expected a function");
  const { handle, opened } = await openStableRegularFile(file, maximumBytes, label);
  try {
    if (testHooks.afterOpen) await testHooks.afterOpen();
    const chunks = [];
    let bytes = 0;
    let position = 0;
    while (true) {
      const remaining = maximumBytes - bytes;
      const buffer = Buffer.allocUnsafe(Math.min(64 * 1024, remaining + 1));
      const result = await handle.read(buffer, 0, buffer.length, position);
      if (result.bytesRead === 0) break;
      bytes += result.bytesRead;
      if (bytes > maximumBytes) throw new Error(`${label} exceeds ${maximumBytes} bytes: ${file}`);
      chunks.push(buffer.subarray(0, result.bytesRead));
      position += result.bytesRead;
    }
    await assertStableRegularFile(file, handle, opened, bytes, label);
    return { bytes: Buffer.concat(chunks, bytes), mode: Number(opened.mode) & 0o777 };
  } finally { await handle.close(); }
}

async function openStableRegularFile(file, maximumBytes, label) {
  const flags = fsConstants.O_RDONLY | (fsConstants.O_NOFOLLOW ?? 0);
  const handle = await open(file, flags);
  try {
    const opened = await handle.stat({ bigint: true });
    const linked = await lstat(file, { bigint: true });
    if (!opened.isFile() || linked.isSymbolicLink() || !linked.isFile() || !sameFile(opened, linked) || opened.size > BigInt(maximumBytes)) {
      throw new Error(`${label} exceeds ${maximumBytes} bytes or is not one stable regular file: ${file}`);
    }
    return { handle, opened };
  } catch (error) {
    await handle.close();
    throw error;
  }
}

async function assertStableRegularFile(file, handle, opened, bytes, label) {
  const [after, linked] = await Promise.all([handle.stat({ bigint: true }), lstat(file, { bigint: true })]);
  if (!after.isFile() || linked.isSymbolicLink() || !linked.isFile() || !sameFile(opened, after) || !sameFile(after, linked)
    || after.size !== BigInt(bytes) || opened.size !== after.size || opened.mtimeNs !== after.mtimeNs || opened.ctimeNs !== after.ctimeNs) {
    throw new Error(`${label} changed while it was being read: ${file}`);
  }
}

function sameFile(left, right) {
  return left.dev === right.dev && left.ino === right.ino;
}
