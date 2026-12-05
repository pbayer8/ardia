import ArdiaBrowser
import ArdiaPasswords
import ArdiaSync
import UIKit
import WebKit

@MainActor
final class PageLoginSaves {
  static let shared = PageLoginSaves()
  static let keep: TimeInterval = 60

  private struct Arm {
    let document: Int
    let token: String
    let origin: String
  }

  private struct Pending {
    let submission: LoginSubmission
    let origin: String
    let profile: String
    let owner: String
    let session: PhoneLoginSession
    weak var webView: WKWebView?
    let document: Int
    let at: TimeInterval
    let sampledWindow: Int?
  }

  private final class Offer {
    let tabID: UUID
    let pageID: String
    let document: Int
    let origin: String
    let username: String
    let profile: String
    let owner: String
    let session: PhoneLoginSession
    let sampledWindow: Int?
    var alert: UIAlertController?
    var watcher: Task<Void, Never>?

    init(tabID: UUID, pageID: String, document: Int, pending: Pending) {
      self.tabID = tabID
      self.pageID = pageID
      self.document = document
      origin = pending.origin
      username = pending.submission.username
      profile = pending.profile
      owner = pending.owner
      session = pending.session
      sampledWindow = pending.sampledWindow
    }
  }

  private let started = ContinuousClock.now
  private let flow = SaveOfferFlow()
  private var arms: [UUID: Arm] = [:]
  private var documents: [UUID: (document: Int, url: String?)] = [:]
  private var pending: [UUID: Pending] = [:]
  private var budgets: [UUID: SaveOffer.Budget] = [:]
  private var expiries: [UUID: Task<Void, Never>] = [:]
  private var offering: Offer?
  private var observers: [NSObjectProtocol] = []

  private init() {
    observers.append(NotificationCenter.default.addObserver(forName: UIApplication.didEnterBackgroundNotification, object: nil, queue: .main) { _ in
      MainActor.assumeIsolated { PageLoginSaves.shared.dropOffer() }
    })
    observers.append(NotificationCenter.default.addObserver(forName: UIApplication.didBecomeActiveNotification, object: nil, queue: .main) { _ in
      MainActor.assumeIsolated { PageLoginSaves.shared.dropExpired() }
    })
    observers.append(NotificationCenter.default.addObserver(forName: UIApplication.protectedDataWillBecomeUnavailableNotification, object: nil, queue: .main) { _ in
      MainActor.assumeIsolated { PageLoginSaves.shared.dropAll() }
    })
    observers.append(NotificationCenter.default.addObserver(forName: PhoneLogins.changed, object: nil, queue: .main) { _ in
      MainActor.assumeIsolated { PageLoginSaves.shared.eligibilityChanged() }
    })
  }

  func start(_ engine: WebEngine) {
    PagePasswordFields.onReport = { webView, sender, body in PageLoginSaves.shared.heard(webView, sender: sender, body) }
    engine.onDocumentEvent = { tabID, event in PageLoginSaves.shared.documentEvent(tabID, event) }
  }

  func forget(_ tabID: UUID) {
    drop(tabID)
    budgets[tabID] = nil
    documents[tabID] = nil
    arms[tabID] = nil
    if offering?.tabID == tabID { dropOffer() }
  }

  func shownPageChanged(_ pageID: String?) {
    if let offering, offering.pageID != pageID { dropOffer() }
    if let pageID, let page = PhonePages.shared.page(pageID) { rearm(page) }
  }

  func pageHidden(_ pageID: String) {
    if offering?.pageID == pageID { dropOffer() }
  }

  func eligibilityChanged() {
    flow.invalidate()
    if let offering, !presentable(offering) { dropOffer() }
    for (tabID, entry) in pending {
      guard let page = PhonePages.shared.engine.existingWebTab(tabID), eligible(origin: entry.origin, page: page, session: entry.session) else {
        drop(tabID)
        continue
      }
    }
    for tabID in Array(documents.keys) {
      guard let page = PhonePages.shared.engine.existingWebTab(tabID) else { continue }
      rearm(page)
    }
  }

  private func now() -> TimeInterval {
    let elapsed = (ContinuousClock.now - started).components
    return Double(elapsed.seconds) + Double(elapsed.attoseconds) / 1e18
  }

  private func documentEvent(_ tabID: UUID, _ event: PageDocumentEvent) {
    switch event {
    case .started:
      if offering?.tabID == tabID { dropOffer() }
    case .committed:
      if offering?.tabID == tabID { dropOffer() }
      guard let page = PhonePages.shared.engine.existingWebTab(tabID) else { return }
      documents[tabID] = (page.committedDocuments, page.webView?.url?.absoluteString)
      budgets[tabID] = nil
      arms[tabID] = nil
      rearm(page)
    case .finished:
      guard let page = PhonePages.shared.engine.existingWebTab(tabID) else { return }
      rearm(page, resend: true)
      if let entry = pending[tabID], page.committedDocuments > entry.document { offer(tabID) }
    }
  }

  private func eligibleOrigin(_ page: WebTab) -> String? {
    guard !page.isPrivate, !page.isSyntheticDocument, page.webView != nil, let committed = documents[page.id], committed.document == page.committedDocuments, committed.document > 0 else { return nil }
    if let pageID = PhonePages.shared.pageID(of: page.id), PageView.host(of: pageID)?.isPrivate == true { return nil }
    return SaveOffer.watchedOrigin(isPrivate: page.isPrivate, committedURL: committed.url, loginsLive: PhoneLogins.shared.savesLogins,
                                   offersToSave: PhoneLogins.shared.offersToSave, neverSaved: PhoneLogins.shared.neverSaved())
  }

  private func eligible(origin: String, page: WebTab, session: PhoneLoginSession) -> Bool {
    if let pageID = PhonePages.shared.pageID(of: page.id), PageView.host(of: pageID)?.isPrivate == true { return false }
    return SaveOffer.isEligible(
      isPrivate: page.isPrivate,
      loginsLive: PhoneLogins.shared.savesLogins,
      offersToSave: PhoneLogins.shared.offersToSave,
      sessionCurrent: PhoneLogins.shared.isCurrent(session),
      neverSaved: PhoneLogins.shared.neverSaved(),
      origin: origin
    )
  }

  private func rearm(_ page: WebTab, resend: Bool = false) {
    guard let webView = page.webView else { return }
    guard let origin = eligibleOrigin(page) else {
      if arms.removeValue(forKey: page.id) != nil {
        flow.invalidate()
        PagePasswordFields.disarm(in: webView)
        if offering?.tabID == page.id { dropOffer() }
      }
      if let entry = pending[page.id], entry.document == page.committedDocuments || !eligible(origin: entry.origin, page: page, session: entry.session) {
        drop(page.id)
      }
      return
    }
    if let arm = arms[page.id], arm.document == page.committedDocuments, arm.origin == origin {
      if resend { PagePasswordFields.arm(in: webView, origin: origin, token: arm.token) }
      return
    }
    let arm = Arm(document: page.committedDocuments, token: SaveOffer.token(), origin: origin)
    arms[page.id] = arm
    PagePasswordFields.arm(in: webView, origin: origin, token: arm.token)
  }

  private func heard(_ webView: WKWebView, sender: String, _ body: Any) {
    guard let armed = SubmissionReport.armed(body), let (pageID, page) = PhonePages.shared.page(showing: webView), page.webView === webView,
          let arm = arms[page.id], arm.document == page.committedDocuments, arm.token == armed, RequestedOrigin.canonical(sender) == arm.origin,
          let origin = eligibleOrigin(page), origin == arm.origin, let host = PageView.host(of: pageID), !host.isPrivate,
          PhonePages.shared.engine.shownTabID == page.id, page.failure == nil
    else { return }
    switch SubmissionReport.parse(body) {
    case .submitted(_, let submission)?:
      if !hold(submission, page: page, pageID: pageID, webView: webView, origin: origin) { submission.wipe() }
    case .gone(_, let field)?:
      guard let entry = pending[page.id], entry.submission.field == field, entry.document == page.committedDocuments, entry.origin == origin else { return }
      offer(page.id)
    case nil:
      return
    }
  }

  private func hold(_ submission: LoginSubmission, page: WebTab, pageID: String, webView: WKWebView, origin: String) -> Bool {
    let tabID = page.id
    var budget = budgets[tabID].flatMap { $0.document == page.committedDocuments ? $0 : nil } ?? SaveOffer.Budget(document: page.committedDocuments)
    let charged = budget.charge(at: now())
    budgets[tabID] = budget
    drop(tabID)
    guard charged, let session = PhoneLogins.shared.session(), let profile = PhoneSyncHost.shared.profileSavingLogins(forPage: pageID),
          let owner = PhoneLogins.shared.loginsOwner(ofProfile: profile)
    else { return false }
    let consent = UsageConsent.state()
    pending[tabID] = Pending(submission: submission, origin: origin, profile: profile, owner: owner, session: session, webView: webView,
                             document: page.committedDocuments, at: now(), sampledWindow: consent.sharing ? consent.generation : nil)
    expiries[tabID] = Task {
      try? await Task.sleep(for: .seconds(Self.keep))
      guard !Task.isCancelled else { return }
      PageLoginSaves.shared.drop(tabID)
    }
    return true
  }

  private func offer(_ tabID: UUID) {
    expiries.removeValue(forKey: tabID)?.cancel()
    guard let entry = pending.removeValue(forKey: tabID) else { return }
    guard offering == nil, now() - entry.at < Self.keep, let webView = entry.webView, let page = PhonePages.shared.engine.existingWebTab(tabID), page.webView === webView,
          let pageID = PhonePages.shared.pageID(of: tabID), eligible(origin: entry.origin, page: page, session: entry.session)
    else { return entry.submission.wipe() }
    let offer = Offer(tabID: tabID, pageID: pageID, document: page.committedDocuments, pending: entry)
    guard presentable(offer) else { return entry.submission.wipe() }
    offering = offer
    Task {
      defer { entry.submission.wipe() }
      let ready = await flow.prepare(
        owner: offer.owner,
        origin: offer.origin,
        username: offer.username,
        hasLoginForm: { await PagePasswordFields.hasLoginForm(in: webView) },
        seal: { () -> (sealed: String, value: SyncService.LoginSeal)? in
          guard let seal = await PhoneLogins.shared.seal(entry.submission, origin: offer.origin, username: offer.username, session: offer.session) else { return nil }
          entry.submission.wipe()
          return (seal.sealed, seal)
        },
        entries: { await PhoneLogins.shared.entries(for: offer.session, owner: offer.owner, origin: offer.origin) },
        eligible: { self.offering === offer && self.presentable(offer) }
      )
      guard let ready, offering === offer, presentable(offer) else { return finish(offer) }
      present(offer, decision: ready.decision, seal: ready.seal)
    }
  }

  private func present(_ offer: Offer, decision: SaveOffer.Decision, seal: SyncService.LoginSeal) {
    guard let root = PageView.host(of: offer.pageID)?.window?.rootViewController, root.presentedViewController == nil else { return finish(offer) }
    let updating = decision == .update
    let alert = UIAlertController(
      title: updating ? String(localized: "Update Password?") : String(localized: "Save Password?"),
      message: "\(offer.origin)\n\(offer.username.isEmpty ? String(localized: "No username") : offer.username)",
      preferredStyle: .alert
    )
    let accept = UIAlertAction(title: updating ? String(localized: "Update") : String(localized: "Save"), style: .default) { _ in
      MainActor.assumeIsolated { PageLoginSaves.shared.answered(offer) { await PageLoginSaves.shared.save(offer, seal: seal, updating: updating) } }
    }
    alert.addAction(accept)
    if !updating {
      alert.addAction(UIAlertAction(title: String(localized: "Never for This Site"), style: .default) { _ in
        MainActor.assumeIsolated { PageLoginSaves.shared.answered(offer) { await PageLoginSaves.shared.never(offer) } }
      })
    }
    alert.addAction(UIAlertAction(title: String(localized: "Not Now"), style: .cancel) { _ in
      MainActor.assumeIsolated { PageLoginSaves.shared.answered(offer, nil) }
    })
    alert.preferredAction = accept
    offer.alert = alert
    root.present(alert, animated: true)
    PendingCounts.add(PendingCounts.passwordsSaveOffered, sampledWindow: offer.sampledWindow)
    offer.watcher = Task { [weak offer] in
      while !Task.isCancelled {
        try? await Task.sleep(for: .milliseconds(250))
        guard !Task.isCancelled, let offer, PageLoginSaves.shared.offering === offer else { return }
        if !PageLoginSaves.shared.presentable(offer) { return PageLoginSaves.shared.dropOffer() }
      }
    }
  }

  private func answered(_ offer: Offer, _ then: (@MainActor () async -> Void)?) {
    guard offering === offer else { return }
    let current = presentable(offer)
    offer.alert = nil
    finish(offer)
    guard current, let then else { return }
    Task { await then() }
  }

  private func save(_ offer: Offer, seal: SyncService.LoginSeal, updating: Bool) async {
    let saved = await PhoneLogins.shared.save(seal, owner: offer.owner, origin: offer.origin, username: offer.username, profileSyncId: offer.profile, session: offer.session)
    if saved {
      PendingCounts.add(updating ? PendingCounts.passwordsUpdated : PendingCounts.passwordsSaved, sampledWindow: offer.sampledWindow)
      return
    }
    PendingCounts.add(PendingCounts.passwordsSaveFailed, sampledWindow: offer.sampledWindow)
    guard let root = PageView.host(of: offer.pageID)?.window?.rootViewController, root.presentedViewController == nil,
          root.view.window?.windowScene?.activationState == .foregroundActive
    else { return }
    let failed = UIAlertController(title: String(localized: "Ardia couldn’t save this password."), message: nil, preferredStyle: .alert)
    failed.addAction(UIAlertAction(title: String(localized: "OK"), style: .default))
    root.present(failed, animated: true)
  }

  private func never(_ offer: Offer) async {
    guard await PhoneLogins.shared.neverSave(offer.origin) else { return }
    PendingCounts.add(PendingCounts.passwordsSaveNever, sampledWindow: offer.sampledWindow)
  }

  private func presentable(_ offer: Offer) -> Bool {
    guard let page = PhonePages.shared.page(offer.pageID), page.id == offer.tabID, !page.isPrivate, page.committedDocuments == offer.document,
          PhonePages.shared.engine.shownTabID == offer.tabID, let host = PageView.host(of: offer.pageID), host.page === page, !host.isPrivate,
          !host.parked, !host.isHidden, let scene = host.window?.windowScene, scene.activationState == .foregroundActive,
          UIApplication.shared.applicationState == .active, eligible(origin: offer.origin, page: page, session: offer.session)
    else { return false }
    return true
  }

  private func finish(_ offer: Offer) {
    guard offering === offer else { return }
    flow.invalidate()
    offering = nil
    offer.watcher?.cancel()
    offer.watcher = nil
    let shown = offer.alert
    offer.alert = nil
    if let shown, shown.presentingViewController != nil { shown.dismiss(animated: false) }
  }

  private func dropOffer() {
    flow.invalidate()
    if let offering { finish(offering) }
  }

  private func drop(_ tabID: UUID) {
    flow.invalidate()
    expiries.removeValue(forKey: tabID)?.cancel()
    pending.removeValue(forKey: tabID)?.submission.wipe()
    if offering?.tabID == tabID { dropOffer() }
  }

  private func dropExpired() {
    let time = now()
    for (tabID, entry) in pending where time - entry.at >= Self.keep { drop(tabID) }
  }

  private func dropAll() {
    flow.invalidate()
    for tabID in Array(pending.keys) { drop(tabID) }
    dropOffer()
  }
}
