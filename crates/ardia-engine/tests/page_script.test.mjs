import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { URL as NativeURL } from "node:url";
import vm from "node:vm";

const SVG_NS = "http://www.w3.org/2000/svg";
const XHTML_NS = "http://www.w3.org/1999/xhtml";
const XLINK_NS = "http://www.w3.org/1999/xlink";
const defaultScriptPath = new NativeURL("../src/page_script.js", import.meta.url);

function loadPageScript({ scriptPath = process.env.PAGE_SCRIPT_PATH || defaultScriptPath, top = true, idle = false, viewport = { width: 1280, height: 800 }, overrides = {} } = {}) {
  const source = readFileSync(scriptPath, "utf8");
  const messages = [];
  const frames = [];
  const idles = [];
  const observed = [];
  let layoutReads = 0;
  let pageColor = "rgb(255, 255, 255)";
  const listeners = new WeakMap();
  const timers = new Map();
  let nextTimerId = 0;
  let nowMs = 1000;
  let userActive = true;
  const openCalls = [];
  let drmReject = null;
  let keysReject = null;
  let pageMedia = [];
  let pageHosts = [];

  let contextGlobal = null;
  const targetOf = (receiver) => (receiver && typeof receiver === "object" && receiver !== contextGlobal ? receiver : sandbox);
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
    querySelectorAll(selector) {
      if (selector === "*") return pageHosts;
      return selector === "video, audio" || selector === "video" ? pageMedia : [];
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
    elementFromPoint() {
      layoutReads++;
      return null;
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
      if (keysReject) return Promise.reject(keysReject);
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
    observe(target, options) {
      observed.push({ target, options });
    }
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
    requestAnimationFrame: (fn) => frames.push(fn),
    queueMicrotask: (fn) => Promise.resolve().then(fn),
    getComputedStyle: (el) => (el && el._style ? el._style : { backgroundColor: pageColor }),
    matchMedia: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }),
  };

  Object.defineProperties(sandbox, {
    devicePixelRatio: { get: () => 2, configurable: true },
    innerWidth: { get: () => viewport.width, configurable: true },
    innerHeight: { get: () => viewport.height, configurable: true },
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

  if (idle) sandbox.requestIdleCallback = (fn, options) => idles.push({ fn, options });
  Object.assign(sandbox, overrides);
  sandbox.window = sandbox;
  sandbox.navigation = new EventTarget();
  sandbox.top = top ? sandbox : { document: {} };
  sandbox.parent = sandbox.top;
  sandbox.self = sandbox;

  const context = vm.createContext(sandbox);
  contextGlobal = vm.runInContext("globalThis", context);
  const installer = vm.runInContext(source, context);
  const receive = installer((kind, json) => {
    messages.push({ kind, data: JSON.parse(json) });
  });

  const runFrames = () => {
    for (const fn of frames.splice(0)) fn(nowMs);
  };
  const runIdle = ({ timedOut = false } = {}) => {
    for (const { fn } of idles.splice(0)) fn({ didTimeout: timedOut, timeRemaining: () => (timedOut ? 0 : 50) });
  };
  const pendingDelays = () => [...timers.values()].map((entry) => entry.ms);
  const dispatchAlong = (path, event) => {
    const target = path[path.length - 1];
    const fire = (node, capture) => {
      for (const entry of [...(listeners.get(targetOf(node)) ?? [])]) {
        if (event._stopped) return;
        if (entry.type === event.type && (node === target || entry.capture === capture)) entry.fn.call(node, event);
      }
    };
    const ancestors = path.slice(0, -1);
    for (const node of ancestors) fire(node, true);
    fire(target, null);
    if (event.bubbles) for (const node of [...ancestors].reverse()) fire(node, false);
  };
  const listenerTypes = (target) => (listeners.get(target) ?? []).map((entry) => entry.type);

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
    runFrames,
    runIdle,
    idles,
    frames,
    observed,
    pendingDelays,
    listenerTypes,
    dispatchAlong,
    layoutReads: () => layoutReads,
    setPageColor: (css) => {
      pageColor = css;
    },
    peekElement,
    setUserActive: (value) => {
      userActive = value;
    },
    setDrmReject: (error) => {
      drmReject = error;
    },
    setKeysReject: (error) => {
      keysReject = error;
    },
    setPageMedia: (media) => {
      pageMedia = media;
    },
    setPageHosts: (hosts) => {
      pageHosts = hosts;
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

const shownVideo = (env, { width = 640, height = 360, style } = {}) => {
  const video = new env.sandbox.HTMLMediaElement();
  video.readyState = 0;
  video.currentTime = 0;
  video.getBoundingClientRect = () => ({ width, height });
  if (style) video._style = style;
  return video;
};

const shadowHostOf = (media) => ({
  shadowRoot: { querySelectorAll: (selector) => (selector === "video, audio" ? media : []) },
});

const refuseWidevineKeys = (env, times = 1) => refuseKeys(env, "com.widevine.alpha", times);

const refuseKeys = async (env, keySystem, times = 1, { clicked = false } = {}) => {
  env.setUserActive(clicked);
  env.setKeysReject(new Error("CDM Factory creation failed."));
  const access = await env.navigator.requestMediaKeySystemAccess(keySystem, [{}]);
  for (let i = 0; i < times; i++) await assert.rejects(() => access.createMediaKeys(), /CDM Factory creation failed/);
  await Promise.resolve();
};

const drmReports = (env) => env.messages.filter((m) => m.kind === "drm").map((m) => m.data);
const graceTimers = (env) => env.pendingDelays().filter((ms) => ms === 5000).length;
const mediaEvent = (type, target) => ({ type, target, bubbles: false, isTrusted: true });

test("Widevine keys refused for a player set up without a click offer WebKit once nothing plays", async () => {
  const env = loadPageScript();
  env.setPageMedia([shownVideo(env)]);
  await refuseWidevineKeys(env);
  assert.equal(graceTimers(env), 1);
  assert.deepEqual(drmReports(env), []);
  env.flushTimers();
  assert.deepEqual(drmReports(env), [{ keySystem: "com.widevine.alpha", stage: "createMediaKeys" }]);
});

test("Widevine keys refused without a click stay quiet when the page's video plays anyway", async () => {
  const env = loadPageScript();
  const video = shownVideo(env);
  env.setPageMedia([video]);
  await refuseWidevineKeys(env);
  video.readyState = 4;
  video.currentTime = 3;
  env.flushTimers();
  assert.deepEqual(drmReports(env), []);
});

test("Widevine keys refused without a click in a capability check with no video stay quiet", async () => {
  const env = loadPageScript();
  await refuseWidevineKeys(env);
  assert.equal(graceTimers(env), 0);
  env.flushTimers();
  assert.deepEqual(drmReports(env), []);
});

test("Widevine keys refused without a click in a zero-size background frame stay quiet", async () => {
  const env = loadPageScript({ top: false, viewport: { width: 0, height: 0 } });
  env.setPageMedia([shownVideo(env)]);
  await refuseWidevineKeys(env);
  env.flushTimers();
  assert.deepEqual(drmReports(env), []);
});

test("Widevine keys refused without a click in a subframe with a shown video stay quiet, but a click there still offers", async () => {
  const quiet = loadPageScript({ top: false });
  quiet.setPageMedia([shownVideo(quiet)]);
  await refuseWidevineKeys(quiet);
  assert.equal(graceTimers(quiet), 0);
  quiet.flushTimers();
  assert.deepEqual(drmReports(quiet), []);

  const clicked = loadPageScript({ top: false });
  clicked.setPageMedia([shownVideo(clicked)]);
  clicked.setKeysReject(new Error("CDM Factory creation failed."));
  clicked.setUserActive(true);
  const access = await clicked.navigator.requestMediaKeySystemAccess("com.widevine.alpha", [{}]);
  await assert.rejects(() => access.createMediaKeys(), /CDM Factory creation failed/);
  await Promise.resolve();
  clicked.flushTimers();
  assert.deepEqual(drmReports(clicked), [{ keySystem: "com.widevine.alpha", stage: "createMediaKeys" }]);
});

test("Widevine keys refused without a click beside a CSS-hidden video stay quiet", async () => {
  for (const style of [{ visibility: "hidden" }, { visibility: "collapse" }, { display: "none" }, { opacity: "0" }]) {
    const env = loadPageScript();
    env.setPageMedia([shownVideo(env, { style })]);
    await refuseWidevineKeys(env);
    assert.equal(graceTimers(env), 0, JSON.stringify(style));
    env.flushTimers();
    assert.deepEqual(drmReports(env), [], JSON.stringify(style));
  }
});

test("a shown video inside an open shadow root counts as the player, and its playing cancels the offer", async () => {
  const shown = loadPageScript();
  shown.setPageHosts([shadowHostOf([shownVideo(shown)])]);
  await refuseWidevineKeys(shown);
  shown.flushTimers();
  assert.deepEqual(drmReports(shown), [{ keySystem: "com.widevine.alpha", stage: "createMediaKeys" }]);

  const played = loadPageScript();
  const video = shownVideo(played);
  const host = shadowHostOf([video]);
  played.setPageHosts([host]);
  await refuseWidevineKeys(played);
  assert.equal(graceTimers(played), 1);
  played.dispatchAlong([host.shadowRoot, video], mediaEvent("playing", video));
  assert.equal(graceTimers(played), 0);
  played.flushTimers();
  assert.deepEqual(drmReports(played), []);
});

test("repeated key refusals arm one offer, and a non-bubbling playing on the video cancels it", async () => {
  const env = loadPageScript();
  const video = shownVideo(env);
  env.setPageMedia([video]);
  await refuseWidevineKeys(env, 4);
  assert.equal(graceTimers(env), 1);
  video.readyState = 4;
  video.currentTime = 1;
  env.dispatchAlong([env.sandbox, env.document, video], mediaEvent("playing", video));
  assert.equal(graceTimers(env), 0);
  video.readyState = 0;
  video.currentTime = 0;
  env.flushTimers();
  assert.deepEqual(drmReports(env), []);
});

test("a pending key refusal offer is dropped when the page leaves or its address changes", async () => {
  const left = loadPageScript();
  left.setPageMedia([shownVideo(left)]);
  await refuseWidevineKeys(left);
  left.sandbox.dispatchEvent({ type: "pagehide", isTrusted: true });
  assert.equal(graceTimers(left), 0);
  left.flushTimers();
  assert.deepEqual(drmReports(left), []);

  const moved = loadPageScript();
  moved.setPageMedia([shownVideo(moved)]);
  await refuseWidevineKeys(moved);
  moved.sandbox.location.href = "https://site.example/dir/other";
  moved.flushTimers();
  assert.deepEqual(drmReports(moved), []);
});

test("a refusal on the page navigated to replaces the offer pending from the page before", async () => {
  const env = loadPageScript();
  env.setPageMedia([shownVideo(env)]);
  await refuseWidevineKeys(env);
  env.sandbox.location.href = "https://site.example/watch/b";
  await refuseWidevineKeys(env);
  assert.equal(graceTimers(env), 1);
  env.flushTimers();
  assert.deepEqual(drmReports(env), [{ keySystem: "com.widevine.alpha", stage: "createMediaKeys" }]);
});

test("an offer pending from a page left and returned to within the grace period never fires", async () => {
  for (const [target, type] of [["navigation", "currententrychange"], ["window", "popstate"]]) {
    const env = loadPageScript();
    env.setPageMedia([shownVideo(env)]);
    const start = env.sandbox.location.href;
    await refuseWidevineKeys(env);
    const fireOn = target === "navigation" ? env.sandbox.navigation : env.sandbox;
    env.sandbox.location.href = "https://site.example/watch/b";
    fireOn.dispatchEvent({ type, isTrusted: true });
    env.sandbox.location.href = start;
    fireOn.dispatchEvent({ type, isTrusted: true });
    assert.equal(graceTimers(env), 0, type);
    env.flushTimers();
    assert.deepEqual(drmReports(env), [], type);
  }
});

test("an offer replaced after a same-document move reports the new page's key system", async () => {
  const env = loadPageScript();
  env.setPageMedia([shownVideo(env)]);
  await refuseKeys(env, "com.widevine.alpha");
  env.sandbox.location.href = "https://site.example/watch/b";
  await refuseKeys(env, "com.microsoft.playready");
  env.flushTimers();
  assert.deepEqual(drmReports(env), [{ keySystem: "com.microsoft.playready", stage: "createMediaKeys" }]);
});

test("a shadow-root video playing cancels the offer a click armed in a subframe", async () => {
  const env = loadPageScript({ top: false });
  const video = shownVideo(env);
  const host = shadowHostOf([video]);
  env.setPageHosts([host]);
  await refuseKeys(env, "com.widevine.alpha", 1, { clicked: true });
  assert.equal(graceTimers(env), 1);
  env.dispatchAlong([host.shadowRoot, video], mediaEvent("playing", video));
  assert.equal(graceTimers(env), 0);
  env.flushTimers();
  assert.deepEqual(drmReports(env), []);
});

test("a Widevine probe refused without a click stays quiet", async () => {
  const env = loadPageScript();
  env.setUserActive(false);
  env.setDrmReject(new Error("not supported"));
  await assert.rejects(() => env.navigator.requestMediaKeySystemAccess("com.widevine.alpha", [{}]), /not supported/);
  await Promise.resolve();
  env.flushTimers();
  assert.deepEqual(drmReports(env), []);
});

const TOP_FRAME_ONLY_MESSAGES = ["theme", "scroll", "selection", "pinch"];

test("a subframe runs none of the top frame's theme, scroll, selection or pinch work", () => {
  const env = loadPageScript({ top: false, idle: true });
  assert.deepEqual(
    env.messages.filter((m) => m.kind === "hello").map((m) => m.data.top),
    [false],
  );
  assert.equal(env.layoutReads(), 0);
  assert.deepEqual(env.observed, []);
  assert.deepEqual(env.pendingDelays().filter((ms) => ms >= 300), []);
  assert.equal(env.listenerTypes(env.document).includes("selectionchange"), false);
  assert.equal(env.listenerTypes(env.sandbox).includes("load"), false);
  env.flushTimers();
  env.runIdle();
  env.runFrames();
  assert.equal(env.layoutReads(), 0);
  assert.deepEqual(env.messages.filter((m) => TOP_FRAME_ONLY_MESSAGES.includes(m.kind)), []);
});

test("the top frame reports its theme at once and watches the page for changes", () => {
  const env = loadPageScript({ idle: true });
  assert.deepEqual(
    env.messages.filter((m) => m.kind === "theme").map((m) => m.data),
    [{ color: "#FFFFFF", source: "background" }],
  );
  assert.ok(env.layoutReads() > 0);
  assert.ok(env.observed.some((o) => o.target === env.document.head && o.options.childList));
  assert.ok(env.observed.some((o) => o.target === env.document.body && o.options.attributes));
  assert.ok(env.listenerTypes(env.document).includes("selectionchange"));
});

test("the top frame's later theme checks wait for an idle moment before reading layout", () => {
  const env = loadPageScript({ idle: true });
  const readsAtStart = env.layoutReads();
  env.runFrames();
  assert.deepEqual(env.pendingDelays().filter((ms) => ms >= 300).sort((a, b) => a - b), [300, 1000, 3000]);
  env.flushTimers();
  assert.equal(env.frames.length, 0, "a checkpoint asks for no frame before the page is idle");
  assert.equal(env.layoutReads(), readsAtStart);
  assert.equal(env.idles.length, 3);
  for (const { options } of env.idles) assert.ok(options.timeout > 0 && options.timeout <= 1000, `bounded wait: ${options.timeout}`);
  env.runIdle();
  assert.equal(env.frames.length, 1, "the idle checks share one frame");
  env.runFrames();
  assert.ok(env.layoutReads() > readsAtStart);
});

test("without requestIdleCallback the top frame's later theme checks still run", () => {
  const env = loadPageScript();
  const readsAtStart = env.layoutReads();
  env.runFrames();
  env.flushTimers();
  assert.equal(env.frames.length, 1);
  env.runFrames();
  assert.ok(env.layoutReads() > readsAtStart);
});

test("a page whose background changes after load gets its new tint from the idle check, idle or timed out", () => {
  for (const timedOut of [false, true]) {
    const env = loadPageScript({ idle: true });
    env.runFrames();
    env.setPageColor("rgb(20, 30, 40)");
    env.flushTimers();
    assert.equal(env.messages.filter((m) => m.kind === "theme").length, 1, "nothing re-reads the page before the idle check");
    env.runIdle({ timedOut });
    env.runFrames();
    assert.deepEqual(
      env.messages.filter((m) => m.kind === "theme").map((m) => m.data),
      [
        { color: "#FFFFFF", source: "background" },
        { color: "#141E28", source: "background" },
      ],
      `timedOut: ${timedOut}`,
    );
  }
});

function scrollingPage() {
  let now = 1000;
  let y = 0;
  let nextTimer = 0;
  const timers = new Map();
  const frames = [];
  const reads = { style: 0, hits: 0 };
  const env = loadPageScript({ overrides: {
    performance: { now: () => now, timeOrigin: 0 },
    setTimeout: (fn, ms = 0) => {
      timers.set(++nextTimer, { fn, due: now + ms });
      return nextTimer;
    },
    clearTimeout: (id) => timers.delete(id),
    requestAnimationFrame: (fn) => frames.push(fn),
    getComputedStyle: () => {
      reads.style++;
      return { backgroundColor: "rgb(255, 255, 255)", position: "static", colorScheme: "normal", scrollSnapType: "none", writingMode: "horizontal-tb" };
    },
  } });
  const scroller = { scrollHeight: 20000, clientHeight: 800, clientWidth: 1280 };
  Object.defineProperty(scroller, "scrollTop", { get: () => y });
  env.document.scrollingElement = scroller;
  env.document.elementFromPoint = () => {
    reads.hits++;
    return null;
  };
  Object.defineProperty(env.sandbox, "scrollY", { get: () => y, configurable: true });
  const settle = (ms) => {
    const end = now + ms;
    for (;;) {
      for (const fn of frames.splice(0)) fn(now);
      const due = [...timers.entries()].filter(([, t]) => t.due <= now);
      if (!due.length && !frames.length) {
        if (now >= end) break;
        now = Math.min(end, now + 8);
        continue;
      }
      for (const [id, t] of due) {
        timers.delete(id);
        t.fn();
      }
    }
  };
  const gesture = (frameCount, step, target = env.document) => {
    for (let i = 0; i < frameCount; i++) {
      env.sandbox.dispatchEvent(new env.sandbox.WheelEvent("wheel", { deltaY: step }));
      if (target === env.document) y += step;
      now += 8;
      env.sandbox.dispatchEvent(new env.sandbox.Event("scroll", { target }));
      page.framesAsked += frames.length;
      for (const fn of frames.splice(0)) fn(now);
      for (const [id, t] of [...timers.entries()].filter(([, t]) => t.due <= now)) {
        timers.delete(id);
        t.fn();
      }
    }
  };
  settle(4000);
  reads.style = 0;
  reads.hits = 0;
  const scrollStates = () => env.messages.filter((m) => m.kind === "scroll").map((m) => m.data.state);
  const page = { env, reads, gesture, settle, scrollStates, framesAsked: 0 };
  return page;
}

test("a scroll gesture costs one theme sample when it leaves the top and one when it settles, and no direction work by default", () => {
  const page = scrollingPage();
  page.gesture(60, 40);
  assert.equal(page.reads.hits, 3, "elementFromPoint calls during the gesture");
  assert.ok(page.reads.style <= 2, `${page.reads.style} computed-style reads during the gesture`);
  assert.deepEqual(page.scrollStates(), []);
  page.settle(400);
  assert.equal(page.reads.hits, 6, "one more sample once the gesture settles");
  assert.deepEqual(page.scrollStates(), []);
});

test("scroll direction is measured only while the host asks for it", () => {
  const page = scrollingPage();
  page.env.receive("scrollDirection", "true");
  page.gesture(10, 40);
  page.settle(400);
  assert.deepEqual(page.scrollStates(), ["down"]);
  page.gesture(5, -40);
  page.settle(400);
  assert.deepEqual(page.scrollStates(), ["down", "up"]);
  page.env.receive("scrollDirection", "false");
  const style = page.reads.style;
  page.gesture(20, 40);
  assert.deepEqual(page.scrollStates(), ["down", "up"]);
  assert.ok(page.reads.style - style <= 2, `${page.reads.style - style} computed-style reads once switched off`);
});

test("scrolling an inner scroller asks for no frame per scroll and samples the theme once it settles", () => {
  const page = scrollingPage();
  const inner = new page.env.sandbox.HTMLElement({ localName: "div" });
  page.gesture(60, 40, inner);
  assert.equal(page.framesAsked, 0);
  assert.equal(page.reads.hits, 0);
  page.settle(400);
  assert.equal(page.reads.hits, 3);
});

test("a page back from the cache or out of a prerender asks for the scroll direction setting and follows the answer", () => {
  const page = scrollingPage();
  const asks = () => page.env.messages.filter((m) => m.kind === "scrollDirectionAsk").length;
  assert.equal(asks(), 0);
  page.env.sandbox.dispatchEvent(new page.env.sandbox.PageTransitionEvent("pageshow", { persisted: false }));
  assert.equal(asks(), 0);
  page.env.sandbox.dispatchEvent(new page.env.sandbox.PageTransitionEvent("pageshow", { persisted: true }));
  assert.equal(asks(), 1);
  page.env.document.dispatchEvent(new page.env.sandbox.Event("prerenderingchange"));
  assert.equal(asks(), 2);
  for (let i = 0; i < 50; i++) {
    page.env.sandbox.dispatchEvent(new page.env.sandbox.PageTransitionEvent("pageshow", { persisted: true, isTrusted: false }));
    page.env.document.dispatchEvent(new page.env.sandbox.Event("prerenderingchange", { isTrusted: false }));
  }
  assert.equal(asks(), 2, "a page's own synthetic events never reach the host");
  page.env.receive("scrollDirection", "true");
  page.gesture(10, 40);
  page.settle(400);
  assert.deepEqual(page.scrollStates(), ["down"]);
});

test("the toolbar tint is sampled at once when the page returns to the top and never mid-page", () => {
  const page = scrollingPage();
  page.gesture(60, 40);
  page.settle(400);
  page.reads.hits = 0;
  page.framesAsked = 0;
  page.gesture(30, -20);
  assert.equal(page.reads.hits, 0, "mid-page scrolling samples nothing");
  assert.equal(page.framesAsked, 0, "mid-page scrolling asks for no frame");
  page.gesture(90, -20);
  assert.equal(page.reads.hits, 3, "returning to the top samples before the gesture settles");
  page.settle(400);
  assert.equal(page.reads.hits, 6);
});

test("switching scroll direction off and on starts from where the page is", () => {
  const page = scrollingPage();
  page.env.receive("scrollDirection", "true");
  page.gesture(10, 40);
  page.settle(400);
  page.env.receive("scrollDirection", "false");
  page.gesture(10, -40);
  page.settle(400);
  page.env.receive("scrollDirection", "true");
  page.settle(400);
  assert.deepEqual(page.scrollStates(), ["down"]);
  page.gesture(10, 40);
  page.settle(400);
  assert.deepEqual(page.scrollStates(), ["down", "down"]);
});

const peekedLinkClick = (env, link, init = {}) => {
  const click = new env.sandbox.MouseEvent("click", { timeStamp: 210, path: [link, env.document, env.sandbox], target: link, ...init });
  env.sandbox.dispatchEvent(click);
  return click;
};

test("a scripted click fired before the peeked link's own click leaves the peek in charge of that click", () => {
  const env = loadPageScript();
  env.receive("peekConfig", JSON.stringify({ modifier: "alt" }));
  const link = env.createHtmlLink({ href: "/peeked" });
  env.peekElement(link);
  assert.deepEqual(
    env.messages.filter((m) => m.kind === "peek").map((m) => m.data.url),
    ["https://site.example/peeked"],
  );
  const scripted = peekedLinkClick(env, link, { isTrusted: false, timeStamp: 211 });
  assert.equal(scripted.defaultPrevented, false);
  const native = peekedLinkClick(env, link);
  assert.equal(native.defaultPrevented, true, "the link's own click doesn't also navigate the page");
  assert.equal(peekedLinkClick(env, link).defaultPrevented, false, "the peek only swallows its own click");
});

test("a page replacing addEventListener and removeEventListener can't break a peek", () => {
  const env = loadPageScript();
  env.receive("peekConfig", JSON.stringify({ modifier: "alt" }));
  vm.runInContext("addEventListener = function () {}; removeEventListener = function () {};", env.context);
  const link = env.createHtmlLink({ href: "/guarded" });
  env.peekElement(link);
  assert.deepEqual(
    env.messages.filter((m) => m.kind === "peek").map((m) => m.data.url),
    ["https://site.example/guarded"],
  );
  assert.equal(peekedLinkClick(env, link).defaultPrevented, true);
});

const EYE_PAGE = `
  class HTMLInputElement extends HTMLElement {
    constructor() {
      super({ localName: "input" });
      this.type = "text";
      this.value = "";
    }
    getBoundingClientRect() {
      return { width: 240, height: 32, left: 0, right: 240, top: 0, bottom: 32 };
    }
    focus() {}
    setSelectionRange() {}
  }
  globalThis.HTMLInputElement = HTMLInputElement;
  const eye = { host: null, button: null };
  document.documentElement.appendChild = () => {};
  document.createElement = (tag) => {
    const handlers = {};
    const button = { style: {}, innerHTML: "", handlers, addEventListener(type, fn) { handlers[type] = fn; } };
    const host = { localName: tag, style: {}, isConnected: true, contains: () => false, attachShadow: () => ({ innerHTML: "", querySelector: () => button }) };
    eye.host = host;
    eye.button = button;
    return host;
  };
  eye;
`;

const typeIntoFocused = (env, input, value) => {
  input.value = value;
  env.document.dispatchEvent(new env.sandbox.Event("input", { target: input }));
};

test("a focused text field that turns into a password field still gets the reveal eye once typed into", () => {
  const env = loadPageScript();
  const eye = vm.runInContext(EYE_PAGE, env.context);
  const input = vm.runInContext("new HTMLInputElement()", env.context);
  env.document.activeElement = input;
  env.document.dispatchEvent(new env.sandbox.Event("focusin", { target: input }));
  input.type = "password";
  typeIntoFocused(env, input, "hunter2");
  assert.ok(eye.host, "the eye was created");
  assert.equal(eye.host.style.display, "block");
});

const PAGE_LISTENER_OVERRIDES = {
  "window's own methods": "addEventListener = function () {}; removeEventListener = function () {};",
  "Window.prototype": `
    class Window extends EventTarget {}
    globalThis.Window = Window;
    Object.setPrototypeOf(globalThis, Window.prototype);
    delete globalThis.addEventListener;
    delete globalThis.removeEventListener;
    Window.prototype.addEventListener = function () {};
    Window.prototype.removeEventListener = function () {};
  `,
};

for (const [style, windowOverride] of Object.entries(PAGE_LISTENER_OVERRIDES))
  test(`a page replacing addEventListener on Document.prototype and ${style} can't keep a revealed password from being hidden again`, () => {
    const env = loadPageScript();
    const eye = vm.runInContext(EYE_PAGE, env.context);
    vm.runInContext(`Document.prototype.addEventListener = function () {}; Document.prototype.removeEventListener = function () {}; ${windowOverride}`, env.context);
    assert.equal(typeof vm.runInContext("window.addEventListener", env.context), "function");
    const input = vm.runInContext("new HTMLInputElement()", env.context);
    input.type = "password";
    env.document.activeElement = input;
    env.document.dispatchEvent(new env.sandbox.Event("focusin", { target: input }));
    typeIntoFocused(env, input, "hunter2");
    eye.button.handlers.click({ preventDefault() {}, stopPropagation() {} });
    assert.equal(input.type, "text", "the eye revealed the password");
    const form = new env.sandbox.HTMLElement({ localName: "form" });
    env.dispatchAlong([env.sandbox, env.document, form], new env.sandbox.Event("submit", { target: form }));
    assert.equal(input.type, "password", "submitting hides it again");
    eye.button.handlers.click({ preventDefault() {}, stopPropagation() {} });
    assert.equal(input.type, "text", "the eye revealed the password again");
    env.sandbox.dispatchEvent(new env.sandbox.Event("pagehide", { target: env.sandbox }));
    assert.equal(input.type, "password", "leaving the page hides it again");
    eye.button.handlers.click({ preventDefault() {}, stopPropagation() {} });
    env.document.activeElement = null;
    env.document.dispatchEvent(new env.sandbox.Event("focusout", { target: input }));
    env.flushTimers();
    assert.equal(input.type, "password", "focus leaving the field hides it again");
  });

test("an eye shown for a field the page swapped back to a password while focus moved still hides on focus loss", () => {
  const env = loadPageScript();
  const eye = vm.runInContext(EYE_PAGE, env.context);
  const p = vm.runInContext("new HTMLInputElement()", env.context);
  const q = vm.runInContext("new HTMLInputElement()", env.context);
  p.type = "password";
  q.type = "password";
  const focus = (el) => {
    env.document.activeElement = el;
    env.document.dispatchEvent(new env.sandbox.Event("focusin", { target: el }));
  };
  const blur = (el) => env.document.dispatchEvent(new env.sandbox.Event("focusout", { target: el }));
  focus(p);
  typeIntoFocused(env, p, "secret");
  blur(p);
  focus(q);
  env.flushTimers();
  p.type = "text";
  blur(q);
  focus(p);
  p.type = "password";
  env.flushTimers();
  assert.equal(eye.host.style.display, "block", "the eye shows for the field");
  eye.button.handlers.click({ preventDefault() {}, stopPropagation() {} });
  assert.equal(p.type, "text", "the eye revealed the password");
  env.document.activeElement = null;
  blur(p);
  env.flushTimers();
  assert.equal(p.type, "password", "focus leaving the field hides it again");
});

test("a link clicked through a borrowed HTMLElement.prototype.click still reports the tab it opens", () => {
  const env = loadPageScript();
  env.setUserActive(true);
  const link = env.createHtmlLink({ href: "/borrowed" });
  link._nsAttrs.set("null\0target", "_blank");
  env.sandbox.borrowedLink = link;
  vm.runInContext("HTMLElement.prototype.click.call(borrowedLink)", env.context);
  assert.deepEqual(
    env.messages.filter((m) => m.kind === "newTabLink").map((m) => m.data.url),
    ["https://site.example/borrowed"],
  );
});

test("the peek handles its press and click ahead of the page's own window capture listeners", () => {
  const env = loadPageScript();
  env.receive("peekConfig", JSON.stringify({ modifier: "alt" }));
  vm.runInContext(
    `
      globalThis.pageClicks = 0;
      addEventListener("mouseup", (e) => e.stopImmediatePropagation(), true);
      addEventListener("click", () => { globalThis.pageClicks += 1; }, true);
    `,
    env.context,
  );
  const link = env.createHtmlLink({ href: "/first" });
  env.peekElement(link);
  assert.deepEqual(
    env.messages.filter((m) => m.kind === "peek").map((m) => m.data.url),
    ["https://site.example/first"],
  );
  assert.equal(peekedLinkClick(env, link).defaultPrevented, true);
  assert.equal(vm.runInContext("pageClicks", env.context), 0, "the page never sees the peeked click, so it can't navigate away");
});

test("a page's own capture listeners stopping submit or pagehide can't keep a revealed password shown", () => {
  const env = loadPageScript();
  const eye = vm.runInContext(EYE_PAGE, env.context);
  vm.runInContext(
    `
      addEventListener("submit", (e) => e.stopImmediatePropagation(), true);
      addEventListener("pagehide", (e) => e.stopImmediatePropagation(), true);
    `,
    env.context,
  );
  const input = vm.runInContext("new HTMLInputElement()", env.context);
  input.type = "password";
  env.document.activeElement = input;
  env.document.dispatchEvent(new env.sandbox.Event("focusin", { target: input }));
  typeIntoFocused(env, input, "hunter2");
  eye.button.handlers.click({ preventDefault() {}, stopPropagation() {} });
  assert.equal(input.type, "text", "the eye revealed the password");
  const form = new env.sandbox.HTMLElement({ localName: "form" });
  env.dispatchAlong([env.sandbox, env.document, form], new env.sandbox.Event("submit", { target: form }));
  assert.equal(input.type, "password", "submitting hides it again");
  eye.button.handlers.click({ preventDefault() {}, stopPropagation() {} });
  assert.equal(input.type, "text", "the eye revealed the password again");
  env.sandbox.dispatchEvent(new env.sandbox.Event("pagehide", { target: env.sandbox }));
  assert.equal(input.type, "password", "leaving the page hides it again");
});
