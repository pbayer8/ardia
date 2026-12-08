import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const workflow = readFileSync(fileURLToPath(new URL("../../.github/workflows/release.yml", import.meta.url)), "utf8");
const job = (name) => {
  const start = workflow.indexOf(`\n  ${name}:\n`);
  assert.ok(start >= 0, `release.yml has no ${name} job`);
  const next = workflow.slice(start + 1).search(/\n  [a-z][a-z0-9-]*:\n/);
  return workflow.slice(start, next < 0 ? undefined : start + 1 + next);
};
const step = (text, name) => {
  const steps = text.split(/\n(?=      - )/);
  const found = steps.find((candidate) => candidate.includes(`name: ${name}\n`));
  assert.ok(found, `no step named ${name}`);
  return found;
};

test("the Intel engine is fetched with the release checkout's bundler from the table the availability check chose, for the port's engine key", () => {
  const build = job("intel-build");
  const check = step(build, "Intel engine");
  assert.match(check, /echo "ARDIACORE_ENGINE_TABLE=\$table" >> "\$GITHUB_ENV"/);
  assert.match(check, /\$GITHUB_WORKSPACE\/packages\/ardiacore\/prebuilt-engines-mac-x64\.tsv/);
  const fetch = step(build, "Fetch the Intel engine");
  assert.match(fetch, /PORT_SHA: \$\{\{ needs\.preflight\.outputs\.port_sha \}\}/);
  assert.match(fetch, /git fetch --no-tags --depth 1 origin "\$PORT_SHA"/);
  assert.match(fetch, /release_key=\$\(engine\/engine-key\.sh --platform macos "\$PORT_SHA"\)\n\s+\[ "\$release_key" = "\$key" \]/);
  assert.match(fetch, /"\$GITHUB_WORKSPACE\/scripts\/build-gpui-macos\.sh" --release --arch x86_64 --engine-commit "\$PORT_SHA" --print-framework/);
  assert.doesNotMatch(fetch, /"\$GPUI_TREE\/scripts\/build-gpui-macos\.sh"/);
});

test("the Intel jobs never gate the Apple Silicon publish", () => {
  assert.doesNotMatch(job("publish"), /intel-/);
  assert.match(job("intel-publish"), /needs\.publish\.result == 'success' && needs\.intel-sign\.result == 'success'/);
});
