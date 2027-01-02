import { brotliDecompressSync, gunzipSync } from "node:zlib";
import { createHash } from "node:crypto";
import { mkdtemp, readFile, readdir, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { spawnSync } from "node:child_process";
import { buildAssets } from "./build.mjs";

const webRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const crateRoot = resolve(webRoot, "..");
const repoRoot = resolve(crateRoot, "../..");
const committedAssets = join(crateRoot, "assets");

run("npx", ["tsc", "--noEmit"]);
checkBinaryAttributes();
const tokenTests = (await readdir(join(repoRoot, "assets/base/agents/skills/cf-present/resources/design-system/source"))).filter(name => name.endsWith(".test.ts")).map(name => join(repoRoot, "assets/base/agents/skills/cf-present/resources/design-system/source", name));
run("node", ["--test", ...tokenTests]);
run("node", ["--test", "scripts/toolchain.test.mjs", "scripts/token-lint.test.mjs", "scripts/likeness.test.mjs", "scripts/codeflow-binary.test.mjs", "scripts/browser-close-bound.test.mjs", "scripts/browser-start.test.mjs", "scripts/stored-notes.test.mjs", "scripts/form-draft.test.mjs", "scripts/atomic-write.test.mjs", "scripts/export-stages.test.mjs", "scripts/export-paint.test.mjs", "scripts/export-capture.test.mjs"]);
await checkSelectorOffsets();
await checkEntityLabelParity();
await checkAnswerRuleParity();
await checkFigureRuleParity();

const scratch = await mkdtemp(join(tmpdir(), "cf-present-check-"));
try {
  const first = join(scratch, "first");
  const second = join(scratch, "second");
  await buildAssets(first);
  await buildAssets(second);
  const firstDigest = await treeDigest(first);
  const secondDigest = await treeDigest(second);
  if (firstDigest !== secondDigest) throw new Error("Two clean asset builds were not byte-identical");

  const builtDigest = await treeDigest(first);
  const committedDigest = await treeDigest(committedAssets, ["supply-chain"]);
  if (builtDigest !== committedDigest) {
    throw new Error("Committed assets differ from a clean build; run npm run build");
  }

  const manifest = JSON.parse(await readFile(join(first, "manifest.json"), "utf8"));
  checkManifest(manifest);
  const sbom = JSON.parse(await readFile(join(first, "service-sbom.cdx.json"), "utf8"));
  if (sbom.components.length !== manifest.service.assets.length) throw new Error("SBOM representation count drift");
  for (const asset of manifest.service.assets) {
    const bytes = await readFile(join(first, asset.stored_path));
    const digest = createHash("sha256").update(bytes).digest("hex");
    const component = sbom.components.find((item) => item["bom-ref"] === asset.stored_path);
    if (bytes.length !== asset.encoded_bytes || digest !== asset.sha256 || component?.hashes[0]?.content !== digest) {
      throw new Error(`Manifest/SBOM integrity failed for ${asset.stored_path}`);
    }
    if (asset.content_encoding === "gzip") {
      checkExportGzipHeader(bytes);
      const br = manifest.service.assets.find((item) => item.request_path === asset.request_path && item.content_encoding === "br");
      const raw = brotliDecompressSync(await readFile(join(first, br.stored_path)));
      if (!gunzipSync(bytes).equals(raw)) throw new Error(`Representations differ for ${asset.request_path}`);
    }
  }
  const exportBytes = await readFile(join(first, manifest.export["present.export"].stored_path));
  checkExportGzipHeader(exportBytes);
  const altered = Buffer.from(exportBytes);
  altered[9] = 3;
  let rejected = false;
  try { checkExportGzipHeader(altered); } catch { rejected = true; }
  if (!rejected) throw new Error("The export check accepted an OS-dependent gzip header");
  process.stdout.write(`cf-present web checks passed; reproducible tree ${firstDigest}\n`);
} finally {
  await rm(scratch, { recursive: true, force: true });
}

// The grammar draws the ids and labels the service's entity table resolves
// (SPC-014 B2): both sides are pinned to one golden file, which a Rust test
// in codeflow-present also asserts.
async function checkEntityLabelParity() {
  const { renderFigure } = await import("../src/figure-grammar.mjs");
  const fixtures = join(crateRoot, "tests/fixtures/contract-v2");
  const framed = JSON.parse(await readFile(join(fixtures, "documents/v2-framed.json"), "utf8"));
  const golden = JSON.parse(await readFile(join(fixtures, "entities/landing.json"), "utf8"));
  const declaration = framed.blocks.find((block) => block.id === "landing").declaration;
  const html = renderFigure(declaration, { idPrefix: "parity", number: 1 });
  const unescape = (value) => value.replaceAll("&quot;", '"').replaceAll("&#39;", "'").replaceAll("&lt;", "<").replaceAll("&gt;", ">").replaceAll("&amp;", "&");
  const entities = (text) => [...text.matchAll(/data-cf-entity="([^"]+)" data-cf-entity-label="([^"]*)"/gu)].map((match) => ({ id: match[1], label: unescape(match[2]) }));
  const rows = [];
  for (const variant of ["wide", "narrow"]) {
    const drawing = html.match(new RegExp(`<svg class="cf-fig-svg cf-fig-svg--${variant}"[\\s\\S]*?</svg>`, "u"))?.[0] ?? "";
    rows.push(...entities(drawing).map((entity) => ({ id: entity.id, variant, label: entity.label })));
  }
  const legend = html.match(/<ul class="cf-legend"[\s\S]*?<\/ul>/u)?.[0] ?? "";
  rows.push(...entities(legend).map((entity) => ({ id: entity.id, variant: null, label: entity.label })));
  rows.sort((left, right) => {
    const key = (row) => `${JSON.stringify(row.variant)}|${row.id}`;
    return key(left) < key(right) ? -1 : key(left) > key(right) ? 1 : 0;
  });
  if (JSON.stringify(rows) !== JSON.stringify(golden)) {
    throw new Error(`the grammar's entity table differs from entities/landing.json:\n${JSON.stringify(rows, null, 2)}`);
  }
}

// The page refuses an answer exactly as the server would (SPC-014 B6): both
// run the vectors in form-rules/parity.json, and a Rust test in
// codeflow-present asserts the same errors in the same order.
async function checkAnswerRuleParity() {
  const rules = await import("../src/form-rules.ts");
  const parity = JSON.parse(await readFile(join(crateRoot, "tests/fixtures/form-rules/parity.json"), "utf8"));
  const formats = { email: rules.isEmail, uri: rules.isUri, date: rules.isFullDate, "date-time": rules.isDateTime };
  for (const vector of parity.formats) {
    if (formats[vector.format](vector.value) !== vector.valid) {
      throw new Error(`form-rules ${vector.format} disagrees with the server on ${JSON.stringify(vector.value)}`);
    }
  }
  const forms = new Map(parity.document.blocks.map((block) => [block.id, rules.rulesFromBlock(block)]));
  for (const answer of parity.answers) {
    const draft = { outcome: answer.outcome, values: answer.values, rationales: answer.rationales, ...(answer.reason !== undefined ? { reason: answer.reason } : {}) };
    const errors = rules.validateAnswer(forms.get(answer.form), draft).map((error) => [error.field, error.code]);
    if (JSON.stringify(errors) !== JSON.stringify(answer.errors)) {
      throw new Error(`form-rules disagrees with the server on "${answer.name}": ${JSON.stringify(errors)}`);
    }
  }
  if (parity.answers.length < 30) throw new Error("form-rules parity lost its cases");
}

async function checkSelectorOffsets() {
  const { selectorFromOffsets } = await import("../src/selection.ts");
  const text = "Plan 🧭 carefully";
  const selector = selectorFromOffsets(text, 5, 7);
  if (selector.exact !== "🧭" || selector.start_utf16 !== 5 || selector.end_utf16 !== 7) {
    throw new Error("UTF-16 selector contract failed");
  }
  let rejected = false;
  try {
    selectorFromOffsets(text, -1, 2);
  } catch (error) {
    rejected = error instanceof RangeError;
  }
  if (!rejected) throw new Error("Invalid selector offsets were accepted");
}

function checkManifest(manifest) {
  if (manifest.schema_version !== 1) throw new Error("Unexpected asset manifest schema");
  const assets = manifest.service.assets;
  if (!Array.isArray(assets) || !assets.length) throw new Error("Service asset manifest is empty");
  for (const path of new Set(assets.map((asset) => asset.request_path))) {
    const variants = assets.filter((asset) => asset.request_path === path);
    if (variants.length !== 2 || !variants.some((a) => a.content_encoding === "br" && a.stored_path.endsWith(".br")) ||
        !variants.some((a) => a.content_encoding === "gzip" && a.stored_path.endsWith(".gz"))) {
      throw new Error(`Service asset must have exactly Brotli and gzip variants: ${path}`);
    }
  }
  const appPath = manifest.service.entrypoints["present.app"];
  const app = assets.find((asset) => asset.request_path === appPath);
  if (!app) throw new Error("Canonical app entrypoint is missing");
  assertLazyEntryPaths(app);
  // Negative controls: an extra dynamic import must fail the pin, whether its
  // prefix is new or repeats an allowed one.
  for (const extra of ["/app/assets/chunk-extra-AAAAAAAA.js", "/app/assets/chunk-syntax-ZZZZZZZZ.js"]) {
    const widened = { ...app, imports: [...app.imports, { request_path: extra, kind: "dynamic-import" }] };
    let widenedRefused = false;
    try {
      assertLazyEntryPaths(widened);
    } catch {
      widenedRefused = true;
    }
    if (!widenedRefused) throw new Error(`The lazy entry pin accepted an extra dynamic import ${extra}`);
  }
  const grammarChunks = assets.filter((asset) => /bash|diff|javascript|json|python|rust|toml|typescript|yaml/iu.test(asset.request_path));
  if (grammarChunks.length < 9) throw new Error("The nine curated grammar paths were not emitted separately");
  const exportAsset = manifest.export["present.export"];
  if (exportAsset.content_encoding !== "gzip" || !exportAsset.stored_path.endsWith(".gz")) {
    throw new Error("Universal export renderer must be one gzip payload");
  }
  if (!manifest.service.inline["present.prepaint"]?.csp_sha256?.startsWith("sha256-")) {
    throw new Error("Pre-paint script is missing its CSP hash");
  }
}

function checkExportGzipHeader(bytes) {
  if (bytes.length < 10 || bytes[0] !== 0x1f || bytes[1] !== 0x8b || bytes[2] !== 8 || bytes[3] !== 0 || bytes.readUInt32LE(4) !== 0 || bytes[9] !== 255) {
    throw new Error("gzip header must have no flags or mtime and fixed OS byte 255");
  }
}

// The app entry loads four reviewed chunks lazily: syntax highlighting,
// figure grammar, bundled fonts and export stage measurement. Anything else is a new lazy path to
// review, not a silent addition.
function assertLazyEntryPaths(app) {
  const paths = [...new Set(app.imports
    .filter((item) => item.kind === "dynamic-import")
    .map((item) => item.request_path))].sort();
  const lazy = paths
    .map((path) => path.match(/^\/app\/assets\/chunk-([a-z-]+)-[A-Z0-9]+\.js$/u)?.[1] ?? path)
    .sort();
  if (lazy.join(",") !== "figure,fonts,stage-measuring,syntax") {
    throw new Error(`The app entry's dynamic imports must be exactly one syntax, figure, fonts and stage-measuring chunk; found ${paths.join(", ")}`);
  }
}

function checkBinaryAttributes() {
  const paths = [
    "crates/codeflow-present/assets/service/qualification.js.br",
    "crates/codeflow-present/assets/service/qualification.js.gz",
    "crates/codeflow-present/assets/export/qualification.js.gz",
  ];
  const result = spawnSync("git", ["check-attr", "-z", "diff", "merge", "text", "--", ...paths], {
    cwd: repoRoot,
    encoding: "utf8",
    stdio: "pipe",
  });
  if (result.status !== 0) {
    throw new Error(`git check-attr failed\n${result.stdout}\n${result.stderr}`);
  }
  const fields = result.stdout.split("\0").filter(Boolean);
  const attributes = new Map();
  for (let index = 0; index < fields.length; index += 3) {
    attributes.set(`${fields[index]}:${fields[index + 1]}`, fields[index + 2]);
  }
  for (const path of paths) {
    for (const attribute of ["diff", "merge", "text"]) {
      if (attributes.get(`${path}:${attribute}`) !== "unset") {
        throw new Error(`${path} must declare the binary ${attribute} attribute`);
      }
    }
  }
}

async function treeDigest(root, ignoredNames = []) {
  const hash = createHash("sha256");
  const visit = async (directory, prefix = "") => {
    const entries = (await readdir(directory, { withFileTypes: true })).sort((left, right) => left.name.localeCompare(right.name));
    for (const entry of entries) {
      if (ignoredNames.includes(entry.name)) continue;
      const path = join(directory, entry.name);
      const relativePath = prefix ? `${prefix}/${entry.name}` : entry.name;
      if (entry.isDirectory()) await visit(path, relativePath);
      else {
        hash.update(relativePath).update("\0").update(await readFile(path)).update("\0");
      }
    }
  };
  await visit(root);
  return hash.digest("hex");
}

function run(command, args) {
  const result = spawnSync(command, args, { cwd: webRoot, encoding: "utf8", stdio: "pipe" });
  if (result.status !== 0) throw new Error(`${command} failed\n${result.stdout}\n${result.stderr}`);
}

async function checkFigureRuleParity() {
  const { validateDeclaration } = await import("../src/figure-grammar.mjs");
  const document = JSON.parse(await readFile(join(crateRoot, "tests/fixtures/contract-v2/documents/v2-framed.json"), "utf8"));
  const original = document.blocks.find(block => block.type === "figure").declaration;
  for (const [variant, width, valid] of [["wide", 119, false], ["wide", 120, true], ["wide", 720, true], ["wide", 721, false], ["narrow", 368, true], ["narrow", 369, false]]) {
    const declaration = structuredClone(original);
    declaration.figure[variant].width = width;
    let accepted = true;
    try { validateDeclaration(declaration); } catch { accepted = false; }
    if (accepted !== valid) throw new Error(`${variant}.width ${width}: expected ${valid}, got ${accepted}`);
  }
  const bad = structuredClone(original);
  bad.figure.facts[0].source = "facts.json";
  let refused = false;
  try { validateDeclaration(bad); } catch (error) { refused = error.message.includes("JSON source takes the json check"); }
  if (!refused) throw new Error("the grammar accepted a contains check on JSON");
}
