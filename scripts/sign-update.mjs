// Signs a release's installer so installed copies of QuickSwitch take it as an update, and writes
// the release's update feed, dist/latest.json. The Release workflow runs it after the build and
// attaches latest.json to the release. The app refuses an installer whose size, SHA-256 or
// Ed25519 signature doesn't match the feed and the public key built into it (src/update.rs).
//
//   node scripts/sign-update.mjs              sign dist/QuickSwitch-<Cargo version>-setup.exe
//   node scripts/sign-update.mjs --new-key    make the key pair (once per repository)
//
// The private key comes from the UPDATE_SIGNING_KEY environment variable (the PEM text; a
// repository secret in GitHub Actions), or from --key <file>, or from
// ~/Secrets/quickswitch-updates/signing-key.pem. When UPDATE_PUBLIC_KEY is set too (the
// repository variable the build bakes in), the two must belong together.

import { createHash, createPrivateKey, createPublicKey, generateKeyPairSync, sign, verify } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const DEFAULT_KEY = join(homedir(), "Secrets", "quickswitch-updates", "signing-key.pem");

/** The name the Release workflow gives the installer of `version`. */
export function installerName(version) {
  return `QuickSwitch-${version}-setup.exe`;
}

/** `## [X.Y.Z] - date` sections of CHANGELOG.md with their bullets as plain text, newest first. */
export function parseChangelog(text) {
  const out = [];
  let inComment = false;
  for (const line of text.split(/\r?\n/)) {
    const t = line.trim();
    if (inComment) {
      inComment = !t.includes("-->");
      continue;
    }
    if (t.startsWith("<!--")) {
      inComment = !t.includes("-->");
      continue;
    }
    const head = /^## \[([^\]]+)\]\s*-?\s*(.*)$/.exec(t);
    if (head) {
      out.push({ version: head[1].trim(), date: head[2].trim(), changes: [] });
      continue;
    }
    const current = out.at(-1);
    if (!current) continue;
    const bullet = /^[-*] (.*)$/.exec(line);
    if (bullet) current.changes.push(plain(bullet[1]));
    else if (t && !t.startsWith("#") && /^\s/.test(line) && current.changes.length) {
      current.changes[current.changes.length - 1] += ` ${plain(t)}`;
    }
  }
  return out;
}

/** Markdown marks removed: **bold**, `code`, [text](address). */
export function plain(text) {
  return text
    .trim()
    .replace(/\[([^\]]*)\]\([^)]*\)/g, "$1")
    .replace(/\*\*/g, "")
    .replace(/`/g, "");
}

function parts(version) {
  const m = /^v?(\d+)\.(\d+)\.(\d+)$/.exec(version.trim());
  return m ? m.slice(1).map(Number) : null;
}

function compare(a, b) {
  for (let i = 0; i < 3; i++) if (a[i] !== b[i]) return a[i] - b[i];
  return 0;
}

/** This version's section and the ones before it, newest first, at most 20. */
export function changesUpTo(sections, version) {
  const v = parts(version);
  if (!v) throw new Error(`Unreadable version ${version}`);
  const upTo = sections.filter((s) => {
    const p = parts(s.version);
    return p && compare(p, v) <= 0;
  });
  if (!upTo.length || upTo[0].version !== version) throw new Error(`CHANGELOG.md has no section for ${version}.`);
  return upTo.slice(0, 20);
}

/** The raw 32-byte Ed25519 public key, base64, as the app expects it. */
export function publicKeyBase64(key) {
  const der = createPublicKey(key).export({ type: "spki", format: "der" });
  return der.subarray(der.length - 32).toString("base64");
}

/** latest.json for an installer. */
export function latestJson({ version, bytes, signature, changes, publishedAt }) {
  return {
    version,
    installer: installerName(version),
    size: bytes.length,
    sha256: createHash("sha256").update(bytes).digest("hex"),
    signature,
    changes,
    publishedAt,
  };
}

function cargoVersion() {
  const m = /^version\s*=\s*"([^"]+)"/m.exec(readFileSync(join(root, "Cargo.toml"), "utf8"));
  if (!m) throw new Error("No version in Cargo.toml");
  return m[1];
}

function newKey(out) {
  if (existsSync(out)) throw new Error(`${out} already exists; keep using it (a new key breaks updates for installed copies).`);
  const { privateKey } = generateKeyPairSync("ed25519");
  mkdirSync(dirname(out), { recursive: true });
  writeFileSync(out, privateKey.export({ type: "pkcs8", format: "pem" }), { mode: 0o600 });
  console.log(`Key written to ${out}. Copy it to your password manager.`);
  console.log(`Public key (repository variable UPDATE_PUBLIC_KEY): ${publicKeyBase64(privateKey)}`);
}

function signRelease(keyFile) {
  const pem = process.env.UPDATE_SIGNING_KEY || readFileSync(keyFile, "utf8");
  const privateKey = createPrivateKey(pem);
  const expected = process.env.UPDATE_PUBLIC_KEY?.trim();
  if (expected && expected !== publicKeyBase64(privateKey)) {
    throw new Error("UPDATE_PUBLIC_KEY doesn't belong to the signing key: installed copies would refuse this release.");
  }
  const version = cargoVersion();
  const installer = join(root, "dist", installerName(version));
  if (!existsSync(installer)) throw new Error(`No installer at ${installer}; build it first (scripts/package.ps1).`);
  const bytes = readFileSync(installer);
  const signature = sign(null, bytes, privateKey).toString("base64");
  if (!verify(null, bytes, createPublicKey(privateKey), Buffer.from(signature, "base64"))) {
    throw new Error("The new signature does not verify.");
  }
  const changes = changesUpTo(parseChangelog(readFileSync(join(root, "CHANGELOG.md"), "utf8")), version);
  const latest = latestJson({ version, bytes, signature, changes, publishedAt: new Date().toISOString() });
  const out = join(root, "dist", "latest.json");
  writeFileSync(out, `${JSON.stringify(latest, null, 2)}\n`);
  console.log(`Signed ${installerName(version)} (${bytes.length} bytes); wrote ${out}`);
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  const args = process.argv.slice(2);
  const at = (flag) => {
    const i = args.indexOf(flag);
    return i >= 0 ? args[i + 1] : undefined;
  };
  try {
    if (args.includes("--new-key")) newKey(at("--out") ?? DEFAULT_KEY);
    else signRelease(at("--key") ?? DEFAULT_KEY);
  } catch (e) {
    console.error(e.message);
    process.exit(1);
  }
}
