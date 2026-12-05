package com.ardia.logins

import android.webkit.WebView
import androidx.webkit.JavaScriptReplyProxy
import androidx.webkit.Navigation
import androidx.webkit.NavigationListener
import androidx.webkit.WebMessageCompat
import androidx.webkit.WebViewCompat
import androidx.webkit.WebViewFeature

object PageLoginScript {
    class Installed(val navigationListener: Boolean)

    fun install(web: WebView, attached: () -> Boolean, heard: (String?, String, Boolean, JavaScriptReplyProxy) -> Unit, navigated: (started: Boolean) -> Unit): Installed? = runCatching {
        val world = WebViewCompat.getExecutionWorld(web, WORLD)
        WebViewCompat.addWebMessageListener(web, BRIDGE, setOf("*"), world) { _, message, origin, isMainFrame, reply ->
            if (!attached() || message.type != WebMessageCompat.TYPE_STRING) return@addWebMessageListener
            heard(message.data, origin.toString(), isMainFrame, reply)
        }
        WebViewCompat.addJavaScriptOnEvent(web, script, WebViewCompat.INJECTION_EVENT_DOCUMENT_START, setOf("*"), world)
        val listens = WebViewFeature.isFeatureSupported(WebViewFeature.NAVIGATION_LISTENER)
        if (listens) {
            WebViewCompat.addNavigationListener(web, object : NavigationListener {
                override fun onNavigationStarted(navigation: Navigation) {
                    if (attached() && !navigation.isSameDocument) navigated(true)
                }

                override fun onNavigationRedirected(navigation: Navigation) {
                    if (attached() && !navigation.isSameDocument) navigated(true)
                }

                override fun onNavigationCompleted(navigation: Navigation) {
                    if (attached() && !navigation.isSameDocument) navigated(false)
                }
            })
        }
        Installed(listens)
    }.getOrNull()

    const val WORLD = "ardia-logins"
    const val BRIDGE = "ardiaLogins"

    val script: String = """
(() => {
  if (window !== window.top || location.protocol !== "https:" || globalThis.__ardiaLoginFields) return;
  const bridge = globalThis.$BRIDGE;
  if (!bridge || typeof bridge.postMessage !== "function" || typeof bridge.addEventListener !== "function" || typeof WeakRef !== "function") return;
  globalThis.__ardiaLoginFields = true;
  const send = (message) => {
    try {
      bridge.postMessage(message);
    } catch (error) {}
  };
  const mint = () => {
    const bytes = new Uint8Array(16);
    crypto.getRandomValues(bytes);
    return Array.from(bytes, (b) => (b < 16 ? "0" : "") + b.toString(16)).join("");
  };
  const token = mint();
  const page = document;
  const valueOf = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value");
  const visible = (el) => !!el && el.isConnected && !el.disabled && !el.readOnly && el.getClientRects().length > 0;
  const isCurrentPassword = (el) => !!el && el.tagName === "INPUT" && el.type === "password" && (el.getAttribute("autocomplete") || "").toLowerCase() !== "new-password";
  const passwordIn = (root) => Array.from((root || document).querySelectorAll("input[type=password]")).find((el) => visible(el) && isCurrentPassword(el)) || null;
  const TEXT_LIKE = ["text", "email", "tel"];
  const isTextLike = (el) => !!el && el.tagName === "INPUT" && TEXT_LIKE.includes(el.type);
  const usernameFor = (password) => {
    const scope = password.form || document;
    const fields = Array.from(scope.querySelectorAll("input")).filter((el) => visible(el) && isTextLike(el));
    return fields.filter((el) => el.compareDocumentPosition(password) & Node.DOCUMENT_POSITION_FOLLOWING).pop() || null;
  };
  const loginField = (el) => {
    if (!el || el.tagName !== "INPUT" || !visible(el)) return null;
    if (el.type === "password") return isCurrentPassword(el) ? { password: el, username: usernameFor(el), form: el.form, focused: el } : null;
    const password = passwordIn(el.form || document);
    if (!password) return null;
    return usernameFor(password) === el ? { password, username: el, form: password.form, focused: el } : null;
  };
  const bound = new Map();
  const MOST_BOUND = 32;
  const weak = (el) => (el ? new WeakRef(el) : null);
  const bind = (found) => {
    const id = mint();
    if (bound.size >= MOST_BOUND) bound.delete(bound.keys().next().value);
    bound.set(id, { password: weak(found.password), username: weak(found.username), form: weak(found.form), focused: weak(found.focused), hasUsername: !!found.username, hasForm: !!found.form });
    return id;
  };
  const resolve = (id) => {
    const record = bound.get(id);
    if (!record) return null;
    const password = record.password.deref();
    const username = record.username ? record.username.deref() : null;
    const form = record.form ? record.form.deref() : null;
    const focused = record.focused.deref();
    if (!password || !focused || (record.hasUsername && !username) || (record.hasForm && !form)) return null;
    return { password, username, form, focused };
  };
  let active = null;
  let filling = false;
  const hide = () => {
    if (!active) return;
    active = null;
    send("loginField:hide");
  };
  addEventListener("focusin", (e) => {
    if (!e.isTrusted || filling) return;
    const found = loginField(e.target);
    if (!found) return hide();
    const id = bind(found);
    active = id;
    send("loginField:" + JSON.stringify({ t: token, f: id, p: e.target === found.password }));
  }, true);
  addEventListener("focusout", (e) => {
    if (!e.isTrusted || filling || !active) return;
    const record = resolve(active);
    if (record && e.target !== record.password && e.target !== record.username) return;
    setTimeout(() => {
      const now = document.activeElement;
      const current = active && resolve(active);
      if (active && (!current || (now !== current.password && now !== current.username))) hide();
    }, 0);
  }, true);
  addEventListener("pagehide", hide, true);
  const stillTheBoundField = (found) => {
    if (!found || document !== page) return false;
    const { password, username, form, focused } = found;
    if (!password.isConnected || password.ownerDocument !== page || !isCurrentPassword(password) || !visible(password) || password.form !== form) return false;
    if (username && (!username.isConnected || username.ownerDocument !== page || username.form !== form || !isTextLike(username) || !visible(username))) return false;
    const now = document.activeElement;
    return now === focused || now === password || now === username;
  };
  const announce = (el) => {
    el.dispatchEvent(new Event("input", { bubbles: true }));
    el.dispatchEvent(new Event("change", { bubbles: true }));
  };
  bridge.addEventListener("message", (event) => {
    const data = event && event.data;
    if (typeof data !== "string" || data.slice(0, 10) !== "loginFill:") return;
    let fill = null;
    try {
      fill = JSON.parse(data.slice(10));
    } catch (error) {
      return;
    }
    if (!fill || fill.t !== token || typeof fill.f !== "string" || typeof fill.p !== "string" || !fill.p || typeof fill.u !== "string") return;
    const id = fill.f;
    let wrote = false;
    filling = true;
    try {
      const found = resolve(id);
      bound.delete(id);
      if (stillTheBoundField(found)) {
        const writeUsername = !!(found.username && fill.u);
        if (writeUsername) valueOf.set.call(found.username, fill.u);
        valueOf.set.call(found.password, fill.p);
        fill.p = "";
        if (writeUsername) announce(found.username);
        announce(found.password);
        wrote = true;
      }
    } catch (error) {
    } finally {
      fill.p = "";
      filling = false;
      send((wrote ? "loginFilled:" : "loginFillRefused:") + JSON.stringify({ t: token, f: id }));
    }
  });
})();
""".trim()
}
