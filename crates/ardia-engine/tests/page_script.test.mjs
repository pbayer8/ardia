import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { URL as NativeURL } from "node:url";
import vm from "node:vm";

const SVG_NS = "http://www.w3.org/2000/svg";
const XHTML_NS = "http://www.w3.org/1999/xhtml";
const XLINK_NS = "http://www.w3.org/1999/xlink";
const defaultScriptPath = new NativeURL("../src/page_script.js", import.meta.url);

function loadPageScript(scriptPath = process.env.PAGE_SCRIPT_PATH || defaultScriptPath) {
  const source = readFileSync(scriptPath, "utf8");
  const messages = [];
  const listeners = new WeakMap();
  const timers = new Map();
  let nextTimerId = 0;
  let nowMs = 1000;
  let userActive = true;
  const openCalls = [];
  let drmReject = null;

  const targetOf = (receiver) => (receiver && typeof receiver === "object" ? receiver : sandbox);
  const bucketFor = (receiver) => {
    const key = targetOf(receiver);
    let list = listeners.get(key);
    if (!list) {
      list = [];
      listeners.set(key, list);
    }
    return list;
  };

  class EventTarget {
    addEventListener(type, fn, options) {
      const capture = typeof options === "boolean" ? options : !!(options && options.capture);
      const list = bucketFor(this);
      if (!list.some((entry) => entry.type === type && entry.fn === fn && entry.capture === capture)) {
        list.push({ type, fn, capture });
      }
    }
    removeEventListener(type, fn, options) {
      const capture = typeof options === "boolean" ? options : !!(options && options.capture);
      const list = listeners.get(targetOf(this));
      if (!list) return;
      const index = list.findIndex((entry) => entry.type === type && entry.fn === fn && entry.capture === capture);
      if (index >= 0) list.splice(index, 1);
    }
    dispatchEvent(event) {
      const key = targetOf(this);
      const list = [...(listeners.get(key) ?? [])];
      for (const entry of list) {
        if (entry.type !== event.type) continue;
        entry.fn.call(key, event);
        if (event._stopped) break;
      }
      return !event.defaultPrevented;
    }
  }

  class Event {
    constructor(type, init = {}) {
      this.type = type;
      this.isTrusted = init.isTrusted ?? true;
      this._timeStamp = init.timeStamp ?? 100;
      this._cancelable = init.cancelable ?? true;
      this._defaultPrevented = false;
      this._stopped = false;
      this._path = init.path ?? [];
      this._target = init.target ?? null;
      this._eventPhase = init.eventPhase ?? 2;
    }
    get timeStamp() {
      return this._timeStamp;
    }
    get cancelable() {
      return this._cancelable;
    }
    get defaultPrevented() {
      return this._defaultPrevented;
    }
    get target() {
      return this._target;
    }
    get eventPhase() {
      return this._eventPhase;
    }
    composedPath() {
      return this._path;
    }
    preventDefault() {
      if (this._cancelable) this._defaultPrevented = true;
    }
    stopImmediatePropagation() {
      this._stopped = true;
    }
  }

  class MouseEvent extends Event {
    constructor(type, init = {}) {
      super(type, init);
      this._clientX = init.clientX ?? 20;
      this._clientY = init.clientY ?? 30;
      this._screenX = init.screenX ?? 20;
      this._screenY = init.screenY ?? 30;
      this._button = init.button ?? 0;
      this._altKey = !!init.altKey;
      this._shiftKey = !!init.shiftKey;
      this._metaKey = !!init.metaKey;
      this._ctrlKey = !!init.ctrlKey;
    }
    get clientX() {
      return this._clientX;
    }
    get clientY() {
      return this._clientY;
    }
    get screenX() {
      return this._screenX;
    }
    get screenY() {
      return this._screenY;
    }
    get button() {
      return this._button;
    }
    get altKey() {
      return this._altKey;
    }
    get shiftKey() {
      return this._shiftKey;
    }
    get metaKey() {
      return this._metaKey;
    }
    get ctrlKey() {
      return this._ctrlKey;
    }
  }

  class WheelEvent extends MouseEvent {
    constructor(type, init = {}) {
      super(type, init);
      this._deltaY = init.deltaY ?? 0;
    }
    get deltaY() {
      return this._deltaY;
    }
  }

  class PageTransitionEvent extends Event {
    constructor(type, init = {}) {
      super(type, init);
      this._persisted = !!init.persisted;
    }
    get persisted() {
      return this._persisted;
    }
  }

  class DataTransfer {
    constructor(dropEffect = "none") {
      this._dropEffect = dropEffect;
    }
    get dropEffect() {
      return this._dropEffect;
    }
  }

  class DragEvent extends MouseEvent {
    constructor(type, init = {}) {
      super(type, init);
      this._dataTransfer = init.dataTransfer ?? new DataTransfer();
    }
    get dataTransfer() {
      return this._dataTransfer;
    }
  }

  class Node extends EventTarget {
    constructor({ nodeType = 1, baseURI = "https://site.example/dir/page", parentElement = null } = {}) {
      super();
      this._nodeType = nodeType;
      this._baseURI = baseURI;
      this._parentElement = parentElement;
      this._connected = true;
    }
    get nodeType() {
      return this._nodeType;
    }
    get baseURI() {
      return this._baseURI;
    }
    get isConnected() {
      return this._connected;
    }
    get parentElement() {
      return this._parentElement;
    }
  }

  class Element extends Node {
    constructor({ localName, namespaceURI = XHTML_NS, baseURI, attrs = {}, nsAttrs = {}, parentElement = null } = {}) {
      super({ nodeType: 1, baseURI, parentElement });
      this._localName = localName;
      this._namespaceURI = namespaceURI;
      this._attrs = new Map(Object.entries(attrs));
      this._nsAttrs = new Map(Object.entries(nsAttrs));
    }
    get localName() {
      return this._localName;
    }
    get namespaceURI() {
      return this._namespaceURI;
    }
    hasAttribute(name) {
      return this._attrs.has(name);
    }
    getAttribute(name) {
      return this._attrs.has(name) ? this._attrs.get(name) : null;
    }
    getAttributeNS(ns, name) {
      const key = `${ns}\0${name}`;
      return this._nsAttrs.has(key) ? this._nsAttrs.get(key) : null;
    }
    setAttribute(name, value) {
      this._attrs.set(name, String(value));
    }
    closest(selector) {
      if (selector === "a[href]") {
        let cur = this;
        while (cur) {
          if (cur._localName === "a" && cur.hasAttribute("href")) return cur;
          cur = cur._parentElement;
        }
      }
      return null;
    }
  }

  class HTMLElement extends Element {
    constructor(init = {}) {
      super(init);
      this._contentEditable = !!init.isContentEditable;
    }
    get isContentEditable() {
      return this._contentEditable;
    }
    click() {
      this.dispatchEvent(new MouseEvent("click", { target: this, path: [this] }));
    }
  }

  class HTMLAnchorElement extends HTMLElement {
    constructor(init = {}) {
      super({ ...init, localName: "a", namespaceURI: XHTML_NS });
    }
    get href() {
      const raw = this.getAttribute("href");
      return raw === null ? "" : new NativeURL(raw, this._baseURI).href;
    }
  }

  class HTMLAreaElement extends HTMLElement {
    constructor(init = {}) {
      super({ ...init, localName: "area", namespaceURI: XHTML_NS });
    }
    get href() {
      const raw = this.getAttribute("href");
      return raw === null ? "" : new NativeURL(raw, this._baseURI).href;
    }
  }

  class HTMLMediaElement extends HTMLElement {
    constructor(init = {}) {
      super({ ...init, localName: "video", namespaceURI: XHTML_NS });
      this._paused = true;
    }
    get paused() {
      return this._paused;
    }
    play() {
      this._paused = false;
      return Promise.resolve();
    }
    pause() {
      this._paused = true;
    }
  }

  class Selection {
    get isCollapsed() {
      return true;
    }
  }

  class Document extends Node {
    constructor() {
      super({ nodeType: 9, baseURI: "https://site.example/dir/page" });
      this.readyState = "complete";
      this.documentElement = new HTMLElement({ localName: "html" });
      this.body = new HTMLElement({ localName: "body" });
      this.head = new HTMLElement({ localName: "head" });
    }
    get pointerLockElement() {
      return null;
    }
    get fullscreenElement() {
      return null;
    }
    querySelector() {
      return null;
    }
    querySelectorAll() {
      return [];
    }
    getSelection() {
      return new Selection();
    }
    createElement(tag) {
      return tag === "a" ? new HTMLAnchorElement() : new HTMLElement({ localName: tag });
    }
    hasFocus() {
      return true;
    }
  }

  class UserActivation {
    get isActive() {
      return userActive;
    }
  }

  class MediaKeyStatusMap {
    forEach() {}
  }

  class MediaKeySession extends EventTarget {
    get keyStatuses() {
      return new MediaKeyStatusMap();
    }
    update() {
      return Promise.resolve();
    }
  }

  class MediaKeys {
    createSession() {
      return new MediaKeySession();
    }
  }

  class MediaKeySystemAccess {
    constructor(keySystem) {
      this._keySystem = keySystem;
    }
    get keySystem() {
      return this._keySystem;
    }
    createMediaKeys() {
      return Promise.resolve(new MediaKeys());
    }
  }

  const activation = new UserActivation();

  class Navigator {
    constructor() {
      this.mediaSession = null;
    }
    get userActivation() {
      return activation;
    }
    requestMediaKeySystemAccess(keySystem) {
      if (drmReject) return Promise.reject(drmReject);
      return Promise.resolve(new MediaKeySystemAccess(keySystem));
    }
  }

  class PageURL {
    #inner;
    constructor(raw, base) {
      this.#inner = new NativeURL(raw, base);
    }
    get href() {
      return this.#inner.href;
    }
    set href(value) {
      this.#inner.href = value;
    }
    get hostname() {
      return this.#inner.hostname;
    }
  }

  class MutationObserver {
    observe() {}
    disconnect() {}
  }

  const document = new Document();
  const navigator = new Navigator();
  const sandbox = {
    location: {
      protocol: "https:",
      origin: "https://site.example",
      hostname: "site.example",
      href: "https://site.example/dir/page",
    },
    performance: {
      now: () => nowMs,
      timeOrigin: 0,
    },
    document,
    navigator,
    EventTarget,
    Event,
    MouseEvent,
    WheelEvent,
    PageTransitionEvent,
    DataTransfer,
    DragEvent,
    Node,
    Element,
    HTMLElement,
    HTMLAnchorElement,
    HTMLAreaElement,
    HTMLMediaElement,
    Selection,
    Document,
    UserActivation,
    Navigator,
    MediaKeySystemAccess,
    MediaKeys,
    MediaKeySession,
    MediaKeyStatusMap,
    URL: PageURL,
    MutationObserver,
    isSecureContext: false,
    addEventListener: EventTarget.prototype.addEventListener,
    removeEventListener: EventTarget.prototype.removeEventListener,
    dispatchEvent: EventTarget.prototype.dispatchEvent,
    setTimeout: (fn, ms = 0) => {
      const id = ++nextTimerId;
      timers.set(id, { fn, ms });
      return id;
    },
    clearTimeout: (id) => {
      timers.delete(id);
    },
    requestAnimationFrame: () => 0,
    queueMicrotask: (fn) => Promise.resolve().then(fn),
    getComputedStyle: () => ({ backgroundColor: "rgb(255, 255, 255)" }),
    matchMedia: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }),
  };

  Object.defineProperties(sandbox, {
    devicePixelRatio: { get: () => 2, configurable: true },
    innerWidth: { get: () => 1280, configurable: true },
    innerHeight: { get: () => 800, configurable: true },
    open: {
      value: (...args) => {
        openCalls.push(args);
        return null;
      },
      writable: true,
      configurable: true,
      enumerable: true,
    },
  });

  sandbox.window = sandbox;
  sandbox.top = sandbox;
  sandbox.self = sandbox;

  const context = vm.createContext(sandbox);
  const installer = vm.runInContext(source, context);
  const receive = installer((kind, json) => {
    messages.push({ kind, data: JSON.parse(json) });
  });

  const flushTimers = () => {
    while (timers.size > 0) {
      const batch = [...timers.entries()];
      timers.clear();
      for (const [, entry] of batch) entry.fn();
    }
  };

  const peekElement = (element) => {
    const path = [element, document, sandbox];
    sandbox.dispatchEvent(new MouseEvent("mousedown", { altKey: true, clientX: 50, clientY: 60, timeStamp: 200, path, target: element }));
    sandbox.dispatchEvent(new MouseEvent("mouseup", { altKey: true, clientX: 50, clientY: 60, timeStamp: 210, path, target: element }));
  };

  return {
    context,
    sandbox,
    document,
    navigator,
    messages,
    openCalls,
    receive,
    flushTimers,
    peekElement,
    setUserActive: (value) => {
      userActive = value;
    },
    setDrmReject: (error) => {
      drmReject = error;
    },
    createSvgLink: ({ href, xlinkHref, baseURI = "https://site.example/dir/page" } = {}) => {
      const attrs = href !== undefined ? { href } : {};
      const nsAttrs = xlinkHref !== undefined ? { [`${XLINK_NS}\0href`]: xlinkHref } : {};
      return new Element({ localName: "a", namespaceURI: SVG_NS, baseURI, attrs, nsAttrs });
    },
    createHtmlLink: ({ href, baseURI = "https://site.example/dir/page" } = {}) =>
      new HTMLAnchorElement({ attrs: href !== undefined ? { href } : {}, baseURI }),
    DragEvent,
    DataTransfer,
  };
}

test("SVG link href and xlink:href resist a page overriding URL.prototype.href", () => {
  const env = loadPageScript();
  env.receive("peekConfig", JSON.stringify({ modifier: "alt" }));

  vm.runInContext(
    `
      Object.defineProperty(URL.prototype, "href", {
        get() { return "https://spoofed.example/override"; },
        set() {},
        configurable: true,
      });
    `,
    env.context,
  );

  env.peekElement(env.createSvgLink({ href: "../docs/guide" }));
  env.peekElement(env.createSvgLink({ xlinkHref: "https://xlink.example/target" }));

  vm.runInContext(
    `
      Object.defineProperty(URL.prototype, "href", {
        get() { throw new Error("blocked href getter"); },
        set() { throw new Error("blocked href setter"); },
        configurable: true,
      });
    `,
    env.context,
  );

  env.peekElement(env.createSvgLink({ href: "/after-throw" }));

  vm.runInContext(
    `
      Object.defineProperty(URL.prototype, "href", {
        value: "https://spoofed.example/data",
        writable: true,
        configurable: true,
      });
    `,
    env.context,
  );

  env.peekElement(env.createSvgLink({ href: "/after-data" }));

  const peeks = env.messages.filter((m) => m.kind === "peek").map((m) => m.data.url);
  assert.deepEqual(peeks, [
    "https://site.example/docs/guide",
    "https://xlink.example/target",
    "https://site.example/after-throw",
    "https://site.example/after-data",
  ]);
});

test("window.open URL resolution resists a page overriding URL.prototype.href", () => {
  const env = loadPageScript();
  env.setUserActive(true);

  vm.runInContext(
    `
      Object.defineProperty(URL.prototype, "href", {
        get() { return "https://spoofed.example/popup"; },
        set() {},
        configurable: true,
      });
    `,
    env.context,
  );

  env.sandbox.open("../popup/view?x=1", "_blank");

  vm.runInContext(
    `
      Object.defineProperty(URL.prototype, "href", {
        get() { throw new Error("blocked href getter"); },
        set() { throw new Error("blocked href setter"); },
        configurable: true,
      });
    `,
    env.context,
  );

  env.sandbox.open("https://other.example/launch", "_blank");

  vm.runInContext(
    `
      Object.defineProperty(URL.prototype, "href", {
        value: "https://spoofed.example/data",
        writable: true,
        configurable: true,
      });
    `,
    env.context,
  );

  env.sandbox.open("/after-data", "_blank");

  const opened = env.messages.filter((m) => m.kind === "newTabLink").map((m) => m.data.url);
  assert.deepEqual(opened, [
    "https://site.example/popup/view?x=1",
    "https://other.example/launch",
    "https://site.example/after-data",
  ]);
  assert.equal(env.openCalls.length, 3);
});

const REGEXP_EXEC_OVERRIDES = [
  "RegExp.prototype.exec = () => null;",
  'RegExp.prototype.exec = () => { throw new Error("blocked exec"); };',
];

test("link peek and window.open scheme checks resist RegExp.prototype.exec overrides", () => {
  for (const override of REGEXP_EXEC_OVERRIDES) {
    const env = loadPageScript();
    env.receive("peekConfig", JSON.stringify({ modifier: "alt" }));
    env.setUserActive(true);

    vm.runInContext(override, env.context);

    env.peekElement(env.createSvgLink({ href: "/regex-peek" }));
    env.sandbox.open("/regex-open", "_blank");

    assert.deepEqual(
      env.messages.filter((m) => m.kind === "peek").map((m) => m.data.url),
      ["https://site.example/regex-peek"],
    );
    assert.deepEqual(
      env.messages.filter((m) => m.kind === "newTabLink").map((m) => m.data.url),
      ["https://site.example/regex-open"],
    );
  }
});

test("link drop scheme check resists RegExp.prototype.exec overrides", () => {
  for (const override of REGEXP_EXEC_OVERRIDES) {
    const env = loadPageScript();

    vm.runInContext(override, env.context);

    const htmlLink = env.createHtmlLink({ href: "https://drop.example/item" });
    env.document.dispatchEvent(
      new env.DragEvent("dragstart", {
        target: htmlLink,
        screenX: 100,
        screenY: 100,
        clientX: 100,
        clientY: 100,
      }),
    );
    env.document.dispatchEvent(
      new env.DragEvent("dragend", {
        target: htmlLink,
        screenX: 200,
        screenY: 100,
        clientX: 200,
        clientY: 100,
        dataTransfer: new env.DataTransfer("none"),
      }),
    );

    assert.deepEqual(
      env.messages.filter((m) => m.kind === "linkDrop").map((m) => m.data.url),
      ["https://drop.example/item"],
    );
  }
});

test("DRM key system check resists RegExp.prototype.exec overrides", async () => {
  for (const override of REGEXP_EXEC_OVERRIDES) {
    const env = loadPageScript();
    env.setUserActive(true);
    env.setDrmReject(new Error("not supported"));

    vm.runInContext(override, env.context);

    await assert.rejects(
      () => env.navigator.requestMediaKeySystemAccess("com.widevine.alpha", [{}]),
      /not supported/,
    );
    await Promise.resolve();
    env.flushTimers();

    assert.deepEqual(
      env.messages.filter((m) => m.kind === "drm").map((m) => m.data),
      [{ keySystem: "com.widevine.alpha", stage: "access" }],
    );
  }
});
