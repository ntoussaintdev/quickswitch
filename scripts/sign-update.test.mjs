// node --test scripts/sign-update.test.mjs
import assert from "node:assert/strict";
import { createPublicKey, generateKeyPairSync, sign, verify } from "node:crypto";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import { changesUpTo, installerName, latestJson, parseChangelog, plain, publicKeyBase64 } from "./sign-update.mjs";

const SAMPLE = `# Changelog
<!--
## [9.9.9] - ignored
-->
## [0.5.0] - 2026-12-12
### Added
- **Updates**: see \`Settings\` and the [page](https://x.y).
- Wrapped
  line.
## [0.4.4] - 2026-11-29
- Older.
`;

test("changelog sections become plain lines", () => {
  const s = parseChangelog(SAMPLE);
  assert.deepEqual(
    s.map((v) => v.version),
    ["0.5.0", "0.4.4"],
  );
  assert.deepEqual(s[0].changes, ["Updates: see Settings and the page.", "Wrapped line."]);
  assert.equal(s[0].date, "2026-12-12");
  assert.equal(plain("a [b](c) **d**"), "a b d");
});

test("changes start at the version and need its section", () => {
  const s = parseChangelog(SAMPLE);
  assert.deepEqual(
    changesUpTo(s, "0.4.4").map((v) => v.version),
    ["0.4.4"],
  );
  assert.throws(() => changesUpTo(s, "0.6.0"), /no section/);
});

test("the real changelog has the Cargo version on top", () => {
  const version = /^version\s*=\s*"([^"]+)"/m.exec(readFileSync(new URL("../Cargo.toml", import.meta.url), "utf8"))[1];
  const s = parseChangelog(readFileSync(new URL("../CHANGELOG.md", import.meta.url), "utf8"));
  assert.equal(changesUpTo(s, version)[0].version, version);
});

test("latest.json carries size, checksum and a signature that verifies", () => {
  const { privateKey } = generateKeyPairSync("ed25519");
  const bytes = Buffer.from("installer");
  const signature = sign(null, bytes, privateKey).toString("base64");
  const latest = latestJson({ version: "0.5.0", bytes, signature, changes: [], publishedAt: "now" });
  assert.equal(latest.installer, installerName("0.5.0"));
  assert.equal(latest.size, 9);
  assert.match(latest.sha256, /^[0-9a-f]{64}$/);
  assert.ok(verify(null, bytes, createPublicKey(privateKey), Buffer.from(latest.signature, "base64")));
  assert.equal(Buffer.from(publicKeyBase64(privateKey), "base64").length, 32);
});
