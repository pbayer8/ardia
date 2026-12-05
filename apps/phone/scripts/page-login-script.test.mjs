import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import vm from "node:vm";

const source = join(dirname(fileURLToPath(import.meta.url)), "../../../packages/phone/android/src/main/java/com/ardia/logins/PageLoginScript.kt");
const script = readFileSync(source, "utf8").split('val script: String = """\n')[1].split('\n""".trim()')[0].replaceAll("${'$'}", "$").replaceAll("$BRIDGE", "ardiaLogins");

function page({ protocol = "https:", bridgeIsEventTarget = false, subframe = false } = {}) {
  const sent = [];
  const bridgeListeners = [];
  let draws = 6;
  class Event {
    constructor(type, options = {}) {
      this.type = type;
      Object.assign(this, options);
    }
  }
  class EventTarget {
    constructor() {
      this.listeners = {};
    }
    addEventListener(type, listener) {
      if (!(this instanceof EventTarget)) throw new TypeError("Illegal invocation");
      (this.listeners[type] ??= []).push(listener);
    }
    dispatchEvent(event) {
      for (const listener of this.listeners[event.type] ?? []) listener(event);
      return true;
    }
  }
  class HTMLElement extends EventTarget {
    focus() {
      if (document.activeElement === this) return;
      document.activeElement = this;
      window.dispatchEvent(new Event("focusin", { target: this, isTrusted: true }));
    }
  }
  const values = new WeakMap();
  class HTMLInputElement extends HTMLElement {
    constructor(type, name) {
      super();
      this.tagName = "INPUT";
      this.type = type;
      this.attributes = { type, name };
      this.form = null;
      this.disabled = false;
      this.readOnly = false;
      this.isConnected = true;
      values.set(this, "");
    }
    getAttribute(name) {
      return this.attributes[name] ?? null;
    }
    getClientRects() {
      return [{}];
    }
    compareDocumentPosition(other) {
      return inputs.indexOf(other) > inputs.indexOf(this) ? 4 : 2;
    }
  }
  Object.defineProperty(HTMLInputElement.prototype, "value", {
    get() {
      return values.get(this);
    },
    set(value) {
      if (this.throwOnSet || (this.type === "file" && value !== "")) throw new Error("InvalidStateError");
      values.set(this, value);
    },
  });
  const form = { id: "login", querySelectorAll: (selector) => (selector.includes("password") ? [password] : inputs) };
  const username = new HTMLInputElement("text", "username");
  const password = new HTMLInputElement("password", "password");
  username.form = form;
  password.form = form;
  const inputs = [username, password];
  const document = { activeElement: null, querySelectorAll: (selector) => (selector.includes("password") ? [password] : inputs) };
  username.ownerDocument = document;
  password.ownerDocument = document;
  const bridge = bridgeIsEventTarget
    ? new EventTarget()
    : {
        postMessage: (message) => sent.push(message),
        addEventListener: (type, listener) => bridgeListeners.push([type, listener]),
      };
  if (bridgeIsEventTarget) bridge.postMessage = (message) => sent.push(message);
  const window = new EventTarget();
  const context = vm.createContext(window);
  Object.assign(window, {
    window,
    top: subframe ? {} : window,
    ardiaLogins: bridge,
    addEventListener: (type, listener) => EventTarget.prototype.addEventListener.call(window, type, listener),
    document,
    Uint8Array,
    location: { protocol },
    crypto: { getRandomValues: (array) => array.fill((draws += 1) % 256) },
    EventTarget,
    HTMLElement,
    HTMLInputElement,
    Event,
    Node: { DOCUMENT_POSITION_FOLLOWING: 4 },
    JSON,
    Object,
    Array,
    Map,
    WeakRef,
    setTimeout: (callback) => callback(),
  });
  vm.runInContext(script, context);
  const focus = (element, isTrusted = true) => {
    document.activeElement = element;
    window.dispatchEvent(new Event("focusin", { target: element, isTrusted }));
  };
  const deliver = (data) => {
    for (const [type, listener] of bridgeListeners) if (type === "message") listener({ data });
    if (bridgeIsEventTarget) bridge.dispatchEvent(new Event("message", { data }));
  };
  return { sent, username, password, focus, deliver, bridgeListeners, document };
}

const reportOf = (message) => JSON.parse(message.slice("loginField:".length));

test("a trusted focus on a login field reports only its token, a fresh field id and its kind, and a fill with them fills both fields", () => {
  const p = page();
  assert.equal(p.bridgeListeners.length, 1);
  p.focus(p.password);
  assert.equal(p.sent.length, 1);
  const report = p.sent[0];
  assert.match(report, /^loginField:\{"t":"[0-9a-f]{32}","f":"[0-9a-f]{32}","p":true\}$/);
  const { t: token, f: field } = reportOf(report);
  const heard = [];
  for (const type of ["input", "change"]) p.password.addEventListener(type, (event) => heard.push(`${event.type} ${event.bubbles}`));
  const atUsernameInput = [];
  p.username.addEventListener("input", () => atUsernameInput.push(p.password.value));
  p.deliver(`loginFill:${JSON.stringify({ t: token, f: field, u: "ada", p: "s3cret" })}`);
  assert.equal(p.username.value, "ada");
  assert.equal(p.password.value, "s3cret");
  assert.deepEqual(heard, ["input true", "change true"]);
  assert.deepEqual(atUsernameInput, ["s3cret"], "both values are written before any page handler runs");
  assert.equal(p.sent.length, 2);
  assert.equal(p.sent[1], `loginFilled:${JSON.stringify({ t: token, f: field })}`);
});

test("every report mints a new field id, a field id fills once, and an unknown one is refused", () => {
  const p = page();
  p.focus(p.password);
  p.focus(p.username);
  const [first, second] = p.sent.map(reportOf);
  assert.notEqual(first.f, second.f);
  assert.equal(first.t, second.t);
  p.deliver(`loginFill:${JSON.stringify({ t: first.t, f: "0".repeat(32), u: "ada", p: "s3cret" })}`);
  assert.equal(p.password.value, "");
  assert.equal(p.sent.at(-1), `loginFillRefused:${JSON.stringify({ t: first.t, f: "0".repeat(32) })}`);
  p.deliver(`loginFill:${JSON.stringify({ t: second.t, f: second.f, u: "ada", p: "s3cret" })}`);
  assert.equal(p.password.value, "s3cret");
  p.password.value = "";
  p.deliver(`loginFill:${JSON.stringify({ t: second.t, f: second.f, u: "ada", p: "again" })}`);
  assert.equal(p.password.value, "");
  assert.equal(p.sent.at(-1), `loginFillRefused:${JSON.stringify({ t: second.t, f: second.f })}`);
});

test("a fill for a field that changed after the report is refused and writes nothing", () => {
  const changes = [
    (p) => {
      p.password.type = "text";
    },
    (p) => {
      p.password.form = { id: "other", querySelectorAll: () => [] };
    },
    (p) => {
      p.password.isConnected = false;
    },
    (p) => {
      p.document.activeElement = null;
    },
  ];
  for (const change of changes) {
    const p = page();
    p.focus(p.password);
    const { t: token, f: field } = reportOf(p.sent[0]);
    change(p);
    p.deliver(`loginFill:${JSON.stringify({ t: token, f: field, u: "ada", p: "s3cret" })}`);
    assert.equal(p.password.value, "");
    assert.equal(p.username.value, "");
    assert.equal(p.sent.at(-1), `loginFillRefused:${JSON.stringify({ t: token, f: field })}`);
  }
});

test("a write that throws or a username swapped to a file input refuses, replies and leaves the script listening", () => {
  for (const change of [(p) => (p.username.throwOnSet = true), (p) => (p.password.throwOnSet = true), (p) => (p.username.type = "file")]) {
    const p = page();
    p.focus(p.password);
    const { t: token, f: field } = reportOf(p.sent[0]);
    change(p);
    p.deliver(`loginFill:${JSON.stringify({ t: token, f: field, u: "ada", p: "s3cret" })}`);
    assert.equal(p.sent.at(-1), `loginFillRefused:${JSON.stringify({ t: token, f: field })}`);
    assert.equal(p.password.value, "");
    const before = p.sent.length;
    p.document.activeElement = null;
    p.focus(p.password);
    assert.equal(p.sent.length, before + 1, "the next focus still reports");
    assert.match(p.sent.at(-1), /^loginField:/);
  }
});

test("a subframe never reports and never listens", () => {
  const p = page({ subframe: true });
  assert.equal(p.bridgeListeners.length, 0);
  p.focus(p.password);
  assert.equal(p.sent.length, 0);
});

test("a fill with another token, a scripted focus or a plain http page does nothing", () => {
  const p = page();
  p.focus(p.password, false);
  assert.equal(p.sent.length, 0);
  p.focus(p.password);
  p.deliver(`loginFill:${JSON.stringify({ t: "f".repeat(32), f: reportOf(p.sent[0]).f, u: "ada", p: "s3cret" })}`);
  p.deliver("loginFill:{not json");
  assert.equal(p.password.value, "");
  const plain = page({ protocol: "http:" });
  plain.focus(plain.password);
  assert.equal(plain.sent.length, 0);
});
