import ArdiaBrowser
import ArdiaPasswords
import UIKit
import WebKit

@MainActor
final class PageLoginOffers {
  static let shared = PageLoginOffers()

  private let started = ContinuousClock.now
  private var budgets: [UUID: LoginFocusBudget] = [:]
  private var generations: [ObjectIdentifier: Int] = [:]
  private var observers: [NSObjectProtocol] = []

  private init() {
    for name in [PhoneLogins.changed, UIScene.willDeactivateNotification, UIApplication.willResignActiveNotification, UIApplication.didEnterBackgroundNotification, UIApplication.protectedDataWillBecomeUnavailableNotification] {
      observers.append(NotificationCenter.default.addObserver(forName: name, object: nil, queue: .main) { _ in
        MainActor.assumeIsolated { PageLoginOffers.shared.clearAll() }
      })
    }
  }

  func start() {
    PagePasswordFields.onFocusReport = { webView, sender, body in
      PageLoginOffers.shared.heard(webView, sender: sender, body)
    }
  }

  func shownPageChanged(_ pageID: String?) {
    for host in PageView.allHosts() where host.registeredPageID != pageID {
      host.clearPasswordOffer()
    }
  }

  func forget(_ tabID: UUID) {
    budgets[tabID] = nil
  }

  func invalidate(_ host: PageView) {
    let key = ObjectIdentifier(host)
    generations[key, default: 0] &+= 1
  }

  func clearAll() {
    generations.removeAll()
    for host in PageView.allHosts() {
      host.clearPasswordOffer()
    }
  }

  private func now() -> TimeInterval {
    let elapsed = (ContinuousClock.now - started).components
    return Double(elapsed.seconds) + Double(elapsed.attoseconds) / 1e18
  }

  private func heard(_ webView: WKWebView, sender: String, _ body: Any) {
    guard let report = LoginFocusReport.parse(body),
          let (pageID, page) = PhonePages.shared.page(showing: webView), page.webView === webView,
          let host = PageView.host(of: pageID), host.page === page, host.hostedWebView === webView
    else { return }
    switch report {
    case .blur:
      invalidate(host)
      host.blurPasswordOffer()
    case .focus:
      guard host.passwordFill == nil, let session = PhoneLogins.shared.session(),
            let senderOrigin = RequestedOrigin.canonical(sender),
            let pageOrigin = webView.url.flatMap({ RequestedOrigin.canonical($0.absoluteString) }),
            senderOrigin == pageOrigin, LoginOrigin.fillable(pageOrigin),
            let target = PageLoginOfferTarget(host: host, page: page, webView: webView, pageID: pageID, origin: pageOrigin, session: session)
      else {
        host.clearPasswordOffer()
        return
      }
      var budget = budgets[page.id].flatMap { $0.document == page.committedDocuments ? $0 : nil } ?? LoginFocusBudget(document: page.committedDocuments)
      let allowed = budget.charge(at: now())
      budgets[page.id] = budget
      guard allowed else { return }
      let key = ObjectIdentifier(host)
      let ticket = generations[key, default: 0] &+ 1
      generations[key] = ticket
      Task { @MainActor [weak host] in
        let rows = await PhoneLogins.shared.rows(for: session, origin: pageOrigin)
        guard let host, self.generations[key] == ticket, host.passwordFill == nil, target.matches(in: host) else { return }
        guard let presentation = LoginOfferPresentation.make(from: rows) else {
          host.clearPasswordOffer()
          return
        }
        host.showPasswordOffer(presentation: presentation, target: target)
      }
    }
  }
}

@MainActor
struct PageLoginOfferTarget {
  weak var page: WebTab?
  weak var webView: WKWebView?
  weak var window: UIWindow?
  weak var scene: UIWindowScene?
  let pageID: String
  let observing: Int
  let shownGeneration: Int
  let navigation: Int
  let document: Int
  let origin: String
  let session: PhoneLoginSession

  init?(host: PageView, page: WebTab, webView: WKWebView, pageID: String, origin: String, session: PhoneLoginSession) {
    guard let window = host.window, let scene = window.windowScene else { return nil }
    self.page = page
    self.webView = webView
    self.window = window
    self.scene = scene
    self.pageID = pageID
    observing = host.observing
    shownGeneration = PhonePages.shared.engine.shownTabGeneration
    navigation = page.navigationGeneration
    document = page.committedDocuments
    self.origin = origin
    self.session = session
    guard matches(in: host) else { return nil }
  }

  func matches(in host: PageView) -> Bool {
    guard let page, let webView, let window, let scene, host.passwordFill == nil,
          PageView.host(of: pageID) === host, host.registeredPageID == pageID, host.observing == observing,
          host.page === page, PhonePages.shared.page(pageID) === page, host.hostedWebView === webView, page.webView === webView,
          host.window === window, webView.window === window, window.windowScene === scene, webView.superview === host,
          !host.parked, !host.isHidden, !webView.isHidden, !window.isHidden, host.alpha > 0.99, webView.alpha > 0.99,
          host.showsPageAtRest(webView), PhonePages.shared.engine.shownTabID == page.id,
          PhonePages.shared.engine.shownTabGeneration == shownGeneration, page.navigationGeneration == navigation,
          page.committedDocuments == document, document > 0, page.hasCommittedLoad, !page.isSyntheticDocument,
          !page.isLoading, !webView.isLoading, !page.passwordDocumentFailed, page.failure == nil, page.security == .secure,
          webView.hasOnlySecureContent, webView.url.flatMap({ RequestedOrigin.canonical($0.absoluteString) }) == origin,
          UIApplication.shared.isProtectedDataAvailable, PhoneLogins.shared.isCurrent(session),
          scene.activationState == .foregroundActive
    else { return false }
    return true
  }
}

@MainActor
final class PageLoginOfferState {
  var target: PageLoginOfferTarget
  var presentation: LoginOfferPresentation
  let button: PageLoginOfferButton
  var keyboardOverlap: CGFloat
  var menuPresented = false
  var pendingBlur = false

  init(target: PageLoginOfferTarget, presentation: LoginOfferPresentation, button: PageLoginOfferButton, keyboardOverlap: CGFloat) {
    self.target = target
    self.presentation = presentation
    self.button = button
    self.keyboardOverlap = keyboardOverlap
  }

  func matches(_ page: WebTab, in host: PageView) -> Bool {
    target.page === page && target.matches(in: host)
  }
}

@MainActor
final class PageLoginOfferButton: UIButton {
  var onSingleTap: (() -> Void)?
  var onMenuPresentationChanged: ((Bool) -> Void)?
  var onSwipeDismiss: (() -> Void)?

  override init(frame: CGRect) {
    super.init(frame: frame)
    accessibilityIdentifier = "passwordOfferPill"
    titleLabel?.adjustsFontForContentSizeCategory = true
    addAction(UIAction { [weak self] _ in self?.onSingleTap?() }, for: .touchUpInside)
    let pan = UIPanGestureRecognizer(target: self, action: #selector(dragged(_:)))
    addGestureRecognizer(pan)
  }

  required init?(coder: NSCoder) { nil }

  @objc private func dragged(_ gesture: UIPanGestureRecognizer) {
    let dy = gesture.translation(in: self).y
    switch gesture.state {
    case .changed:
      let offset = dy > 0 ? dy : dy * 0.2
      transform = CGAffineTransform(translationX: 0, y: offset)
      alpha = max(0.35, 1 - max(0, dy) / 56)
    case .ended, .cancelled:
      let velocity = gesture.velocity(in: self).y
      if dy > 18 || velocity > 280 {
        onSwipeDismiss?()
      } else {
        UIView.animate(withDuration: 0.16, delay: 0, options: [.curveEaseOut, .allowUserInteraction]) {
          self.transform = .identity
          self.alpha = 1
        }
      }
    default:
      break
    }
  }

  override func contextMenuInteraction(_ interaction: UIContextMenuInteraction, willDisplayMenuFor configuration: UIContextMenuConfiguration, animator: (any UIContextMenuInteractionAnimating)?) {
    super.contextMenuInteraction(interaction, willDisplayMenuFor: configuration, animator: animator)
    onMenuPresentationChanged?(true)
  }

  override func contextMenuInteraction(_ interaction: UIContextMenuInteraction, willEndFor configuration: UIContextMenuConfiguration, animator: (any UIContextMenuInteractionAnimating)?) {
    super.contextMenuInteraction(interaction, willEndFor: configuration, animator: animator)
    onMenuPresentationChanged?(false)
  }

  func configure(presentation: LoginOfferPresentation, origin: String, onPick: @escaping @MainActor (LoginPick, Bool) -> Void, onAll: @escaping @MainActor () -> Void) {
    var config = UIButton.Configuration.glass()
    config.cornerStyle = .capsule
    config.contentInsets = NSDirectionalEdgeInsets(top: 8, leading: 14, bottom: 8, trailing: 14)
    config.imagePadding = 6
    config.titleLineBreakMode = .byTruncatingMiddle
    config.baseForegroundColor = .label
    config.image = UIImage(systemName: "key.fill", withConfiguration: UIImage.SymbolConfiguration(textStyle: .subheadline, scale: .small))
    config.titleTextAttributesTransformer = UIConfigurationTextAttributesTransformer { incoming in
      var out = incoming
      let metrics = UIFontMetrics(forTextStyle: .subheadline)
      out.font = metrics.scaledFont(for: UIFont.systemFont(ofSize: 15, weight: .medium))
      return out
    }
    switch presentation {
    case .single(let row):
      let label = row.username.isEmpty ? String(localized: "Fill Password") : row.username
      config.title = label
      config.indicator = .none
      configuration = config
      showsMenuAsPrimaryAction = false
      menu = nil
      onSingleTap = { onPick(row.pick, true) }
      accessibilityLabel = row.username.isEmpty ? String(localized: "Fill Password") : String(localized: "Fill password for \(row.username)")
    case .menu(let rows, let total, let showsProfile, let hasMore):
      config.title = String(localized: "\(total) Passwords")
      config.indicator = .popup
      configuration = config
      onSingleTap = nil
      var elements: [UIMenuElement] = rows.map { row in
        UIAction(
          title: row.username.isEmpty ? String(localized: "No username") : row.username,
          subtitle: showsProfile ? row.profile : nil,
          image: UIImage(systemName: "key.fill")
        ) { _ in
          onPick(row.pick, false)
        }
      }
      if hasMore {
        let more = UIAction(title: String(localized: "All Passwords…"), image: UIImage(systemName: "magnifyingglass")) { _ in
          onAll()
        }
        elements.append(UIMenu(options: .displayInline, children: [more]))
      }
      menu = UIMenu(title: origin, children: elements)
      showsMenuAsPrimaryAction = true
      accessibilityLabel = String(localized: "Choose from \(total) saved passwords")
    }
  }
}

extension PageView {
  @MainActor
  func showPasswordOffer(presentation: LoginOfferPresentation, target: PageLoginOfferTarget) {
    let overlap = currentKeyboardOverlap()
    if let existing = passwordOffer,
       existing.target.page === target.page,
       existing.target.webView === target.webView,
       existing.target.pageID == target.pageID,
       existing.target.observing == target.observing,
       existing.target.shownGeneration == target.shownGeneration,
       existing.target.navigation == target.navigation,
       existing.target.document == target.document,
       existing.target.origin == target.origin,
       existing.target.session == target.session,
       existing.presentation == presentation {
      existing.target = target
      existing.pendingBlur = false
      existing.keyboardOverlap = overlap
      bringPasswordChromeToFront()
      layoutPasswordOffer()
      return
    }
    if let existing = passwordOffer, existing.menuPresented { return }
    let isFresh = passwordOffer == nil
    let button = passwordOffer?.button ?? PageLoginOfferButton()
    button.onMenuPresentationChanged = { [weak self] presented in
      guard let self, let offer = self.passwordOffer else { return }
      offer.menuPresented = presented
      if !presented, offer.pendingBlur { self.clearPasswordOffer() }
    }
    button.onSwipeDismiss = { [weak self] in
      self?.dismissPasswordOfferAnimated()
    }
    button.configure(
      presentation: presentation,
      origin: target.origin,
      onPick: { [weak self] pick, viaSuggestion in
        guard let self else { return }
        UIImpactFeedbackGenerator(style: .light).impactOccurred()
        Task { @MainActor [weak self] in
          guard let self, target.matches(in: self) else { return }
          _ = await self.fillPassword(preselected: pick, viaSuggestion: viaSuggestion)
        }
      },
      onAll: { [weak self] in
        guard let self else { return }
        Task { @MainActor [weak self] in
          guard let self, target.matches(in: self) else { return }
          _ = await self.fillPassword()
        }
      }
    )
    if button.superview !== self { addSubview(button) }
    passwordOffer = PageLoginOfferState(target: target, presentation: presentation, button: button, keyboardOverlap: overlap)
    bringPasswordChromeToFront()
    layoutPasswordOffer()
    applyObscuredInsets()
    if isFresh, !button.isHidden {
      button.alpha = 0
      button.transform = CGAffineTransform(translationX: 0, y: 4)
      UIView.animate(withDuration: 0.14, delay: 0, options: [.curveEaseOut, .beginFromCurrentState, .allowUserInteraction]) {
        button.alpha = 1
        button.transform = .identity
      }
    }
  }

  @MainActor
  private func dismissPasswordOfferAnimated() {
    PageLoginOffers.shared.invalidate(self)
    guard let offer = passwordOffer else { return }
    passwordOffer = nil
    let button = offer.button
    button.onSingleTap = nil
    button.onMenuPresentationChanged = nil
    button.onSwipeDismiss = nil
    button.menu = nil
    applyObscuredInsets()
    UIView.animate(withDuration: 0.14, delay: 0, options: [.curveEaseIn, .beginFromCurrentState]) {
      button.alpha = 0
      button.transform = CGAffineTransform(translationX: 0, y: 14)
    } completion: { _ in
      MainActor.assumeIsolated { button.removeFromSuperview() }
    }
  }

  @MainActor
  func blurPasswordOffer() {
    guard let offer = passwordOffer else { return }
    if offer.menuPresented {
      offer.pendingBlur = true
      return
    }
    clearPasswordOffer()
  }

  @MainActor
  func clearPasswordOffer() {
    PageLoginOffers.shared.invalidate(self)
    guard let offer = passwordOffer else { return }
    passwordOffer = nil
    offer.button.onSingleTap = nil
    offer.button.onMenuPresentationChanged = nil
    offer.button.onSwipeDismiss = nil
    offer.button.menu = nil
    offer.button.removeFromSuperview()
    applyObscuredInsets()
  }

  @MainActor
  var passwordOfferBottomInset: CGFloat {
    guard let button = passwordOffer?.button, button.superview === self, !button.isHidden else { return 0 }
    return KeyboardVisibilityRules.offerClearance
  }

  @MainActor
  func bringPasswordChromeToFront() {
    if let button = passwordOffer?.button, button.superview === self { bringSubviewToFront(button) }
    if let banner = passwordSaveBanner, banner.superview === self { bringSubviewToFront(banner) }
  }

  @MainActor
  func layoutPasswordChrome() {
    layoutPasswordOffer()
    layoutPasswordSaveBanner()
  }

  @MainActor
  func layoutPasswordOffer() {
    guard let offer = passwordOffer else { return }
    let availableWidth = max(0, bounds.width - KeyboardVisibilityRules.offerHorizontalMargin * 2)
    let fitting = offer.button.sizeThatFits(CGSize(width: availableWidth, height: KeyboardVisibilityRules.offerMaxHeight))
    guard let frame = KeyboardVisibilityRules.offerPillFrame(
      fittingSize: fitting,
      viewBounds: bounds,
      keyboardOverlap: offer.keyboardOverlap,
      safeBottom: safeAreaInsets.bottom,
      obscuredBottom: obscuredInsets.bottom,
      safeTop: safeAreaInsets.top
    ) else {
      let changed = !offer.button.isHidden
      offer.button.isHidden = true
      if changed { applyObscuredInsets() }
      return
    }
    let changed = offer.button.isHidden
    offer.button.isHidden = false
    if offer.button.bounds.size != frame.size || offer.button.center != CGPoint(x: frame.midX, y: frame.midY) {
      offer.button.bounds = CGRect(origin: .zero, size: frame.size)
      offer.button.center = CGPoint(x: frame.midX, y: frame.midY)
    }
    if changed { applyObscuredInsets() }
  }

  @MainActor
  func updatePasswordOfferKeyboard(from note: Notification) {
    guard let offer = passwordOffer else { return }
    let overlap: CGFloat
    if window != nil, let endFrame = (note.userInfo?[UIResponder.keyboardFrameEndUserInfoKey] as? NSValue)?.cgRectValue {
      overlap = KeyboardVisibilityRules.bottomOverlap(endFrameInView: convert(endFrame, from: nil), viewBounds: bounds)
    } else {
      overlap = currentKeyboardOverlap()
    }
    offer.keyboardOverlap = overlap
    let duration = (note.userInfo?[UIResponder.keyboardAnimationDurationUserInfoKey] as? NSNumber)?.doubleValue ?? 0
    let curveRaw = (note.userInfo?[UIResponder.keyboardAnimationCurveUserInfoKey] as? NSNumber)?.uintValue ?? 7
    let options = UIView.AnimationOptions(rawValue: (curveRaw << 16) | UIView.AnimationOptions.beginFromCurrentState.rawValue | UIView.AnimationOptions.allowUserInteraction.rawValue)
    if duration > 0 {
      UIView.animate(withDuration: duration, delay: 0, options: options) {
        self.layoutPasswordOffer()
      }
    } else {
      layoutPasswordOffer()
    }
  }

  @MainActor
  func hidePasswordOfferForKeyboard(from note: Notification) {
    clearPasswordOffer()
  }

  @MainActor
  private func currentKeyboardOverlap() -> CGFloat {
    let screenFrame = PageEditingState.shared.keyboardScreenFrame
    guard !screenFrame.isNull, !screenFrame.isEmpty, window != nil else { return 0 }
    return KeyboardVisibilityRules.bottomOverlap(endFrameInView: convert(screenFrame, from: nil), viewBounds: bounds)
  }
}
