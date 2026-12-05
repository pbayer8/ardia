import ArdiaPasswords
import ArdiaSync
import ExpoModulesCore
import Foundation
import LocalAuthentication
import UIKit

struct PhoneLoginSession: Equatable, Sendable {
  let revision: Int
  let driver: ObjectIdentifier
  let connection: LoginsConnection
  let content: String
}

@MainActor
final class PhoneLogins {
  static let shared = PhoneLogins()
  static let changed = Notification.Name("ArdiaInAppPasswordsChanged")

  struct State: Equatable {
    var supported: Bool
    var providerEnabled: Bool
    var count: Int
    var leftOnPhone: Bool
    var needsScreenLock = false
    var lockUnavailable = false
    var offNotSaved = false
    var saveFailed = false

    var payload: [String: Any] {
      ["supported": supported, "providerEnabled": providerEnabled, "count": count, "leftOnPhone": leftOnPhone,
       "needsScreenLock": needsScreenLock, "lockUnavailable": lockUnavailable, "offNotSaved": offNotSaved, "saveFailed": saveFailed]
    }
  }

  private let store = KeychainLoginStore.fromBundle()
  private let files = LoginFiles.shared
  private let lock = VaultLock.shared
  private let publisher: LoginsPublisher?
  private var driver: LoginsDriver?
  private var enabled: Bool
  private var preferenceLoaded: Bool
  private var revision = 0
  private var settingSerial = 0
  private var settingTask: Task<Void, Never>?
  private var preferenceRetry: Task<Void, Never>?
  private var needsScreenLock = false
  private var lockUnavailable = false
  private var offNotSaved = false
  private var saveFailed = false
  private(set) var state: State
  private var tickets = 0
  private var publishedTicket = 0
  var listener: ((State) -> Void)?

  private init() {
    if let store, let files, let lock {
      publisher = LoginsPublisher(store: store, files: files, lock: lock, note: { PendingCounts.add($0.rawValue) })
    } else {
      publisher = nil
    }
    enabled = files?.isEnabled == true
    preferenceLoaded = UIApplication.shared.isProtectedDataAvailable
    state = State(supported: publisher != nil, providerEnabled: enabled, count: 0, leftOnPhone: false)
    Task { [publisher] in
      await publisher?.onRevokeSettled {
        Task { @MainActor in await PhoneLogins.shared.revokeSettled() }
      }
    }
  }

  private func revokeSettled() async {
    refresh()
    _ = await currentState()
  }

  func providerState(epoch: Int) async -> ProviderState {
    if !preferenceLoaded, UIApplication.shared.isProtectedDataAvailable {
      enabled = files?.isEnabled == true
      preferenceLoaded = true
      invalidate()
    }
    return enabled ? .on : .off
  }

  func drive(_ service: SyncService?) {
    invalidate()
    driver?.stop()
    driver = nil
    guard let publisher else { return }
    guard let service else {
      Task { _ = await publisher.revoke() }
      return
    }
    let next = LoginsDriver(service: service, publisher: publisher, provider: { [weak self] epoch in await self?.providerState(epoch: epoch) ?? .off })
    next.canRun = { UIApplication.shared.isProtectedDataAvailable }
    next.wakeOn = UIApplication.protectedDataDidBecomeAvailableNotification
    next.onReport = { [weak self, weak next] _, report in
      guard let self, let next, self.driver === next, !report.stale else { return }
      if PhoneTestBuild.isOn {
        NSLog("PAGELAB logins published=%d storeFailed=%d stale=%@", report.published, report.storeFailed, report.stale ? "yes" : "no")
      }
      self.publish(State(supported: true, providerEnabled: self.enabled, count: self.enabled ? report.published : 0, leftOnPhone: report.leftOnPhone), ticket: self.takeTicket())
    }
    driver = next
    next.start()
  }

  func refresh() {
    driver?.refresh()
  }

  func currentState() async -> State {
    guard let publisher else { return state }
    let ticket = takeTicket()
    let status = await LoginsStatus.sample(publisher) { epoch in await self.providerState(epoch: epoch) }
    return publish(State(supported: true, providerEnabled: enabled, count: enabled ? status.count : 0, leftOnPhone: status.leftOnPhone), ticket: ticket)
  }

  func setEnabled(_ on: Bool) async -> State {
    settingSerial += 1
    preferenceLoaded = true
    let asked = settingSerial
    enabled = false
    invalidate()
    _ = publish(State(supported: publisher != nil, providerEnabled: false, count: 0, leftOnPhone: state.leftOnPhone), ticket: takeTicket())
    preferenceRetry?.cancel()
    preferenceRetry = nil
    let previous = settingTask
    let next = Task { [weak self] in
      await previous?.value
      guard let self, self.settingSerial == asked else { return }
      await self.applySetting(on)
    }
    settingTask = next
    await next.value
    return await currentState()
  }

  private func applySetting(_ on: Bool) async {
    needsScreenLock = false
    lockUnavailable = false
    offNotSaved = false
    saveFailed = false
    var requested = on
    if on {
      let context = LAContext()
      defer { context.invalidate() }
      var error: NSError?
      if !context.canEvaluatePolicy(.deviceOwnerAuthentication, error: &error) {
        requested = false
        needsScreenLock = error?.code == LAError.passcodeNotSet.rawValue
        lockUnavailable = !needsScreenLock
      }
    }
    do {
      guard let files else { throw StoreFailure(-5) }
      try files.setEnabled(requested)
      enabled = requested
    } catch {
      enabled = false
      offNotSaved = !on
      saveFailed = on
      retryDisabledPreference()
    }
    if !enabled { _ = await publisher?.revoke() }
    refresh()
  }

  private func retryDisabledPreference() {
    preferenceRetry = Task { [weak self] in
      while !Task.isCancelled {
        try? await Task.sleep(for: .seconds(2))
        guard !Task.isCancelled, let self, !self.enabled else { return }
        do {
          guard let files = self.files else { return }
          try files.setEnabled(false)
          self.offNotSaved = false
          _ = await self.currentState()
          return
        } catch {}
      }
    }
  }

  func removeFromPhone() async -> State {
    await setEnabled(false)
  }

  func session() -> PhoneLoginSession? {
    guard enabled, UIApplication.shared.isProtectedDataAvailable, let driver, driver.isActive,
          driver.service.isEnabled, driver.service.loginsConnection.id != nil, let content = driver.service.loginsContent
    else { return nil }
    return PhoneLoginSession(revision: revision, driver: ObjectIdentifier(driver), connection: driver.service.loginsConnection, content: content)
  }

  func isCurrent(_ asked: PhoneLoginSession) -> Bool {
    session() == asked
  }

  func rows(for asked: PhoneLoginSession, origin: String) async -> [PickerRow] {
    guard isCurrent(asked), let store, let files else { return [] }
    let found = await Task.detached(priority: .userInitiated) { () -> [PickerRow] in
      guard let shelf = LoginsFill.shelf(store: store, files: files), shelf.state.connection == asked.connection.id, shelf.state.content == asked.content else { return [] }
      return LoginPicker.rows(shelf: shelf, requestOrigin: origin)
    }.value
    return isCurrent(asked) ? found : []
  }

  func dispatch(_ pick: LoginPick, session asked: PhoneLoginSession, origin: String, context: LAContext, deliver: (String, String) -> Bool) -> FillOutcome {
    guard isCurrent(asked), let store, let files, let lock else { return .refused(.off) }
    context.interactionNotAllowed = true
    return LoginsFill.complete(pick, requestOrigin: origin, context: context, store: store, files: files, lock: lock, lockWait: 0, expectedContent: asked.content) { user, password in
      guard self.isCurrent(asked) else { return false }
      return deliver(user, password)
    }
  }

  func takeExtensionCounts() {
    PendingCounts.takeAutoFill()
  }

  private func invalidate() {
    revision += 1
    NotificationCenter.default.post(name: Self.changed, object: self)
  }

  private func takeTicket() -> Int {
    tickets += 1
    return tickets
  }

  @discardableResult
  private func publish(_ fresh: State, ticket: Int) -> State {
    guard ticket > publishedTicket else { return state }
    publishedTicket = ticket
    var fresh = fresh
    fresh.providerEnabled = enabled
    if !enabled { fresh.count = 0 }
    fresh.needsScreenLock = needsScreenLock
    fresh.lockUnavailable = lockUnavailable
    fresh.offNotSaved = offNotSaved
    fresh.saveFailed = saveFailed
    guard fresh != state else { return state }
    state = fresh
    listener?(fresh)
    return fresh
  }
}
