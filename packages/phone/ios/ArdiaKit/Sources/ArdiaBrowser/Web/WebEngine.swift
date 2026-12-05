#if canImport(UIKit)
import Foundation
import Observation
import UIKit
import WebKit

@MainActor
@Observable
public final class WebEngine {
  public static let liveLimit = 6

  public let tabs: TabStore
  public let blocker: ContentBlocker
  public let downloads: DownloadManager
  public let snapshots: TabSnapshotStore
  public var shareRequest: URL?
  public var isInspectable = false
  @ObservationIgnored public var openExternalURL: (@MainActor (URL) -> Void)?
  @ObservationIgnored public var canMakeWebViews: @MainActor () -> Bool = { true }

  @ObservationIgnored private let roster = LivePageRoster<WebTab>(limit: WebEngine.liveLimit)
  @ObservationIgnored private var notificationTasks: [Task<Void, Never>] = []

  @ObservationIgnored public var openUniversalLink: (@MainActor (URL) async -> Bool)?
  @ObservationIgnored public var onVisit: (@MainActor (UUID, PageVisit) -> Void)?
  @ObservationIgnored public var onDocumentEvent: (@MainActor (UUID, PageDocumentEvent) -> Void)?
  @ObservationIgnored public var onCloseRequested: (@MainActor (UUID) -> Void)?
  @ObservationIgnored public var onPopup: (@MainActor (_ opener: WebTab, _ popup: WebTab) -> Void)?
  @ObservationIgnored public var onOpenLink: (@MainActor (_ url: URL, _ opener: UUID, _ inBackground: Bool) -> Void)?
  @ObservationIgnored public var onPrivateBrowsingEnded: (@MainActor () -> Void)?
  @ObservationIgnored public private(set) var shownTabID: UUID?
  @ObservationIgnored public private(set) var shownTabGeneration = 0
  @ObservationIgnored public var onPageProcess: (@MainActor (_ tab: UUID, _ outcome: PageProcessOutcome, _ isPrivate: Bool) -> Void)?
  @ObservationIgnored public var omnibox: Omnibox?
  @ObservationIgnored private let pageScriptControllers = NSHashTable<WKUserContentController>.weakObjects()
  @ObservationIgnored private var extraPageScripts: [WKUserScript] = []
  @ObservationIgnored public var onPageScriptController: (@MainActor (WKUserContentController) -> Void)?
  @ObservationIgnored private var sharedPrivateDataStore: WKWebsiteDataStore?
  @ObservationIgnored private var nightShadeBakes: [ObjectIdentifier: BakedNightShade] = [:]
  @ObservationIgnored private var systemStyleWatches: [ObjectIdentifier: any UITraitChangeRegistration] = [:]
  @ObservationIgnored private var reportedPageDark: Bool?
  @ObservationIgnored public var onPageDarkChange: (@MainActor (Bool) -> Void)?

  struct BakedNightShade: Equatable {
    var host: String?
    var isPrivate: Bool
    var state: NightShadeBake
  }

  public let preferences: BrowsingPreferences

  public init(tabs: TabStore, blocker: ContentBlocker, preferences: BrowsingPreferences, downloads: DownloadManager = DownloadManager(), snapshots: TabSnapshotStore = TabSnapshotStore()) {
    self.tabs = tabs
    self.blocker = blocker
    self.preferences = preferences
    self.downloads = downloads
    self.snapshots = snapshots
    preferences.onNightShadeChange = { [weak self] in self?.broadcastNightShade() }
    preferences.onSwipeNavigationChange = { [weak self] in self?.applySwipeNavigationPreference() }
    preferences.onPageSchemeChange = { [weak self] in self?.applyPageStyle() }
    tabs.onTabsArchived = { [weak self] ids in
      for id in ids { self?.roster.remove(id) }
    }
    tabs.onPrivateTabsClosed = { [weak self] ids, noneLeft in
      guard let self else { return }
      for id in ids { roster.remove(id) }
      snapshots.remove(ids.map { "memory-\($0.uuidString)" })
      if noneLeft { endPrivateBrowsing() }
    }
    tabs.onTabsRemoved = { [weak self] removed in
      guard let self else { return }
      for tab in removed { roster.remove(tab.id) }
      snapshots.removeTabs(removed.map(\.id))
    }
    observeSystem()
  }

  public func webTab(for id: UUID) -> WebTab? {
    guard let tab = tabs.tab(id), !tab.isArchived else { return nil }
    let page = roster.page(id) ?? {
      let page = WebTab(id: id, engine: self, url: URL(string: tab.url))
      roster.register(page, for: id)
      return page
    }()
    roster.activate(id)
    page.pageShown()
    return page
  }

  func revive(_ page: WebTab) {
    guard roster.page(page.id) === page else { return }
    roster.activate(page.id)
  }

  public func existingWebTab(_ id: UUID) -> WebTab? {
    roster.page(id)
  }

  public func openLink(_ url: URL, from tabID: UUID, inBackground: Bool) {
    if let onOpenLink {
      onOpenLink(url, tabID, inBackground)
      return
    }
    let tab = tabs.open(.url(url, origin: .link), placement: .after(tabID), selecting: !inBackground)
    if !inBackground { _ = webTab(for: tab.id) }
  }

  public func download(_ url: URL, from tabID: UUID) {
    guard let webView = roster.page(tabID)?.webView else { return }
    webView.startDownload(using: URLRequest(url: url)) { [weak self] download in
      self?.downloads.track(download)
    }
  }

  public func copyLink(_ url: URL) {
    Task {
      let clean = await omnibox?.cleanURL(url) ?? url
      UIPasteboard.general.url = clean
    }
  }

  public func share(_ url: URL) {
    Task {
      shareRequest = await omnibox?.cleanURL(url) ?? url
    }
  }

  public var pageStyle: UIUserInterfaceStyle {
    switch preferences.pageScheme {
    case .light: .light
    case .dark: .dark
    case nil: Self.systemStyle()
    }
  }

  func pageStyleForNewPage() -> UIUserInterfaceStyle {
    watchSystemStyle()
    return pageStyle
  }

  static func systemStyle() -> UIUserInterfaceStyle {
    let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
    let scene = scenes.first { $0.activationState == .foregroundActive } ?? scenes.first
    return scene?.traitCollection.userInterfaceStyle ?? .unspecified
  }

  public var pageIsDark: Bool { pageStyle == .dark }

  public func applyPageStyle() {
    watchSystemStyle()
    let style = pageStyle
    for id in roster.liveIDs { roster.page(id)?.applyPageStyle(style) }
    let dark = style == .dark
    guard reportedPageDark != dark else { return }
    reportedPageDark = dark
    onPageDarkChange?(dark)
  }

  private func watchSystemStyle() {
    for scene in UIApplication.shared.connectedScenes.compactMap({ $0 as? UIWindowScene }) where systemStyleWatches[ObjectIdentifier(scene)] == nil {
      systemStyleWatches[ObjectIdentifier(scene)] = scene.registerForTraitChanges([UITraitUserInterfaceStyle.self]) { [weak self] (_: UIWindowScene, _: UITraitCollection) in
        guard let self, self.preferences.pageScheme == nil else { return }
        self.applyPageStyle()
      }
    }
  }

  private func applySwipeNavigationPreference() {
    for id in roster.liveIDs { roster.page(id)?.applySwipeNavigation(preferences.swipeNavigation) }
  }

  func privateDataStore() -> WKWebsiteDataStore {
    if let sharedPrivateDataStore { return sharedPrivateDataStore }
    let store = WKWebsiteDataStore.nonPersistent()
    sharedPrivateDataStore = store
    return store
  }

  func isCaptureGranted(_ needed: Set<SitePermission>, origin: String, isPrivate: Bool) -> Bool {
    !isPrivate && preferences.sitePermissions.allows(needed, origin: origin)
  }

  func grantCapture(_ granted: Set<SitePermission>, origin: String, host: String, isPrivate: Bool) {
    guard !isPrivate else { return }
    preferences.sitePermissions.allow(granted, origin: origin, host: host)
  }

  public func revokeCapture(_ revoked: Set<SitePermission>, origin: String) {
    for permission in revoked { preferences.sitePermissions.revoke(permission, origin: origin) }
    for id in roster.liveIDs {
      guard let page = roster.page(id), !page.isPrivate else { continue }
      page.endCapture(revoked, origin: origin)
    }
  }

  private func endPrivateBrowsing() {
    preferences.endPrivateBrowsing()
    blocker.settings.endPrivateBrowsing()
    onPrivateBrowsingEnded?()
    guard let store = sharedPrivateDataStore else { return }
    sharedPrivateDataStore = nil
    Task { await store.removeData(ofTypes: WKWebsiteDataStore.allWebsiteDataTypes(), modifiedSince: .distantPast) }
  }

  func installPageScripts(on controller: WKUserContentController, host: String?, isPrivate: Bool) {
    if !pageScriptControllers.contains(controller) {
      pageScriptControllers.add(controller)
      nightShadeBakes[ObjectIdentifier(controller)] = nil
      controller.addScriptMessageHandler(PageMessageProxy(engine: self), contentWorld: ReadableContent.world, name: PageScripts.handlerName)
      onPageScriptController?(controller)
    }
    bakeNightShade(into: controller, host: host, isPrivate: isPrivate)
  }

  public var keepsLive: Set<UUID> {
    get { roster.kept }
    set { roster.kept = newValue }
  }

  public var keepsLiveWhileMemoryAllows: Set<UUID> {
    get { roster.keptWhileMemoryAllows }
    set { roster.keptWhileMemoryAllows = newValue }
  }

  public func setExtraPageScripts(_ scripts: [WKUserScript]) {
    extraPageScripts = scripts
    for controller in pageScriptControllers.allObjects {
      guard let baked = nightShadeBakes[ObjectIdentifier(controller)] else { continue }
      rebuildUserScripts(of: controller, state: baked.state)
    }
  }

  private func rebuildUserScripts(of controller: WKUserContentController, state: NightShadeBake) {
    controller.removeAllUserScripts()
    blocker.restoreUserScripts(on: controller)
    PagePasswordFields.install(on: controller)
    controller.addUserScript(WKUserScript(source: PageScripts.nightShade(state), injectionTime: .atDocumentStart, forMainFrameOnly: true, in: ReadableContent.world))
    for script in extraPageScripts { controller.addUserScript(script) }
  }

  func prepareNightShade(of controller: WKUserContentController, toHost host: String?, isPrivate: Bool) {
    guard pageScriptControllers.contains(controller) else { return }
    bakeNightShade(into: controller, host: host, isPrivate: isPrivate)
  }

  func bakedNightShade(of controller: WKUserContentController) -> BakedNightShade? {
    nightShadeBakes[ObjectIdentifier(controller)]
  }

  func recordNightShadeVerdict(_ verdict: NightShadeVerdict, host: String?, isPrivate: Bool) {
    preferences.nightShadeVerdicts.record(verdict, for: host, isPrivate: isPrivate)
  }

  private func bakeNightShade(into controller: WKUserContentController, host: String?, isPrivate: Bool) {
    let key = ObjectIdentifier(controller)
    let state = NightShadeBake(
      mode: preferences.nightShade(for: host, isPrivate: isPrivate),
      verdict: preferences.nightShadeVerdicts.verdict(for: host, isPrivate: isPrivate)
    )
    let previous = nightShadeBakes[key]
    nightShadeBakes[key] = BakedNightShade(host: host, isPrivate: isPrivate, state: state)
    guard previous?.state != state else { return }
    rebuildUserScripts(of: controller, state: state)
    let live = Set(pageScriptControllers.allObjects.map(ObjectIdentifier.init))
    nightShadeBakes = nightShadeBakes.filter { live.contains($0.key) }
  }

  private func broadcastNightShade() {
    for controller in pageScriptControllers.allObjects {
      guard let baked = nightShadeBakes[ObjectIdentifier(controller)] else { continue }
      bakeNightShade(into: controller, host: baked.host, isPrivate: baked.isPrivate)
    }
    for id in roster.liveIDs {
      guard let page = roster.page(id) else { continue }
      page.applyNightShade(preferences.nightShade(for: page.host, isPrivate: page.isPrivate))
    }
  }

  public func discardBackgroundTabs(keepingShown: Bool = true) {
    roster.discardAll(keeping: Set([tabs.selectedTabID, keepingShown ? shownTabID : nil].compactMap { $0 }))
  }

  public func show(_ id: UUID?) {
    guard shownTabID != id else { return }
    shownTabGeneration += 1
    shownTabID = id
    if let id { roster.page(id)?.pageShown() }
  }

  public func saveAll() {
    for id in roster.liveIDs { roster.page(id)?.saveState() }
  }

  func openPopup(from opener: WebTab, url: URL, configuration: WKWebViewConfiguration) -> WKWebView? {
    let tab = tabs.open(.url(url, origin: .link), placement: .after(opener.id), selecting: true)
    let page = WebTab(id: tab.id, engine: self, url: url, popupConfiguration: configuration)
    roster.register(page, for: tab.id)
    roster.activate(tab.id)
    onPopup?(opener, page)
    return page.webView
  }

  private func observeSystem() {
    let center = NotificationCenter.default
    notificationTasks.append(Task { [weak self] in
      for await scene in center.notifications(named: UIScene.didDisconnectNotification).map({ ($0.object as? UIScene).map(ObjectIdentifier.init) }) {
        guard let scene else { continue }
        self?.systemStyleWatches[scene] = nil
      }
    })
    notificationTasks.append(Task { [weak self] in
      for await _ in center.notifications(named: UIApplication.didReceiveMemoryWarningNotification).map({ _ in () }) {
        self?.discardBackgroundTabs()
      }
    })
    notificationTasks.append(Task { [weak self] in
      for await _ in center.notifications(named: UIApplication.didBecomeActiveNotification).map({ _ in () }) {
        self?.pagesShown()
      }
    })
  }

  private func pagesShown() {
    if let shownTabID { roster.page(shownTabID)?.pageShown() }
  }

  isolated deinit {
    notificationTasks.forEach { $0.cancel() }
  }
}

public enum PageVisitKind: String, Sendable {
  case typed
  case link
  case backForward
  case restored
  case redirect
  case sameDocument

  init(_ transition: VisitTransition) {
    switch transition {
    case .typed: self = .typed
    case .backForward: self = .backForward
    case .restored: self = .restored
    default: self = .link
    }
  }
}

public enum PageDocumentEvent: Sendable, Equatable {
  case started
  case committed
  case finished
}

public struct PageVisit: Sendable, Equatable {
  public let url: String
  public let title: String
  public let kind: PageVisitKind
}

@MainActor
final class PageMessageProxy: NSObject, WKScriptMessageHandlerWithReply {
  weak var engine: WebEngine?

  init(engine: WebEngine) {
    self.engine = engine
  }

  func userContentController(_ userContentController: WKUserContentController, didReceive message: WKScriptMessage) async -> (Any?, String?) {
    guard let engine, let body = message.body as? [String: Any], let type = body["type"] as? String else { return (nil, nil) }
    switch type {
    case "nightShade":
      return (engine.preferences.nightShade(for: message.webView?.url?.host(), isPrivate: message.isFromPrivatePage).rawValue, nil)
    case "nightShadeVerdict":
      guard message.frameInfo.isMainFrame, let verdict = (body["verdict"] as? String).flatMap(NightShadeVerdict.init(rawValue:)) else { return (nil, nil) }
      engine.recordNightShadeVerdict(verdict, host: message.frameInfo.securityOrigin.host, isPrivate: message.isFromPrivatePage)
      return (nil, nil)
    default:
      return (nil, nil)
    }
  }
}
#endif
