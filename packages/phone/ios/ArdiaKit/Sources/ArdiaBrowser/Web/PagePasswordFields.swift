import Foundation
import WebKit

@MainActor
public enum PagePasswordFields {
  public static let world = WKContentWorld.world(name: "ArdiaPasswordFields")
  public static let reportHandler = "ardiaLoginReport"
  public static var onReport: (@MainActor (_ webView: WKWebView, _ sender: String, _ body: Any) -> Void)?
  private static let reporting = NSHashTable<WKUserContentController>.weakObjects()

  public static func install(on controller: WKUserContentController) {
    if !reporting.contains(controller) {
      reporting.add(controller)
      controller.add(PageLoginReports(), contentWorld: world, name: reportHandler)
    }
    guard !controller.userScripts.contains(where: { $0.source == tracker }) else { return }
    controller.addUserScript(WKUserScript(source: tracker, injectionTime: .atDocumentStart, forMainFrameOnly: true, in: world))
  }

  public static func prepare(in webView: WKWebView, origin: String, nonce: String) async -> Bool {
    await withCheckedContinuation { continuation in
      let reply = PagePasswordReply { continuation.resume(returning: $0) }
      reply.expire()
      webView.callAsyncJavaScript(prepareScript, arguments: ["origin": origin, "nonce": nonce], in: nil, in: world) { result in
        MainActor.assumeIsolated { reply.finish((try? result.get()) as? Bool == true) }
      }
    }
  }

  public static func dispatch(in webView: WKWebView, origin: String, nonce: String, username: String, password: String, completion: @escaping @MainActor (Bool) -> Void) {
    webView.callAsyncJavaScript(commitScript, arguments: ["origin": origin, "nonce": nonce, "username": username, "password": password], in: nil, in: world) { result in
      MainActor.assumeIsolated { completion((try? result.get()) as? Bool == true) }
    }
  }

  public static func arm(in webView: WKWebView, origin: String, token: String) {
    webView.callAsyncJavaScript(armScript, arguments: ["origin": origin, "token": token], in: nil, in: world, completionHandler: nil)
  }

  public static func disarm(in webView: WKWebView) {
    webView.callAsyncJavaScript(disarmScript, arguments: [:], in: nil, in: world, completionHandler: nil)
  }

  public static func clear(in webView: WKWebView, nonce: String) {
    webView.callAsyncJavaScript(clearScript, arguments: ["nonce": nonce], in: nil, in: world, completionHandler: nil)
  }

  public static func hasLoginForm(in webView: WKWebView) async -> Bool {
    await withCheckedContinuation { continuation in
      let reply = PagePasswordReply { continuation.resume(returning: $0) }
      reply.expire(defaultValue: true)
      webView.callAsyncJavaScript(hasLoginFormScript, arguments: [:], in: nil, in: world) { result in
        MainActor.assumeIsolated { reply.finish((try? result.get()) as? Bool ?? true) }
      }
    }
  }

  public static let prepareScript = #"""
  return globalThis.__ardiaPasswordFields?.prepare(origin, nonce) === true;
  """#

  public static let commitScript = #"""
  return globalThis.__ardiaPasswordFields?.commit(origin, nonce, username, password) === true;
  """#

  public static let armScript = #"""
  return globalThis.__ardiaPasswordFields?.arm(origin, token) === true;
  """#

  public static let disarmScript = #"""
  globalThis.__ardiaPasswordFields?.disarm();
  return true;
  """#

  public static let clearScript = #"""
  globalThis.__ardiaPasswordFields?.clear(nonce);
  return true;
  """#

  public static let hasLoginFormScript = #"""
  if (globalThis.__ardiaPasswordFields?.hasLoginForm) return globalThis.__ardiaPasswordFields.hasLoginForm() === true;
  return Array.from(document.querySelectorAll("input[type=password]")).some(node => {
    if (!(node instanceof HTMLInputElement) || !node.isConnected || node.getClientRects().length === 0) return false;
    if (["hidden", "collapse"].includes(getComputedStyle(node).visibility)) return false;
    return !(node.getAttribute("autocomplete") || "").toLowerCase().split(/\s+/).includes("one-time-code");
  });
  """#

  public static let tracker = #"""
  (() => {
    if (window.top !== window || Object.getOwnPropertyDescriptor(globalThis, "__ardiaPasswordFields")) return;
    const value = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value");
    let focused = null;
    let pending = null;
    const autocomplete = node => node.autocomplete.toLowerCase().split(/\s+/);
    const editable = node => {
      if (!(node instanceof HTMLInputElement) || node.ownerDocument !== document || !node.isConnected || node.getRootNode() !== document || node.disabled || node.readOnly || node.matches(":disabled")) return false;
      if (autocomplete(node).some(token => token === "new-password" || token === "one-time-code")) return false;
      const rect = node.getBoundingClientRect();
      if (rect.width <= 0 || rect.height <= 0 || node.getClientRects().length === 0) return false;
      for (let parent = node; parent instanceof Element; parent = parent.parentElement) {
        const style = getComputedStyle(parent);
        if (parent.hidden || parent.inert || parent.getAttribute("aria-hidden") === "true" || style.display === "none" || style.visibility !== "visible" || Number(style.opacity) === 0) return false;
      }
      return true;
    };
    const usernameInput = node => editable(node) && (node.type === "text" || node.type === "email" || node.type === "tel");
    const passwordInput = node => editable(node) && node.type === "password";
    const field = node => usernameInput(node) || passwordInput(node);
    const safeOrigin = origin => typeof origin === "string" && origin.length <= 2048 && location.protocol === "https:" && location.origin === origin && globalThis.origin === origin;
    const destination = (form, origin) => {
      if (form === null) return "";
      if (!(form instanceof HTMLFormElement) || form.ownerDocument !== document || !form.isConnected) return null;
      const allowed = written => {
        try {
          const target = new URL(written || location.href, document.baseURI);
          return target.protocol === "https:" && target.origin === origin && target.username === "" && target.password === "" ? target.href : null;
        } catch { return null; }
      };
      const action = allowed(form.getAttribute("action"));
      if (action === null) return null;
      const overrides = document.querySelectorAll("button[formaction], input[formaction]");
      if (overrides.length > 2000) return null;
      const actions = [action];
      for (const button of overrides) if (button.form === form) {
        const target = allowed(button.getAttribute("formaction"));
        if (target === null) return null;
        actions.push(target);
      }
      return JSON.stringify(actions);
    };
    const focusMatches = node => document.activeElement === node || focused === node && (document.activeElement === document.body || document.activeElement === document.documentElement);
    const pair = node => {
      if (!field(node)) return null;
      const inputs = document.querySelectorAll("input");
      if (inputs.length > 2000) return null;
      const same = Array.from(inputs).filter(input => input.form === node.form);
      const usernames = same.filter(usernameInput);
      const passwords = same.filter(passwordInput);
      if (usernames.length !== 1 || passwords.length !== 1 || node !== usernames[0] && node !== passwords[0]) return null;
      return { username: usernames[0], password: passwords[0], form: node.form };
    };
    document.addEventListener("focusin", event => {
      if (!event.isTrusted) return;
      focused = field(event.target) ? event.target : null;
    }, true);
    window.addEventListener("blur", () => {
      if (document.activeElement instanceof HTMLIFrameElement) focused = null;
    }, true);
    window.addEventListener("pagehide", () => { pending = null; focused = null; }, true);
    const prepare = (origin, nonce) => {
      pending = null;
      if (!safeOrigin(origin) || typeof nonce !== "string" || nonce.length !== 36) return false;
      const active = document.activeElement;
      const selected = field(active) ? active : focused;
      if (!selected || !focusMatches(selected)) return false;
      const fields = pair(selected);
      if (!fields) return false;
      const action = destination(fields.form, origin);
      if (action === null) return false;
      pending = { ...fields, document, selected, origin, nonce, action, usernameValue: value.get.call(fields.username), passwordValue: value.get.call(fields.password), expires: performance.now() + 120000 };
      return true;
    };
    const commit = (origin, nonce, username, password) => {
      const saved = pending;
      pending = null;
      if (!saved || saved.nonce !== nonce || saved.origin !== origin || saved.document !== document || performance.now() > saved.expires || !safeOrigin(origin) || typeof username !== "string" || typeof password !== "string") return false;
      if (!focusMatches(saved.selected) || !usernameInput(saved.username) || !passwordInput(saved.password) || saved.username.form !== saved.form || saved.password.form !== saved.form || destination(saved.form, origin) !== saved.action) return false;
      const fields = pair(saved.selected);
      if (!fields || fields.username !== saved.username || fields.password !== saved.password || fields.form !== saved.form || value.get.call(saved.username) !== saved.usernameValue || value.get.call(saved.password) !== saved.passwordValue) return false;
      for (const [input, text] of [[saved.username, username], [saved.password, password]]) {
        const probe = input.cloneNode(false);
        value.set.call(probe, text);
        if (value.get.call(probe) !== text) return false;
      }
      value.set.call(saved.username, username);
      value.set.call(saved.password, password);
      for (const input of [saved.username, saved.password]) {
        input.dispatchEvent(new Event("input", { bubbles: true }));
        input.dispatchEvent(new Event("change", { bubbles: true }));
      }
      return saved.username.isConnected && saved.password.isConnected && value.get.call(saved.username) === username && value.get.call(saved.password) === password;
    };
    const clear = nonce => { if (pending?.nonce === nonce) pending = null; };
    const connected = Object.getOwnPropertyDescriptor(Node.prototype, "isConnected").get;
    const ownerDocument = Object.getOwnPropertyDescriptor(Node.prototype, "ownerDocument").get;
    const formControls = Object.getOwnPropertyDescriptor(HTMLFormElement.prototype, "elements").get;
    const encoder = new TextEncoder();
    const postReport = globalThis.webkit?.messageHandlers?.ardiaLoginReport;
    let armed = null;
    let reported = null;
    let watching = null;
    const displayed = node => node instanceof HTMLInputElement && connected.call(node) && ownerDocument.call(node) === document && node.getClientRects().length > 0 && !["hidden", "collapse"].includes(getComputedStyle(node).visibility);
    const visible = node => displayed(node) && !node.disabled;
    const notCode = node => !autocomplete(node).includes("one-time-code");
    const named = node => (node.type === "text" || node.type === "email" || node.type === "tel") && notCode(node) && visible(node);
    const escapedBytes = text => {
      let bytes = 0;
      for (const character of text) {
        const point = character.codePointAt(0);
        bytes += point === 0x22 || point === 0x5c || point === 0x2f ? 2 : point < 0x20 || point === 0x2028 || point === 0x2029 ? 6 : point < 0x80 ? 1 : point < 0x800 ? 2 : point < 0x10000 ? 3 : 4;
      }
      return bytes;
    };
    const refusedInUsername = /(?!\u200d)[\p{Cc}\p{Cf}\p{Zl}\p{Zp}\p{Cs}\p{Co}\p{Cn}]/u;
    const report = message => {
      try { postReport?.postMessage(message); } catch {}
    };
    const controlsOf = form => {
      if (form === null) {
        const inputs = document.querySelectorAll("input");
        return inputs.length > 2000 ? null : Array.from(inputs).filter(input => input.form === null);
      }
      if (!(form instanceof HTMLFormElement) || ownerDocument.call(form) !== document || !connected.call(form)) return null;
      const controls = formControls.call(form);
      return controls.length > 2000 ? null : Array.from(controls).filter(control => control instanceof HTMLInputElement);
    };
    const submitted = form => {
      const token = armed;
      if (token === null || location.protocol !== "https:") return;
      const scoped = controlsOf(form);
      if (scoped === null) return;
      const passwords = scoped.filter(input => input.type === "password" && visible(input));
      if (passwords.length !== 1 || !notCode(passwords[0])) return;
      const field = passwords[0];
      const names = scoped.slice(0, scoped.indexOf(field)).filter(named);
      const password = value.get.call(field);
      const username = names.length > 0 ? value.get.call(names[names.length - 1]) : "";
      if (typeof password !== "string" || typeof username !== "string" || password.length === 0 || !password.isWellFormed() || !username.isWellFormed()) return;
      if (encoder.encode(password).length > 4096 || escapedBytes(username) > 512 || refusedInUsername.test(username)) return;
      const now = performance.now();
      if (reported && reported.username === username && reported.password === password && now - reported.at < 2000) return;
      const sent = { username, password, at: now };
      reported = sent;
      setTimeout(() => { if (reported === sent) reported = null; }, 2000);
      const id = Array.from(crypto.getRandomValues(new Uint8Array(16)), byte => byte.toString(16).padStart(2, "0")).join("");
      const watch = { id, field, token };
      watching = watch;
      report({ kind: "submit", armed: token, field: id, username, password });
      for (const delay of [1000, 2500, 5000]) setTimeout(() => {
        if (watching !== watch || armed !== token || displayed(watch.field)) return;
        watching = null;
        report({ kind: "gone", armed: token, field: id });
      }, delay);
    };
    document.addEventListener("submit", event => {
      if (event.isTrusted && event.target instanceof HTMLFormElement) submitted(event.target);
    }, true);
    document.addEventListener("keydown", event => {
      if (!event.isTrusted || event.key !== "Enter" || event.isComposing || !(event.target instanceof HTMLInputElement) || event.target.type !== "password" || !visible(event.target)) return;
      submitted(event.target.form);
    }, true);
    document.addEventListener("click", event => {
      if (!event.isTrusted || !(event.target instanceof Element)) return;
      const control = event.target.closest("button, input");
      const submits = control instanceof HTMLButtonElement ? control.type === "submit" : control instanceof HTMLInputElement && control.type === "submit";
      if (submits && !control.disabled && control.form !== null) submitted(control.form);
    }, true);
    const disarm = () => { armed = null; reported = null; watching = null; };
    const arm = (origin, token) => {
      if (!safeOrigin(origin) || typeof token !== "string" || !/^[0-9a-f]{32}$/.test(token)) return false;
      armed = token;
      return true;
    };
    const hasLoginForm = () => Array.from(document.querySelectorAll("input[type=password]")).some(input => displayed(input) && notCode(input));
    window.addEventListener("pagehide", disarm, true);
    Object.defineProperty(globalThis, "__ardiaPasswordFields", { value: Object.freeze({ prepare, commit, clear, arm, disarm, hasLoginForm }), writable: false, configurable: false });
  })();
  """#
}

@MainActor
final class PageLoginReports: NSObject, WKScriptMessageHandler {
  func userContentController(_ userContentController: WKUserContentController, didReceive message: WKScriptMessage) {
    let sender = message.frameInfo.securityOrigin
    guard message.frameInfo.isMainFrame, message.world.name == PagePasswordFields.world.name, let webView = message.webView, sender.protocol == "https" else { return }
    PagePasswordFields.onReport?(webView, "https://\(sender.host)\(sender.port == 0 ? "" : ":\(sender.port)")", message.body)
  }
}

@MainActor
private final class PagePasswordReply {
  private var answer: ((Bool) -> Void)?
  private var timer: Task<Void, Never>?

  init(_ answer: @escaping (Bool) -> Void) {
    self.answer = answer
  }

  func expire(defaultValue: Bool = false) {
    timer = Task { [self] in
      try? await Task.sleep(for: .seconds(5))
      guard !Task.isCancelled else { return }
      finish(defaultValue)
    }
  }

  func finish(_ value: Bool) {
    let waiting = answer
    answer = nil
    timer?.cancel()
    timer = nil
    waiting?(value)
  }
}
