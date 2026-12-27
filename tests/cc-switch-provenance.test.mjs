import test from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { verify, source } from "../scripts/check-cc-switch.mjs";

test("rejects_altered_source and an incomplete attribution", async () => {
  const license = await readFile("third_party/cc-switch/LICENSE");
  assert.equal(verify("LICENSE", license), true);
  assert.throws(() => verify("LICENSE", Buffer.concat([license, Buffer.from("edited")])));
  assert.equal(source.commit.length, 40);
  assert.ok((await readFile("THIRD_PARTY_NOTICES.md", "utf8")).includes(license.toString().trim()));
});

test("all locked sources have a verifiable import and test map", async () => {
  const { validateManifest } = await import("../scripts/check-cc-switch.mjs");
  await validateManifest(source);
  assert.equal(Object.keys(source.assets).length, 18);
  for (const breakMap of [
    (item) => {
      item.version = "0.0.0";
    },
    (item) => {
      delete item.assets["src/assets/agents/agy.svg"];
    },
    (item) => {
      delete item.ports["src-tauri/src/jsonc_document.rs"];
    },
    (item) => {
      item.ports["src-tauri/src/live/engine.rs"].tests.plan_writes_nothing_and_refuses_broken_files =
        "invented_case";
    },
    (item) => {
      item.ports["src-tauri/src/opencode_config.rs"].local = "src-tauri/src/no-such-module.rs";
    },
    (item) => {
      item.files["src-tauri/src/config.rs"] = "1".repeat(64);
    },
    (item) => {
      item.ports["src-tauri/src/live/patch/json.rs"].tests = {};
    },
  ]) {
    const changed = structuredClone(source);
    breakMap(changed);
    await assert.rejects(validateManifest(changed));
  }
});
