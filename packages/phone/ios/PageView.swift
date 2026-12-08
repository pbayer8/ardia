import ArdiaBrowser
import ArdiaDesign
import ExpoModulesCore
import Observation
import SwiftUI
import UIKit
import WebKit

final class PageView: ExpoView {
  let onPageEvent = EventDispatcher()

  var pageID: String?
  var initialURL: String?
  var title: String?
  var isPrivate = false
  var savedState: String?
  var toneInsets: (top: CGFloat, bottom: CGFloat) = (0, 0)
  var obscuredInsets: UIEdgeInsets = .zero {
    didSet { if obscuredInsets != oldValue { applyObscuredInsets() } }
  }
  var topClearance: CGFloat = 0 {
    didSet { if topClearance != oldValue { applyObscuredInsets() } }
  }
  var pageFit = PageFit()
  var obscuresSafeTop = false {
    didSet { if obscuresSafeTop != oldValue { applyObscuredInsets() } }
  }
  var pinsSafeArea = false {
    didSet {
      if pinsSafeArea != oldValue {
        syncPinTransformObserver()
        applyObscuredInsets()
      }
    }
  }
  var parked = false {
    didSet { if parked != oldValue { MainActor.assumeIsolated { parkedChanged() } } }
  }
  var swipeNavigation: PageGestures.Swipe = .anywhere
  var closesOnSwipeBack = false
  var reopensOnSwipeForward = false
  var pullToRefresh = true
  var summaryColors = LookColors()
  var summaryDark: Bool?
  private(set) var page: WebTab?

  weak var hostedWebView: WKWebView?
  private var failedID: String?
  private var sampled: PageTone?
  var sentTone: PageTone?
  private var glassBarDark: Bool?
  private var sentBarDark: Bool?
  private var sentState: NSDictionary?
  private var wasLoading = false
  var observing = 0
  private var toneTask: Task<Void, Never>?
  private var toneTaskGeneration = 0
  private var toneNeedsResample = false
  private var scrollObservation: NSKeyValueObservation?
  private var contentSizeObservation: NSKeyValueObservation?
  private var lastScroll: TimeInterval = 0
  private var scrollRestTask: Task<Void, Never>?
  var isActivelyPinned = false
  var pinWatchTask: Task<Void, Never>?
  var pinTransformObservation: NSKeyValueObservation?
  weak var observedPagePull: UIView?
  var heldSafeArea: UIEdgeInsets?
  var drawnTask: Task<Void, Never>?
  var drawnSent = false
  var drawnDelivered = false
  var drawnDocument: Int?
  var coverHandedOver = false
  weak var hiddenCover: UIView?
  var hiddenCoverID: String?
  var hiddenCoverWasHidden = false
  var coverCapTask: Task<Void, Never>?
  var coverRetryTask: Task<Void, Never>?
  var lastFrameView: UIView?
  var hostedAt: CFTimeInterval = 0
  var coverNativeID: String? {
    didSet { if coverNativeID != oldValue { MainActor.assumeIsolated { coverChanged() } } }
  }
  static let coverCap: Duration = .milliseconds(200)
  static let coverRetryGap: Duration = .milliseconds(16)
  static let coverRetries = 12
  static let drawnProbeTries = 30
  static let flatProbesAccepted = 3
  static let scrollRest: TimeInterval = 0.5
  static let drawnProbeWidth: Double = 64
  var madeGestures: PageGestures?
  var madePinchWatcher: PagePinchWatcher?
  var summaryStage: PageSummaryStage?
  var summarySession: PageSummarySession?
  var passwordFill: PagePasswordAttempt?
  var passwordOffer: PageLoginOfferState?
  weak var passwordSaveBanner: PageLoginSaveBanner?
  weak var stageWebView: WKWebView?
  var stageNavigation: Int?
  var leaving: (stage: PageSummaryStage, webView: WKWebView?, wasCommitted: Bool)?
  var pinchNavigation: Int?
  var lastHold: PagePinchWatcher.Hold?
  var pageShot: UIImage?
  var deliveredShotSize: CGSize?
  var pageShotRequest = 0
  var pageShotWaiters: [(UIImage?) -> Void] = []
  let pinchGround = UIView()
  private(set) var registeredPageID: String?

  @MainActor private static let hosts = NSMapTable<NSString, PageView>.strongToWeakObjects()

  @MainActor
  static func host(of pageID: String) -> PageView? {
    guard let view = hosts.object(forKey: pageID as NSString), view.registeredPageID == pageID else { return nil }
    return view
  }

  @MainActor
  static func allHosts() -> [PageView] {
    hosts.objectEnumerator()?.allObjects.compactMap { $0 as? PageView } ?? []
  }

  @MainActor
  static func dismissAllSummaries() {
    for view in hosts.objectEnumerator()?.allObjects.compactMap({ $0 as? PageView }) ?? [] {
      view.madePinchWatcher?.reset()
      view.dismissSummary(animated: true)
    }
  }

  @MainActor
  static func stopAllSummaries() {
    for view in hosts.objectEnumerator()?.allObjects.compactMap({ $0 as? PageView }) ?? [] {
      view.madePinchWatcher?.reset()
      view.dismissSummary(animated: true)
    }
  }

  @MainActor
  private var gestures: PageGestures {
    if let madeGestures { return madeGestures }
    let made = PageGestures(container: self)
    made.onSwipedPastHistory = { [weak self] direction in
      self?.onPageEvent(["name": "swipedPastHistory", "direction": direction == .back ? "back" : "forward"])
    }
    madeGestures = made
    return made
  }

  @MainActor
  private var pinchWatcher: PagePinchWatcher {
    if let madePinchWatcher { return madePinchWatcher }
    let made = PagePinchWatcher(container: self)
    made.moment = { [weak self] in
      guard let self, PageSummarySwitch.shared.isOn, self.summarySession == nil else { return nil }
      return self.pinchMoment()
    }
    made.mayBegin = { [weak self] in
      guard let self, let webView = self.hostedWebView else { return false }
      return self.summaryStage == nil && self.leaving == nil && webView.alpha > 0.99 && webView.transform.isIdentity
    }
    made.onTaken = { [weak self] in self?.pinchTaken() }
    made.onHeld = { [weak self] in self?.pinchHeld($0) }
    made.onLetGo = { [weak self] in self?.pinchLetGo(fired: $0) }
    madePinchWatcher = made
    return made
  }

  required init(appContext: AppContext? = nil) {
    super.init(appContext: appContext)
    clipsToBounds = true
    pinchGround.isUserInteractionEnabled = false
    pinchGround.isHidden = true
    pinchGround.autoresizingMask = [.flexibleWidth, .flexibleHeight]
    addSubview(pinchGround)
    NotificationCenter.default.addObserver(self, selector: #selector(glassToneChanged(_:)), name: GlassTone.changed, object: nil)
    NotificationCenter.default.addObserver(self, selector: #selector(keyboardWillChange(_:)), name: UIResponder.keyboardWillShowNotification, object: nil)
    NotificationCenter.default.addObserver(self, selector: #selector(keyboardWillChange(_:)), name: UIResponder.keyboardDidShowNotification, object: nil)
    NotificationCenter.default.addObserver(self, selector: #selector(keyboardWillChange(_:)), name: UIResponder.keyboardWillChangeFrameNotification, object: nil)
    NotificationCenter.default.addObserver(self, selector: #selector(keyboardWillHide(_:)), name: UIResponder.keyboardWillHideNotification, object: nil)
    NotificationCenter.default.addObserver(self, selector: #selector(keyboardDidHide(_:)), name: UIResponder.keyboardDidHideNotification, object: nil)
  }

  @objc private func keyboardWillChange(_ note: Notification) {
    MainActor.assumeIsolated {
      PageEditingState.shared.updateKeyboardVisibility(from: note)
      updatePasswordOfferKeyboard(from: note)
      if pinsSafeArea { applyObscuredInsets() }
    }
  }

  @objc private func keyboardWillHide(_ note: Notification) {
    MainActor.assumeIsolated { hidePasswordOfferForKeyboard(from: note) }
  }

  @objc private func keyboardDidHide(_ note: Notification) {
    MainActor.assumeIsolated {
      PageEditingState.shared.noteKeyboardHidden()
      clearPasswordOffer()
      if pinsSafeArea { applyObscuredInsets() }
      guard !parked, window != nil, hostedWebView != nil else { return }
      scheduleToneSample(after: .milliseconds(120))
      if !drawnSent, drawnTask == nil { reportDrawnSoon() }
      page?.resumePendingDesktopRefreshIfNeeded()
    }
  }

  @objc private func glassToneChanged(_ note: Notification) {
    guard let web = note.object as? WKWebView, web === hostedWebView, let page else { return }
    glassBarDark = note.userInfo?[GlassTone.darkKey] as? Bool
    sendTone(theme: page.themeColor, underPage: page.underPageBackgroundColor)
  }

  @MainActor
  func bind() {
    gestures.swipe = swipeNavigation
    gestures.closesPastBack = closesOnSwipeBack
    gestures.reopensPastForward = reopensOnSwipeForward
    gestures.pulls = pullToRefresh
    guard let pageID, failedID != pageID else { return }
    if let page, PhonePages.shared.page(pageID) === page { return }
    unbind()
    let opened: WebTab
    do {
      try PhonePages.shared.open(pageID, url: initialURL, title: title, isPrivate: isPrivate, savedState: savedState)
      guard let live = PhonePages.shared.activate(pageID) else { throw PagePayloads.error("ERR_NO_PAGE", "The page \(pageID) could not be opened") }
      opened = live
    } catch {
      failedID = pageID
      let exception = error as? Exception
      onPageEvent(["name": "error", "code": exception?.code ?? "ERR_PAGE", "message": exception?.reason ?? error.localizedDescription])
      return
    }
    page = opened
    registeredPageID = pageID
    Self.hosts.setObject(self, forKey: pageID as NSString)
    _ = pinchWatcher
    wasLoading = opened.isLoading
    observing += 1
    observe(opened, generation: observing)
  }

  @MainActor
  private func parkedChanged() {
    if parked {
      cancelPasswordFill()
      clearPasswordOffer()
      if let registeredPageID { PageLoginSaves.shared.pageHidden(registeredPageID) }
      toneTaskGeneration += 1
      toneNeedsResample = false
      toneTask?.cancel()
      toneTask = nil
      drawnTask?.cancel()
      drawnTask = nil
      hostedWebView?.endEditing(true)
      PhoneHandoff.withdraw(self)
      return
    }
    guard window != nil, let page else { return }
    if !isPrivate { PhoneHandoff.offer(page.url, title: page.title, from: self) }
    scheduleToneSample(after: .milliseconds(120))
    reportDrawnSoon()
  }

  @MainActor
  func unbind() {
    cancelPasswordFill()
    clearPasswordOffer()
    observing += 1
    toneTaskGeneration += 1
    toneNeedsResample = false
    toneTask?.cancel()
    toneTask = nil
    pinTransformObservation?.invalidate()
    pinTransformObservation = nil
    observedPagePull = nil
    releasePinnedInsets(from: hostedWebView)
    forgetHostedWebView()
    restoreHiddenCover()
    scrollObservation = nil
    contentSizeObservation = nil
    madeGestures?.detach()
    endPinchNow()
    if let registeredPageID, Self.hosts.object(forKey: registeredPageID as NSString) === self { Self.hosts.removeObject(forKey: registeredPageID as NSString) }
    registeredPageID = nil
    PhoneHandoff.withdraw(self)
    if let hostedWebView, hostedWebView.superview === self { hostedWebView.removeFromSuperview() }
    hostedWebView = nil
    page = nil
    failedID = nil
    sampled = nil
    sentTone = nil
    glassBarDark = nil
    sentBarDark = nil
    sentState = nil
  }

  @MainActor
  private func host(_ webView: WKWebView?) {
    guard webView !== hostedWebView || webView?.superview !== self else { return }
    if let hostedWebView, hostedWebView.superview === self {
      releasePinnedInsets(from: hostedWebView)
      if webView !== hostedWebView, let page { PageLastFrame.keep(hostedWebView, document: page.navigationGeneration) }
      hostedWebView.removeFromSuperview()
    } else if webView !== hostedWebView {
      releasePinnedInsets(from: hostedWebView)
    }
    if webView !== hostedWebView {
      cancelPasswordFill()
      clearPasswordOffer()
      endPinchNow()
      forgetHostedWebView()
    }
    hostedWebView = webView
    madePinchWatcher?.zoomer = webView?.scrollView
    scrollObservation = nil
    contentSizeObservation = nil
    guard let webView else {
      gestures.attach(nil, page: nil)
      return
    }
    webView.removeFromSuperview()
    webView.frame = webViewFrame
    webView.autoresizingMask = []
    addSubview(webView)
    bringPasswordChromeToFront()
    hostedAt = CACurrentMediaTime()
    Task { @MainActor [weak page] in page?.pageShown() }
    showLastFrame(of: webView)
    if PhoneTestBuild.isOn { NSLog("PAGELAB time page hosted %.0f", Date().timeIntervalSince1970 * 1000) }
    onPageEvent(["name": "hosted"])
    syncPinTransformObserver()
    applyObscuredInsets()
    gestures.attach(webView, page: page)
    scrollObservation = webView.scrollView.observe(\.contentOffset, options: []) { [weak self] _, _ in
      MainActor.assumeIsolated { self?.scrollMoved() }
    }
    contentSizeObservation = webView.scrollView.observe(\.contentSize, options: []) { [weak self] _, _ in
      MainActor.assumeIsolated { self?.contentSizeChanged() }
    }
    scheduleToneSample(after: .milliseconds(120))
    reportDrawnSoon()
  }

  @MainActor
  private func forgetHostedWebView() {
    glassBarDark = nil
    removeLastFrame()
    drawnTask?.cancel()
    drawnTask = nil
    drawnSent = false
    drawnDelivered = false
    drawnDocument = nil
    coverCapTask?.cancel()
    coverCapTask = nil
    coverRetryTask?.cancel()
    coverRetryTask = nil
    scrollRestTask?.cancel()
    scrollRestTask = nil
  }

  @MainActor
  private func observe(_ page: WebTab, generation: Int) {
    withObservationTracking {
      update(page)
    } onChange: { [weak self] in
      Task { @MainActor [weak self] in
        guard let self, self.observing == generation, self.page === page else { return }
        self.observe(page, generation: generation)
      }
    }
  }

  @MainActor
  private func update(_ page: WebTab) {
    host(page.webView)
    let state = PhonePages.shared.state(page)
    let comparable = state as NSDictionary
    if comparable != sentState {
      sentState = comparable
      var payload = state
      payload["name"] = "state"
      onPageEvent(payload)
    }
    if !page.isLoading { madeGestures?.pageStoppedLoading() }
    applyFittedViewport()
    if let passwordFill, !passwordFill.matches(page) { cancelPasswordFill() }
    if let passwordOffer, !passwordOffer.matches(page, in: self) { clearPasswordOffer() }
    if let session = summarySession, !session.isCurrent(for: page) { dismissSummary(animated: false) }
    if summarySession == nil, pinchIsPending, pinchNavigation != page.navigationGeneration { endPinchNow() }
    if window != nil, !isPrivate, !parked { PhoneHandoff.offer(page.url, title: page.title, from: self) } else { PhoneHandoff.withdraw(self) }
    if let drawnDocument, drawnDocument != page.navigationGeneration {
      drawnSent = false
      drawnDelivered = false
      self.drawnDocument = nil
    }
    if wasLoading, !page.isLoading { scheduleToneSample(after: .milliseconds(250)) }
    reportDrawnSoon()
    wasLoading = page.isLoading
    sendTone(theme: page.themeColor, underPage: page.underPageBackgroundColor)
  }

  @MainActor
  private func sendTone(theme: UIColor?, underPage: UIColor?) {
    let tone = PageTone.resolve(theme: theme, underPage: underPage, sampled: sampled, stored: nil)
    guard GlassToneSend.needed(toneChanged: tone != sentTone, hasColors: tone.top != nil || tone.bottom != nil, barDark: glassBarDark, sentBarDark: sentBarDark) else { return }
    sentTone = tone
    sentBarDark = glassBarDark
    var payload: [String: Any] = ["name": "tone"]
    if let glassBarDark { payload["barDark"] = glassBarDark }
    if let top = tone.top { payload["top"] = top.hex }
    if let bottom = tone.bottom { payload["bottom"] = bottom.hex }
    onPageEvent(payload)
  }

  @MainActor
  private func scrollMoved() {
    if lastFrameView != nil, hostedWebView?.scrollView.isTracking == true { removeLastFrame() }
    keepOffsetWithinContent()
    lastScroll = CACurrentMediaTime()
    scheduleScrollRest()
    guard !parked else { return }
    if toneTask != nil {
      toneNeedsResample = true
      return
    }
    toneTaskGeneration += 1
    let ticket = toneTaskGeneration
    toneTask = Task { @MainActor [weak self] in
      defer { if self?.toneTaskGeneration == ticket { self?.toneTask = nil } }
      while let self, !Task.isCancelled {
        self.toneNeedsResample = false
        while !Task.isCancelled {
          let quiet = CACurrentMediaTime() - self.lastScroll
          let held = self.hostedWebView.map(Self.isScrollActive) ?? false
          if quiet >= 0.16, !held { break }
          try? await Task.sleep(for: .seconds(max(0.16 - quiet, 0.05)))
        }
        guard !Task.isCancelled else { return }
        await self.sampleTone()
        guard self.toneNeedsResample, !self.parked else { return }
      }
    }
  }

  @MainActor
  private func scheduleScrollRest() {
    guard scrollRestTask == nil, let webView = hostedWebView else { return }
    let generation = observing
    scrollRestTask = Task { @MainActor [weak self, weak webView] in
      while let self, let webView, !Task.isCancelled, self.hostedWebView === webView {
        let scroller = webView.scrollView
        let quiet = CACurrentMediaTime() - self.lastScroll
        let held = scroller.isTracking || scroller.isDecelerating || scroller.isZooming
        if quiet >= PageView.scrollRest, !held { break }
        try? await Task.sleep(for: .seconds(max(PageView.scrollRest - quiet, 0.1)))
      }
      guard let self, !Task.isCancelled else { return }
      self.scrollRestTask = nil
      guard let webView, self.shows(webView, since: generation), let pageID = self.registeredPageID else { return }
      let scroller = webView.scrollView
      PhonePages.shared.send(pageID, "page.scrollSettled", ["y": Double(scroller.contentOffset.y + scroller.adjustedContentInset.top)])
      if !self.drawnSent, self.drawnTask == nil, !self.parked { self.reportDrawnSoon() }
      self.page?.resumePendingDesktopRefreshIfNeeded()
    }
  }

  @MainActor
  func scheduleToneSample(after delay: Duration) {
    toneTaskGeneration += 1
    toneNeedsResample = false
    toneTask?.cancel()
    toneTask = nil
    guard !parked else { return }
    let ticket = toneTaskGeneration
    toneTask = Task { @MainActor [weak self] in
      defer { if self?.toneTaskGeneration == ticket { self?.toneTask = nil } }
      try? await Task.sleep(for: delay)
      guard let self, !Task.isCancelled else { return }
      while !Task.isCancelled {
        self.toneNeedsResample = false
        while !Task.isCancelled, self.hostedWebView.map(Self.isScrollActive) == true {
          try? await Task.sleep(for: .milliseconds(50))
        }
        guard !Task.isCancelled else { return }
        await self.sampleTone()
        guard self.toneNeedsResample, !self.parked else { return }
        while !Task.isCancelled {
          let quiet = CACurrentMediaTime() - self.lastScroll
          let held = self.hostedWebView.map(Self.isScrollActive) ?? false
          if quiet >= 0.16, !held { break }
          try? await Task.sleep(for: .seconds(max(0.16 - quiet, 0.05)))
        }
      }
    }
  }

  @MainActor
  private func sampleTone() async {
    guard !Task.isCancelled, !parked, let page, let webView = hostedWebView, webView.window != nil, !webView.isHidden, webView.url != nil,
          !page.isLoading, madeGestures?.isSwiping != true, !Self.isEditing(webView),
          showsPageAtRest(webView), webView.bounds.height > toneInsets.top + toneInsets.bottom + ToneSampler.bandHeight * 4 else { return }
    if Self.isScrollActive(webView) {
      toneNeedsResample = true
      return
    }
    let id = page.id
    let navigation = page.navigationGeneration
    let scrollSignature = PageEditingState.scrollOffsetSignature(of: webView)
    let size = webView.bounds.size
    let tone = await ToneSampler.sample(webView, topInset: toneInsets.top, bottomInset: toneInsets.bottom)
    guard !Task.isCancelled, !parked, self.page?.id == id, self.page?.navigationGeneration == navigation, hostedWebView === webView,
          !Self.isEditing(webView), showsPageAtRest(webView) else { return }
    if Self.isScrollActive(webView) || PageEditingState.scrollOffsetSignature(of: webView) != scrollSignature || webView.bounds.size != size {
      toneNeedsResample = true
      return
    }
    guard let tone else { return }
    sampled = tone
    sendTone(theme: page.themeColor, underPage: page.underPageBackgroundColor)
  }

  override func willMove(toWindow newWindow: UIWindow?) {
    super.willMove(toWindow: newWindow)
    guard newWindow == nil else { return }
    MainActor.assumeIsolated {
      cancelPasswordFill()
      clearPasswordOffer()
      if let hostedWebView, hostedWebView.superview === self, let page { PageLastFrame.keep(hostedWebView, document: page.navigationGeneration) }
    }
  }

  override func didMoveToWindow() {
    super.didMoveToWindow()
    guard window != nil else {
      MainActor.assumeIsolated {
        pinTransformObservation?.invalidate()
        pinTransformObservation = nil
        observedPagePull = nil
        heldSafeArea = nil
        releasePinnedInsets(from: hostedWebView)
        forgetHostedWebView()
        restoreHiddenCover()
        coverHandedOver = false
        PhoneHandoff.withdraw(self)
        endPinchNow()
      }
      return
    }
    MainActor.assumeIsolated {
      if let page, !isPrivate, !parked { PhoneHandoff.offer(page.url, title: page.title, from: self) }
      if let pageID, page != nil { _ = PhonePages.shared.activate(pageID) }
      scheduleToneSample(after: .milliseconds(120))
      reportDrawnSoon()
    }
    if pinsSafeArea {
      syncPinTransformObserver()
      applyObscuredInsets()
    }
  }

  override func layoutSubviews() {
    super.layoutSubviews()
    placeHostedWebView()
    MainActor.assumeIsolated {
      layoutPasswordChrome()
      if let stage = summaryStage, stage.phase == .held, stage.pageSize != webViewFrame.size { endPinchNow() }
      if let leaving, leaving.stage.pageSize != webViewFrame.size { finishLeaving() }
    }
    if pinsSafeArea {
      syncPinTransformObserver()
      applyObscuredInsets()
    }
    MainActor.assumeIsolated { reportDrawnSoon() }
  }

  override func safeAreaInsetsDidChange() {
    super.safeAreaInsetsDidChange()
    if obscuresSafeTop || pinsSafeArea { applyObscuredInsets() }
  }

  @MainActor
  func goBack() -> Bool {
    guard let page, page.canGoBack else { return false }
    page.goBack()
    return true
  }

  @MainActor
  func goForward() -> Bool {
    guard let page, page.canGoForward else { return false }
    page.goForward()
    return true
  }

  @MainActor
  func load(_ address: String) {
    guard let url = URL(string: address) else { return }
    page?.load(url)
  }
}
