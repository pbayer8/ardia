import assert from "node:assert/strict";
import { test } from "node:test";
import { emptyScope } from "../scopeState.ts";
import { buildView } from "./view.ts";

test("a device named after an Object.prototype member is a send target only once it has been seen", () => {
  const app = emptyScope();
  const record = (v: unknown) => ({ h: "0mwwsalis.0000.x", v, o: ["x", 1] as [string, number] });
  app.records["prof:p1"] = record({ n: "Personal", d: true });
  for (const id of ["toString", "constructor", "mac"]) app.records[`dev:${id}`] = record({ n: id, f: ["send"] });
  const own = emptyScope();
  own.seen = { mac: 10 };
  const view = buildView({ app, "p:p1": own }, "phone");
  assert.deepEqual(view.profiles[0]!.sendTargets, ["mac"]);
  own.seen = JSON.parse('{"mac":10,"toString":20}');
  assert.deepEqual(buildView({ app, "p:p1": own }, "phone").profiles[0]!.sendTargets, ["toString", "mac"]);
});
