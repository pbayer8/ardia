import assert from "node:assert/strict";
import { test } from "node:test";
import { canonical } from "./canon.ts";

test("keys sort by UTF-16 code units, integer-like keys included, like canon.rs", () => {
  assert.equal(canonical({ b: 1, "10": 2, "2": 1.5 }), '{"10":2,"2":1.5,"b":1}');
  assert.equal(canonical({ b: 1, a: { z: [3, { y: true, x: null }], c: "é" }, "10": 2, "2": 1.5 }), '{"10":2,"2":1.5,"a":{"c":"é","z":[3,{"x":null,"y":true}]},"b":1}');
  assert.equal(canonical({ "￿": 1, "\u{10000}": 2 }), `{"\u{10000}":2,"￿":1}`);
});

test("a __proto__ key is written like any other key", () => {
  assert.equal(canonical(JSON.parse('{"__proto__":{"x":1},"a":2}')), '{"__proto__":{"x":1},"a":2}');
  assert.equal(canonical(JSON.parse('{"b":{"__proto__":[1]},"constructor":0}')), '{"b":{"__proto__":[1]},"constructor":0}');
});

test("undefined members are left out of objects and written as null in arrays", () => {
  assert.equal(canonical({ a: undefined, b: [undefined, 1], c: { z: 1, y: null } }), '{"b":[null,1],"c":{"y":null,"z":1}}');
});

test("numbers print the same as canon.rs", () => {
  const table: [number, string][] = [
    [-0, "0"],
    [0, "0"],
    [1e-6, "0.000001"],
    [1.5e-6, "0.0000015"],
    [1e-7, "1e-7"],
    [-1.5e-9, "-1.5e-9"],
    [0.1, "0.1"],
    [123.456, "123.456"],
    [1.2345678901234568e20, "123456789012345680000"],
    [1e21, "1e+21"],
    [2 ** -25, "2.9802322387695312e-8"],
    [-(2 ** -25), "-2.9802322387695312e-8"],
    [1.5e300, "1.5e+300"],
    [-42, "-42"],
    [9_007_199_254_740_993, "9007199254740992"],
    [18446744073709551615, "18446744073709552000"],
  ];
  for (const [value, text] of table) assert.equal(canonical(value), text, String(value));
});

test("empty array slots are written as null, like JSON.stringify", () => {
  assert.equal(canonical([, 1]), "[null,1]");
  assert.equal(canonical({ a: [1, , 3] }), '{"a":[1,null,3]}');
  assert.equal(canonical(new Array(2)), "[null,null]");
});
