import CryptoKit
import Foundation

public actor LoginsPublisher {
  private let queue = DispatchSerialQueue(label: "com.ardia.browser.ios.logins", qos: .userInitiated)
  public nonisolated var unownedExecutor: UnownedSerialExecutor { queue.asUnownedSerialExecutor() }
  public typealias KeySource = @Sendable () async -> Data?
  public typealias LatestView = @Sendable () async -> LoginsView?

  public static let lockWait = 3.0
  public static let retryEvery: Duration = .seconds(2)
  public static let mostRetries = 150

  private let store: any LoginStore
  private let files: LoginFiles
  private let lock: VaultLock
  private let note: @Sendable (MirrorCount) -> Void
  private let lockWait: Double
  private let retryEvery: Duration
  private var settled: (@Sendable () -> Void)?
  private var epoch = 0
  private var latestSerial = Int.min
  private var publishedIndex: LoginIndex?
  private var revokeOwed = false
  private var retrying: Task<Void, Never>?

  public init(store: any LoginStore, files: LoginFiles, lock: VaultLock, lockWait: Double = LoginsPublisher.lockWait, retryEvery: Duration = LoginsPublisher.retryEvery, note: @escaping @Sendable (MirrorCount) -> Void = { _ in }) {
    self.store = store
    self.files = files
    self.lock = lock
    self.lockWait = lockWait
    self.retryEvery = retryEvery
    self.note = note
  }

  public var leftOnPhone: Bool { revokeOwed || files.isOff }

  public var currentEpoch: Int { epoch }

  public func onRevokeSettled(_ body: @escaping @Sendable () -> Void) {
    settled = body
  }

  public func binding() -> StateBinding {
    switch store.readState() {
    case .missing:
      switch store.keyTag() {
      case .missing: return .none
      case .unavailable: return .unavailable
      case .value, .malformed: return .malformed
      }
    case .unavailable: return .unavailable
    case .malformed: return .malformed
    case .value(let state):
      switch store.keyTag() {
      case .unavailable: return .unavailable
      case .value(let tag) where tag == KeyTag(activation: state.activation, connection: state.connection): return .bound(connection: state.connection, content: state.content)
      case .missing, .malformed, .value: return .malformed
      }
    }
  }

  public func publishedCount() -> Int {
    if let publishedIndex { return publishedIndex.entries.count }
    guard !files.isOff, case .value(let state) = store.readState(), let file = files.readIndex(), let index = LoginIndex.open(file, state: state) else { return 0 }
    publishedIndex = index
    return index.entries.count
  }

  @discardableResult
  public func run(_ inputs: LoginsInputs, key: KeySource, since begun: Int? = nil, latestView: LatestView? = nil) async -> PublishReport {
    var report = await pass(inputs, key: key, since: begun ?? epoch, latestView: latestView)
    report.leftOnPhone = leftOnPhone
    return report
  }

  private func pass(_ inputs: LoginsInputs, key: KeySource, since: Int, latestView: LatestView?) async -> PublishReport {
    var begun = since
    guard inputs.connection.serial >= latestSerial else {
      var report = PublishReport()
      report.stale = true
      return report
    }
    latestSerial = inputs.connection.serial
    let decision = LoginsRules.decide(revokeOwed: leftOnPhone, provider: inputs.provider, connection: inputs.connection.id, state: binding(), view: inputs.view)
    var report = PublishReport(decision: decision)
    switch decision {
    case .hold:
      report.published = publishedCount()
      return report
    case .revoke:
      report.revoke = revoke()
      return report
    case .replace:
      guard begun == epoch else {
        report.superseded = true
        return report
      }
      report.revoke = revoke()
      guard report.revoke == .removed else { return report }
      begun = epoch
    case .activate:
      guard begun == epoch else {
        report.superseded = true
        return report
      }
    }
    guard let connection = inputs.connection.id, LoginRecords.isConnection(connection), case .current(let offered) = inputs.view else { return report }
    guard var password = await key() else {
      fail(&report)
      return report
    }
    defer { VaultSecrets.wipe(&password) }
    guard begun == epoch, inputs.connection.serial == latestSerial else {
      report.superseded = true
      return report
    }
    if let latestView, await latestView() != inputs.view {
      report.superseded = true
      return report
    }
    guard begun == epoch, inputs.connection.serial == latestSerial else {
      report.superseded = true
      return report
    }
    activate(offered, connection: connection, serial: inputs.connection.serial, key: password, report: &report)
    return report
  }

  public func providerTurnedOff() -> RevokeOutcome {
    revoke()
  }

  public func revoke(serial: Int) -> RevokeOutcome {
    latestSerial = max(latestSerial, serial)
    return revoke()
  }

  @discardableResult
  public func revoke() -> RevokeOutcome {
    epoch += 1
    publishedIndex = nil
    let wasOwed = leftOnPhone
    var denial = Denial()
    let outcome: RevokeOutcome
    if let held = lock.held(within: lockWait, { deny(&denial) }) {
      outcome = held
    } else {
      outcome = deny(&denial) == .failed ? .failed : .pending
    }
    if denial.markerFailed { note(.storeFailed) }
    files.removeStrandedTemps()
    var reported = outcome
    if outcome == .removed {
      let indexGone = files.removeIndex()
      revokeOwed = !indexGone || (try? files.clearOff()) == nil
      if !indexGone { reported = .pending }
    } else {
      revokeOwed = true
    }
    if revokeOwed {
      retrySoon()
    } else if wasOwed {
      settled?()
    }
    return reported
  }

  private struct Denial {
    var markerFailed = false
  }

  private func deny(_ denial: inout Denial) -> RevokeOutcome {
    if (try? store.deleteAll()) != nil { return .removed }
    if (try? store.deleteState()) != nil || (try? store.denyState()) != nil { return .denied }
    if (try? files.setOff()) == nil { denial.markerFailed = true }
    return .failed
  }

  private func retrySoon() {
    guard retrying == nil else { return }
    retrying = Task { [weak self] in
      for _ in 0..<Self.mostRetries {
        guard let every = self?.retryEvery else { break }
        try? await Task.sleep(for: every)
        guard let self, await self.retryOwed() else { break }
      }
      await self?.retryDone()
    }
  }

  private func retryOwed() -> Bool {
    guard revokeOwed else { return false }
    _ = revoke()
    return revokeOwed
  }

  private func retryDone() {
    retrying = nil
  }

  private func fail(_ report: inout PublishReport) {
    note(.storeFailed)
    report.storeFailed += 1
  }

  private func activate(_ offered: OfferedLogins, connection: String, serial: Int, key: Data, report: inout PublishReport) {
    let activation = UUID().uuidString
    let indexKey = SymmetricKey(size: .bits256)
    let index = LoginIndex(activation: activation, connection: connection, truncated: offered.truncated, entries: offered.entries)
    guard let sealed = index.sealed(with: indexKey) else {
      fail(&report)
      return
    }
    let state = LoginsState(activation: activation, connection: connection, serial: serial, content: offered.content, digest: LoginRecords.digest(sealed), indexKey: indexKey.withUnsafeBytes { Data($0) })
    var copy = key
    defer { VaultSecrets.wipe(&copy) }
    var denial = Denial()
    let done = lock.held(within: lockWait) { () -> Bool in
      files.removeStrandedTemps()
      do {
        try store.deleteAll()
        files.removeIndex()
        try store.addKey(&copy, tag: KeyTag(activation: activation, connection: connection))
        try files.writeIndex(sealed)
        try store.addState(state)
        return true
      } catch {
        let outcome = deny(&denial)
        if outcome != .removed { revokeOwed = true }
        return false
      }
    }
    if denial.markerFailed { note(.storeFailed) }
    switch done {
    case nil: report.lockBusy = true
    case false?:
      fail(&report)
      if revokeOwed { retrySoon() }
    case true?:
      publishedIndex = index
      report.published = index.entries.count
    }
  }
}
