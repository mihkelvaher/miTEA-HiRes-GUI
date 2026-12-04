#!/usr/bin/env node
// Download the pinned uv release for the current (or given) Rust target triple and place it
// where Tauri expects a sidecar: src-tauri/binaries/uv-<triple>[.exe].
// The archive's SHA-256 is checked against the checksum published with the release.
//
//   node scripts/fetch-uv.mjs                 # host triple (from rustc)
//   node scripts/fetch-uv.mjs x86_64-pc-windows-msvc
import { createHash } from "node:crypto";
import { execFileSync } from "node:child_process";
import { chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

export const UV_VERSION = "0.13.13";
const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const triple = process.argv[2] || execFileSync("rustc", ["--print", "host-tuple"]).toString().trim();
const windows = triple.includes("windows");
const asset = `uv-${triple}.${windows ? "zip" : "tar.gz"}`;
const outDir = join(root, "src-tauri", "binaries");
const out = join(outDir, `uv-${triple}${windows ? ".exe" : ""}`);
const stamp = `${out}.version`;

if (existsSync(out) && existsSync(stamp) && readFileSafe(stamp) === UV_VERSION) {
  console.log(`uv ${UV_VERSION} already present: ${out}`);
  process.exit(0);
}

const base = `https://github.com/astral-sh/uv/releases/download/${UV_VERSION}`;
const get = async (url) => {
  const r = await fetch(url);
  if (!r.ok) throw new Error(`${url}: HTTP ${r.status}`);
  return Buffer.from(await r.arrayBuffer());
};

const expected = (await get(`${base}/${asset}.sha256`)).toString().trim().split(/\s+/)[0];
const archive = await get(`${base}/${asset}`);
const actual = createHash("sha256").update(archive).digest("hex");
if (actual !== expected) throw new Error(`checksum mismatch for ${asset}: ${actual} != ${expected}`);

const work = mkdtempSync(join(tmpdir(), "uv-"));
const file = join(work, asset);
writeFileSync(file, archive);
// bsdtar (macOS, Windows 10+) extracts both .tar.gz and .zip
execFileSync("tar", ["-xf", file, "-C", work]);
const exe = findFile(work, windows ? "uv.exe" : "uv");
if (!exe) throw new Error("uv binary not found in archive");
mkdirSync(outDir, { recursive: true });
copyFileSync(exe, out);
if (!windows) chmodSync(out, 0o755);
writeFileSync(stamp, UV_VERSION);
console.log(`uv ${UV_VERSION} → ${out}`);

function findFile(dir, name) {
  for (const e of readdirSync(dir)) {
    const p = join(dir, e);
    if (statSync(p).isDirectory()) {
      const f = findFile(p, name);
      if (f) return f;
    } else if (e === name) return p;
  }
  return null;
}
function readFileSafe(p) {
  try { return readFileSync(p, "utf8").trim(); } catch { return ""; }
}
