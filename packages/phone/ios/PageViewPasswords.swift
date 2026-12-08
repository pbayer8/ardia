import ArdiaBrowser
import ArdiaPasswords
import LocalAuthentication
import UIKit
import WebKit

extension PageView {
  @MainActor
  func fillPassword(preselected: LoginPick? = nil, viaSuggestion: Bool = false) async -> Bool {
    clearPasswordOffer()
    guard passwordFill == nil, let attempt = PagePasswordAttempt(host: self, preselected: preselected, viaSuggestion: viaSuggestion) else { return false }
    passwordFill = attempt
    defer {
      attempt.finish()
      if passwordFill === attempt { passwordFill = nil }
    }
    return await attempt.run()
  }

  @MainActor
  func cancelPasswordFill() {
    passwordFill?.cancel()
  }
}

@MainActor
final class PagePasswordAttempt {
  private weak var host: PageView?
  private weak var window: UIWindow?
  private weak var scene: UIWindowScene?
  private let page: WebTab
  private let webView: WKWebView
  private let pageID: String
  private let observing: Int
  private let shownGeneration: Int
  private let navigation: Int
  private let document: Int
  private let origin: String
  private let session: PhoneLoginSession
  private let preselected: LoginPick?
  private let viaSuggestion: Bool
  private let context = LAContext()
  private let nonce = UUID().uuidString
  private let sampledWindow: Int?
  private var cancelled = false
  private var dispatched = false
  private var authenticating = false
  private var watcher: Task<Void, Never>?
  private var notifications: [NSObjectProtocol] = []
  private var picker: UINavigationController?
  private var pickAnswer: CheckedContinuation<LoginPick?, Never>?
  private var selectionPending = false
  private var delivery: PagePasswordDelivery?
  private var activation: PagePasswordDelivery?

  init?(host: PageView, preselected: LoginPick? = nil, viaSuggestion: Bool = false) {
    guard let page = host.page, let webView = host.hostedWebView, let window = host.window, let scene = window.windowScene,
          let pageID = host.registeredPageID, let origin = webView.url.flatMap({ RequestedOrigin.canonical($0.absoluteString) }),
          LoginOrigin.fillable(origin), let session = PhoneLogins.shared.session() else { return nil }
    self.host = host
    self.window = window
    self.scene = scene
    self.page = page
    self.webView = webView
    self.pageID = pageID
    self.origin = origin
    self.session = session
    self.preselected = preselected
    self.viaSuggestion = viaSuggestion
    observing = host.observing
    shownGeneration = PhonePages.shared.engine.shownTabGeneration
    navigation = page.navigationGeneration
    document = page.committedDocuments
    let consent = UsageConsent.state()
    sampledWindow = consent.sharing && !page.isPrivate ? consent.generation : nil
    guard current() else { return nil }
  }

  func run() async -> Bool {
    defer { authenticating = false }
    watch()
    guard current() else { return false }
    let prepared = await PagePasswordFields.prepare(in: webView, origin: origin, nonce: nonce)
    guard current(), let mode = prepared else { return false }
    let chosen: LoginPick?
    if let preselected {
      chosen = preselected
    } else {
      let rows = await PhoneLogins.shared.rows(for: session, origin: origin)
      guard current() else { return false }
      chosen = await choose(rows)
    }
    trace(chosen == nil ? "picker-cancelled" : "picked")
    guard let pick = chosen, current(), pick.origin == origin else { return false }
    if mode == .username {
      guard !pick.username.isEmpty else { return false }
      let rows = await PhoneLogins.shared.rows(for: session, origin: origin)
      guard current(), rows.contains(where: { $0.pick == pick }) else { return false }
      let answer = PagePasswordDelivery()
      delivery = answer
      dispatched = true
      PagePasswordFields.dispatchUsername(in: webView, origin: origin, nonce: nonce, username: pick.username) { confirmed in
        answer.finish(confirmed)
      }
      let confirmed = await answer.wait()
      if confirmed {
        UIImpactFeedbackGenerator(style: .light).impactOccurred()
        let field = viaSuggestion ? PendingCounts.autofillFillsSuggestion : PendingCounts.autofillFillsList
        PendingCounts.add(field, sampledWindow: sampledWindow)
      }
      return current() && confirmed
    }
    var error: NSError?
    guard context.canEvaluatePolicy(.deviceOwnerAuthentication, error: &error) else {
      if PhoneTestBuild.isOn { NSLog("PAGELAB password auth-unavailable=%ld", error?.code ?? 0) }
      PendingCounts.add(PendingCounts.autofillAuthFailed, sampledWindow: sampledWindow)
      return false
    }
    guard current() else { return false }
    authenticating = true
    trace("authenticating")
    context.touchIDAuthenticationAllowableReuseDuration = 0
    do {
      guard current() else { return false }
      let authenticated = try await context.evaluatePolicy(.deviceOwnerAuthentication, localizedReason: String(localized: "Fill a password for \(origin)"))
      guard authenticated else {
        PendingCounts.add(PendingCounts.autofillAuthFailed, sampledWindow: sampledWindow)
        return false
      }
    } catch {
      if let error = error as? LAError, [.userCancel, .systemCancel, .appCancel].contains(error.code) {
        PendingCounts.add(PendingCounts.autofillAuthCancelled, sampledWindow: sampledWindow)
      } else {
        PendingCounts.add(PendingCounts.autofillAuthFailed, sampledWindow: sampledWindow)
      }
      return false
    }
    guard current(requiresActive: false), await foreground(), current() else { return false }
    authenticating = false
    context.interactionNotAllowed = true
    let answer = PagePasswordDelivery()
    delivery = answer
    guard current() else { return false }
    let outcome = PhoneLogins.shared.dispatch(pick, session: session, origin: origin, context: context) { username, password in
      guard self.current() else { return false }
      PagePasswordFields.dispatch(in: self.webView, origin: self.origin, nonce: self.nonce, username: username, password: password) { confirmed in
        answer.finish(confirmed)
      }
      self.dispatched = true
      return true
    }
    guard case .filled = outcome else {
      answer.finish(false)
      if case .refused(.open) = outcome { PendingCounts.add(PendingCounts.passwordsOpenFailed, sampledWindow: sampledWindow) }
      return false
    }
    let confirmed = await answer.wait()
    if confirmed {
      UIImpactFeedbackGenerator(style: .light).impactOccurred()
      let field = viaSuggestion ? PendingCounts.autofillFillsSuggestion : PendingCounts.autofillFillsList
      PendingCounts.add(field, sampledWindow: sampledWindow)
    }
    return current() && confirmed
  }

  private func current(requiresActive: Bool = true) -> Bool {
    guard !cancelled, let host, let window, let scene, host.passwordFill == nil || host.passwordFill === self,
          PageView.host(of: pageID) === host, host.registeredPageID == pageID, host.observing == observing,
          host.page === page, PhonePages.shared.page(pageID) === page, host.hostedWebView === webView, page.webView === webView,
          host.window === window, webView.window === window, window.windowScene === scene, webView.superview === host,
          !host.parked, !host.isHidden, !webView.isHidden, !window.isHidden, host.alpha > 0.99, webView.alpha > 0.99,
          host.showsPageAtRest(webView), PhonePages.shared.engine.shownTabID == page.id,
          PhonePages.shared.engine.shownTabGeneration == shownGeneration, page.navigationGeneration == navigation,
          page.committedDocuments == document, document > 0, page.hasCommittedLoad, !page.isSyntheticDocument,
          !page.isLoading, !webView.isLoading, !page.passwordDocumentFailed, page.failure == nil, page.security == .secure, webView.hasOnlySecureContent,
          webView.url.flatMap({ RequestedOrigin.canonical($0.absoluteString) }) == origin,
          UIApplication.shared.isProtectedDataAvailable, PhoneLogins.shared.isCurrent(session) else { return false }
    return scene.activationState == .foregroundActive || !requiresActive && scene.activationState == .foregroundInactive
  }

  private func foreground() async -> Bool {
    guard current(requiresActive: false) else { return false }
    if scene?.activationState == .foregroundActive { return true }
    let answer = PagePasswordDelivery()
    activation = answer
    let observer = NotificationCenter.default.addObserver(forName: UIScene.didActivateNotification, object: scene, queue: .main) { [weak self, weak answer] _ in
      MainActor.assumeIsolated { answer?.finish(self?.current() == true) }
    }
    defer {
      NotificationCenter.default.removeObserver(observer)
      activation = nil
    }
    if scene?.activationState == .foregroundActive { answer.finish(current()) }
    return await answer.wait()
  }

  private func watch() {
    watcher = Task { [weak self] in
      for _ in 0..<1200 {
        try? await Task.sleep(for: .milliseconds(100))
        guard !Task.isCancelled, let self else { return }
        guard self.current(requiresActive: false) else { self.cancel(); return }
      }
      self?.cancel()
    }
    for name in [UIApplication.didEnterBackgroundNotification, UIApplication.protectedDataWillBecomeUnavailableNotification, PhoneLogins.changed] {
      notifications.append(NotificationCenter.default.addObserver(forName: name, object: nil, queue: .main) { [weak self] _ in
        MainActor.assumeIsolated { self?.cancel() }
      })
    }
    if let scene {
      notifications.append(NotificationCenter.default.addObserver(forName: UIScene.didEnterBackgroundNotification, object: scene, queue: .main) { [weak self] _ in
        MainActor.assumeIsolated { self?.cancel() }
      })
    }
  }

  private func choose(_ rows: [PickerRow]) async -> LoginPick? {
    guard current(), let window, let root = window.rootViewController, root.presentedViewController == nil, root.view.window === window else { return nil }
    return await withCheckedContinuation { continuation in
      pickAnswer = continuation
      let list = PageLoginPicker(rows: rows, origin: origin)
      let controller = UINavigationController(rootViewController: list)
      controller.modalPresentationStyle = .pageSheet
      controller.sheetPresentationController?.detents = [.medium(), .large()]
      list.onPick = { [weak self] in self?.finishPicker($0) }
      controller.presentationController?.delegate = list
      picker = controller
      root.present(controller, animated: true) { [weak controller, weak list] in
        controller?.presentationController?.delegate = list
      }
    }
  }

  private func finishPicker(_ pick: LoginPick?) {
    guard pickAnswer != nil, !selectionPending else { return }
    selectionPending = true
    guard let controller = picker, controller.presentingViewController != nil else { return deliverPick(pick) }
    controller.dismiss(animated: true) { [self] in deliverPick(pick) }
  }

  private func deliverPick(_ pick: LoginPick?) {
    guard let answer = pickAnswer else { return }
    pickAnswer = nil
    picker = nil
    answer.resume(returning: current() ? pick : nil)
  }

  var keepsShownPageDuringAuthentication: Bool {
    authenticating && scene?.activationState == .foregroundInactive && current(requiresActive: false)
  }

  func matches(_ page: WebTab) -> Bool {
    self.page === page && current(requiresActive: false)
  }

  func cancel() {
    guard !cancelled else { return }
    trace("cancelled")
    cancelled = true
    context.invalidate()
    activation?.finish(false)
    let shown = picker
    deliverPick(nil)
    shown?.dismiss(animated: false)
    if !dispatched { delivery?.finish(false) }
  }

  private func trace(_ stage: String) {
    guard PhoneTestBuild.isOn else { return }
    NSLog("PAGELAB password stage=%@ scene=%ld attached=%d visible=%d resting=%d shown=%d navigation=%d document=%d session=%d", stage, scene?.activationState.rawValue ?? -1, webView.window === window, host?.isHidden == false && !webView.isHidden, host?.showsPageAtRest(webView) == true, PhonePages.shared.engine.shownTabID == page.id && PhonePages.shared.engine.shownTabGeneration == shownGeneration, page.navigationGeneration == navigation, page.committedDocuments == document, PhoneLogins.shared.isCurrent(session))
  }

  func finish() {
    cancel()
    watcher?.cancel()
    watcher = nil
    for observer in notifications { NotificationCenter.default.removeObserver(observer) }
    notifications = []
    context.invalidate()
    if !dispatched { PagePasswordFields.clear(in: webView, nonce: nonce) }
  }
}

@MainActor
private final class PagePasswordDelivery {
  private var value: Bool?
  private var continuation: CheckedContinuation<Bool, Never>?
  private var timer: Task<Void, Never>?

  func wait() async -> Bool {
    if let value { return value }
    return await withCheckedContinuation { continuation in
      self.continuation = continuation
      timer = Task { [self] in
        try? await Task.sleep(for: .seconds(5))
        guard !Task.isCancelled else { return }
        finish(false)
      }
    }
  }

  func finish(_ result: Bool) {
    guard value == nil else { return }
    value = result
    timer?.cancel()
    timer = nil
    let waiting = continuation
    continuation = nil
    waiting?.resume(returning: result)
  }
}
