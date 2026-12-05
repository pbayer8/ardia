import assert from "node:assert/strict";
import { test } from "node:test";
import { folderChildren } from "./folders.ts";

function acyclic(parents: Map<string, string>) {
  return [...parents.keys()].every((key) => {
    const seen = new Set([key]);
    for (let at = key; parents.has(at); ) {
      at = parents.get(at)!;
      if (seen.has(at)) return false;
      seen.add(at);
    }
    return true;
  });
}

test("folder cycles break to the fallback", () => {
  const parents = new Map([["a", "b"], ["b", "a"], ["c", "bar"]]);
  const children = folderChildren(parents, ["a", "b", "c"], "other");
  assert.equal(parents.get("a"), "other");
  assert.deepEqual(children.get("other"), ["a"]);
  assert.deepEqual(children.get("a"), ["b"]);
  assert.deepEqual(children.get("bar"), ["c"]);
});

test("a cycle broken to a fallback inside it leaves no cycle behind, like order.rs", () => {
  for (const order of [["a", "b", "other"], ["other", "a", "b"], ["b", "other", "a"]]) {
    const parents = new Map([["a", "b"], ["b", "a"], ["other", "a"]]);
    const children = folderChildren(parents, order, "other");
    assert.ok(acyclic(parents), `${order} left ${[...parents]}`);
    assert.equal(parents.has("other"), false, `${order} left ${[...parents]}`);
    assert.equal([...children.values()].reduce((n, list) => n + list.length, 0), parents.size);
  }
});
