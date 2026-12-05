import Foundation
import WebKit

@MainActor
public enum PagePasswordFields {
  public static let world = WKContentWorld.world(name: "ArdiaPasswordFields")

  public static func install(on controller: WKUserContentController) {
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

  public static func clear(in webView: WKWebView, nonce: String) {
    webView.callAsyncJavaScript(clearScript, arguments: ["nonce": nonce], in: nil, in: world, completionHandler: nil)
  }

  public static let prepareScript = #"""
  return globalThis.__ardiaPasswordFields?.prepare(origin, nonce) === true;
  """#

  public static let commitScript = #"""
  return globalThis.__ardiaPasswordFields?.commit(origin, nonce, username, password) === true;
  """#

  public static let clearScript = #"""
  globalThis.__ardiaPasswordFields?.clear(nonce);
  return true;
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
    Object.defineProperty(globalThis, "__ardiaPasswordFields", { value: Object.freeze({ prepare, commit, clear }), writable: false, configurable: false });
  })();
  """#
}

@MainActor
private final class PagePasswordReply {
  private var answer: ((Bool) -> Void)?
  private var timer: Task<Void, Never>?

  init(_ answer: @escaping (Bool) -> Void) {
    self.answer = answer
  }

  func expire() {
    timer = Task { [self] in
      try? await Task.sleep(for: .seconds(5))
      guard !Task.isCancelled else { return }
      finish(false)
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
