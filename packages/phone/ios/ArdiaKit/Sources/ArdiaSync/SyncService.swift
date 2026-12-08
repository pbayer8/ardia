@preconcurrency import ArdiaSyncCore
import ArdiaPasswords
import Foundation
import Observation
#if canImport(UIKit)
import UIKit
#endif
#if os(iOS)
import BackgroundTasks
#endif

public struct PhraseCheck: Equatable, Sendable {
  public var wordCount: Int
  public var counterText: String
  public var isTooLong: Bool
  public var problem: String?
  public var isValid: Bool
}

public enum PinOutcome: Equatable, Sendable {
  case pinned
  case alreadyPinned
  case failed
}

public enum ConnectResult: Equatable, Sendable {
  case connected
  case invalidPhrase(String)
  case mismatch
  case noSyncData
  case folderUnavailable
  case keychainFailed
  case busy

  public var message: String? {
    switch self {
    case .connected: nil
    case .invalidPhrase(let message): message
    case .mismatch: "This recovery phrase doesn’t match the synced data in this folder. Check the phrase, or choose the folder your other devices sync to."
    case .noSyncData: "There’s no synced data in this folder yet. Choose the folder your other devices sync to, or wait for it to finish downloading."
    case .folderUnavailable: "Ardia can’t open this folder. Choose the Ardia Sync folder in iCloud Drive."
    case .keychainFailed: "Couldn’t save the sync key in your Keychain."
    case .busy: "Ardia is still turning off sync. Try again in a moment."
    }
  }
}

@MainActor
@Observable
public final class SyncService {
  public static let backgroundTaskIdentifier = "com.ardia.browser.ios.sync"
  nonisolated public static let wordCount = RecoveryPhrase.wordCount

  public private(set) var phase: SyncPhase = .off
  public private(set) var snapshot: SyncSnapshot = .empty {
    didSet { settlePins() }
  }
  private var pinnedThisSession: Set<PinnedPage> = []
  public private(set) var pendingDownloads = 0
  public private(set) var lastSynced: Date?
  public private(set) var isEnabled = false
  private var started = false
  private var hasEngine = false
  private var engineGeneration = 0
  private var spacesKnownGeneration: Int?
  public var hasReadCache: Bool {
    if isDemo { return true }
    if hasEngine { return spacesKnownGeneration == engineGeneration }
    return started && !isEnabled
  }
  public var isCycleRunning: Bool { running }
  public private(set) var folderName: String?
  public let isDemo: Bool

  public var deviceName: String {
    didSet {
      guard deviceName != oldValue else { return }
      let trimmed = deviceName.trimmingCharacters(in: .whitespacesAndNewlines)
      meta.deviceName = trimmed.isEmpty ? SyncMeta.defaultDeviceName : trimmed
      saveMeta()
      localDidChange()
    }
  }

  public var selectedProfileId: String? {
    didSet {
      guard selectedProfileId != oldValue else { return }
      meta.selectedProfileId = selectedProfileId
      saveMeta()
    }
  }

  public var devicesThatReceiveTabs: [SyncedDevice] { devicesThatReceiveTabs(in: selectedProfileId) }

  public func devicesThatReceiveTabs(in profileSyncId: String?) -> [SyncedDevice] {
    guard let profile = snapshot.profile(profileSyncId) else { return [] }
    return (profile.sendTargets ?? []).compactMap { id in snapshot.devices.first { $0.id == id && $0.canReceiveTabs && !$0.isCurrent } }
  }

  public var selectedProfile: SyncedProfile? { snapshot.profile(selectedProfileId) }

  @ObservationIgnored public var loginsRevoker: (@MainActor (Int) async -> Bool)?
  @ObservationIgnored var afterLoginsRevoked: (@MainActor () async -> Void)?
  @ObservationIgnored var cycleReturned: (@MainActor () async -> Void)?
  @ObservationIgnored var retirementWillForget: (@MainActor () async -> Void)?
  @ObservationIgnored var afterEngineRetired: (@MainActor () async -> Void)?
  @ObservationIgnored var cycleStarted: (@MainActor () -> Void)?
  @ObservationIgnored var coordinationSchedule: SyncCoordination.Schedule?
  @ObservationIgnored var transitionDeadlineElapsed: @Sendable () async -> Void = { try? await Task.sleep(for: SyncService.transitionDeadline) }
  var hasPendingRetirement: Bool { meta.retiringDeviceId != nil }
  var awaitsFolderRead: Bool { meta.loginsAwaitFolderRead == true }
  var deviceIdNow: String? { meta.deviceId }
  var hasForegroundLoop: Bool { foregroundLoop != nil }
  public private(set) var loginsRevokeFailed = false
  public private(set) var loginsConnection = LoginsConnection(id: nil, serial: 0)
  private var snapshotContent: String?
  private var snapshotConnection: String?
  public var isStarted: Bool { started }

  public var loginsViewIsCurrent: Bool {
    guard !awaitsFolderRead, engine != nil, hasReadCache, let id = loginsConnection.id else { return false }
    return snapshotConnection == id
  }

  public var loginsContent: String? {
    loginsViewIsCurrent ? snapshotContent : nil
  }

  public var loginsView: LoginsView {
    loginsViewIsCurrent ? Self.loginsView(in: snapshot) : .unread
  }

  nonisolated public static func loginsView(in snapshot: SyncSnapshot) -> LoginsView {
    guard let owners = snapshot.logins else { return .unread }
    let profiles = snapshot.profiles
    func name(_ owner: String) -> String {
      profiles.first { $0.syncId == owner }?.name ?? profiles.first { $0.loginsOwner == owner }?.name ?? "Profile"
    }
    return .current(LoginRecords.offered(owners.map { entry in
      OwnerLogins(owner: entry.owner, ownerName: name(entry.owner), logins: entry.logins.map { SyncedLoginInput(origin: $0.origin, username: $0.username, sealed: $0.sealed) })
    }, truncated: snapshot.loginsTruncated ?? false))
  }

  public func loginsPasswordKey() -> Data? {
    guard !isDemo, meta.enabled, !meta.outOfSync, !stopping, let deviceId = meta.deviceId, deviceId == loginsConnection.id,
          var entropy = keyStore.load(account: deviceId)
    else { return nil }
    defer { VaultSecrets.wipe(&entropy) }
    return PasswordKey.derive(entropy: entropy)
  }

  private func dropLoginsConnection() async -> Bool {
    loginsConnection = LoginsConnection(id: nil, serial: loginsConnection.serial + 1)
    let revoked = await loginsRevoker?(loginsConnection.serial) ?? true
    loginsRevokeFailed = !revoked
    return revoked
  }

  private var stillOwned: Bool { SyncLease.current?.isOwned ?? true }

  private func settleIfStillOwned() {
    guard stillOwned else { return }
    settleLoginsConnection()
  }

  private func fenceTimedOutTransition() {
    stopping = false
    foregroundLoop?.cancel()
    foregroundLoop = nil
    debounce?.cancel()
    debounce = nil
    if let held = engine {
      held.disown()
      engine = nil
      clearSnapshot()
    }
    Task { [weak self] in
      await SyncLease.$current.withValue(nil) {
        await self?.transitionsSettled()
        self?.start()
      }
    }
  }

  private func settleLoginsConnection() {
    let id = meta.enabled && !meta.outOfSync && !stopping ? meta.deviceId : nil
    guard id != loginsConnection.id else { return }
    loginsConnection = LoginsConnection(id: id, serial: loginsConnection.serial + 1)
  }

  private func takeSnapshot(_ fresh: SyncSnapshot?, from engine: SyncEngine, readFromFolder: Bool) {
    if let fresh {
      if !Self.same(fresh, snapshot) { snapshot = fresh }
      if case .current(let offered) = Self.loginsView(in: snapshot) { snapshotContent = offered.content } else { snapshotContent = nil }
    }
    if readFromFolder, fresh != nil, meta.loginsAwaitFolderRead == true {
      meta.loginsAwaitFolderRead = nil
      saveMeta()
    }
    guard meta.loginsAwaitFolderRead != true else { return }
    snapshotConnection = engine.deviceId
  }

  private func clearSnapshot() {
    snapshot = .empty
    snapshotConnection = nil
    snapshotContent = nil
  }

  public func isPinned(_ url: URL, profileSyncId: String? = nil) -> Bool {
    let page = url.absoluteString
    let profile = snapshot.profile(profileSyncId ?? selectedProfileId)
    let pin = PinnedPage(profile: profile?.syncId ?? profileSyncId ?? "", url: page)
    return pinnedThisSession.contains(pin) || (profile?.bookmarks.containsPage(page) ?? false)
  }

  private func settlePins() {
    guard !pinnedThisSession.isEmpty else { return }
    let left: Set<PinnedPage> = snapshot == .empty ? [] : pinnedThisSession.filter { pin in
      snapshot.profiles.first { $0.syncId == pin.profile }.map { !$0.bookmarks.containsPage(pin.url) } ?? true
    }
    if left != pinnedThisSession { pinnedThisSession = left }
  }

  public var statusText: String {
    switch phase {
    case .off: return "Off"
    case .starting: return "Starting up"
    case .updating: return "Updating" + waitingText
    case .updated: return "Updated just now" + waitingText
    case .stalled:
      guard let lastSynced else { return "Not syncing" }
      return "Not syncing · Last synced \(Self.relative.localizedString(for: lastSynced, relativeTo: now()))"
    case .offline: return "Offline"
    case .needsFolderAccess: return "Choose your sync folder again to keep syncing."
    case .locked: return "Enter your recovery phrase to keep syncing on this iPhone."
    case .reset: return Self.resetMessage
    }
  }

  @ObservationIgnored public weak var source: (any LocalBrowsingSource)?
  @ObservationIgnored private let files: SyncFiles
  @ObservationIgnored private let keyStore: any SyncKeyStore
  @ObservationIgnored private var meta: SyncMeta
  @ObservationIgnored private var engine: SyncEngine? {
    didSet {
      guard engine !== oldValue else { return }
      engineGeneration += 1
      hasEngine = engine != nil
    }
  }
  @ObservationIgnored private var running = false
  @ObservationIgnored private var again = false
  @ObservationIgnored private var idle: [CheckedContinuation<Void, Never>] = []
  @ObservationIgnored private var visitsDue = true
  @ObservationIgnored private var visitGeneration = 0
  @ObservationIgnored private var dueVisits: Set<String> = []
  @ObservationIgnored private var stopping = false
  @ObservationIgnored private var transitionTail: Task<Void, Never>?
  @ObservationIgnored private var transitioning = false
  @ObservationIgnored private var cycleOwed = false
  @ObservationIgnored private var transitionsRun = 0
  @ObservationIgnored private(set) var transitionsAskedFor = 0
  @ObservationIgnored var transitionWillRun: (@MainActor () async -> Void)?
  @ObservationIgnored var transitionBodyEnded: (@MainActor () -> Void)?
  @ObservationIgnored var afterEngineSetAside: (@MainActor () async -> Void)?
  @ObservationIgnored private var recoveryOwed: Recovery?
  @ObservationIgnored var holdFolderCheck: (@MainActor () async -> Void)?
  @ObservationIgnored public var labFolderCheckDelay: Duration = .zero
  @ObservationIgnored private var localDirty = false
  @ObservationIgnored private var foreground = false
  @ObservationIgnored private var backgrounded = false
  @ObservationIgnored private var missingSince: Date?
  @ObservationIgnored private var foregroundLoop: Task<Void, Never>?
  @ObservationIgnored private var debounce: Task<Void, Never>?
  @ObservationIgnored private var retiring: Task<Void, Never>?
  @ObservationIgnored private let now: @Sendable () -> Date
  @ObservationIgnored private let coordinationTimeout: TimeInterval

  public static let defaultDirectory = URL.applicationSupportDirectory.appending(path: "Sync", directoryHint: .isDirectory)
  static let cycleInterval: Duration = .seconds(15)
  static let afterEdit: Duration = .seconds(3)
  static let historyWindow: TimeInterval = 90 * 86_400
  static let resetConfirmation: TimeInterval = 60
  static let transitionDeadline: Duration = .seconds(120)
  static let visitOverlap: TimeInterval = 300
  static let resetMessage = "This device is out of sync. Sync may have been reset from another device."

  private static weak var active: SyncService?

  public init(
    directory: URL = SyncService.defaultDirectory,
    keyStore: any SyncKeyStore = KeychainKeyStore(service: "Ardia Sync Key"),
    coordinationTimeout: TimeInterval = SyncFolderAccess.defaultTimeout,
    now: @escaping @Sendable () -> Date = Date.init
  ) {
    files = SyncFiles(directory: directory)
    self.keyStore = keyStore
    self.now = now
    self.coordinationTimeout = coordinationTimeout
    meta = files.loadMeta()
    deviceName = meta.deviceName
    selectedProfileId = meta.selectedProfileId
    lastSynced = meta.lastSyncedAt
    folderName = meta.folder?.name
    isDemo = false
  }

  private init(demo snapshot: SyncSnapshot) {
    files = SyncFiles(directory: URL(filePath: "/dev/null"))
    keyStore = DemoKeyStore()
    now = Date.init
    coordinationTimeout = SyncFolderAccess.defaultTimeout
    meta = SyncMeta(deviceName: "iPhone", enabled: true)
    deviceName = "iPhone"
    isDemo = true
    self.snapshot = snapshot
    phase = .updated
    isEnabled = true
    folderName = "Ardia Sync"
    lastSynced = .now
  }

  public static var demo: SyncService { SyncService(demo: .demo) }

  public func start() {
    guard !isDemo, !stopping, !transitioning, engine == nil else { return }
    Self.active = self
    started = true
    defer { settleLoginsConnection() }
    guard let engine = openEngine() else { return }
    set(\.phase, .starting)
    adopt(engine)
  }

  private func unchanged(since generation: Int) -> Bool {
    engineGeneration == generation && !stopping
  }

  private enum Recovery {
    case startOver(SyncEngine)
    case reset(SyncEngine, serial: Int)
  }

  @discardableResult
  private func enqueue<Value: Sendable>(ifTimedOut fallback: Value, _ body: @escaping @MainActor () async -> Value) -> Task<Value, Never> {
    transitionsAskedFor += 1
    let previous = transitionTail
    let deadline = transitionDeadlineElapsed
    let run = Task { @MainActor [weak self] () -> Value in
      await previous?.value
      guard let self else { return fallback }
      return await self.runTransition(within: deadline, ifTimedOut: fallback, body)
    }
    transitionTail = Task { _ = await run.value }
    return run
  }

  private func runTransition<Value: Sendable>(within deadline: @escaping @Sendable () async -> Void, ifTimedOut fallback: Value, _ body: @escaping @MainActor () async -> Value) async -> Value {
    transitioning = true
    let lease = SyncLease()
    let willRun = transitionWillRun
    let work = Task { @MainActor [weak self] in
      let value = await SyncLease.$current.withValue(lease) { () async -> Value? in
        await willRun?()
        guard lease.isOwned else { return nil }
        return await body()
      }
      self?.transitionBodyEnded?()
      return value ?? fallback
    }
    let finished = await DeadlineRace.value(of: work, until: deadline)
    if finished == nil {
      lease.revoke()
      work.cancel()
      engineGeneration += 1
      fenceTimedOutTransition()
    }
    transitioning = false
    transitionsRun += 1
    if cycleOwed {
      cycleOwed = false
      Task { await self.runCycle() }
    }
    return finished ?? fallback
  }

  func transitionsSettled() async {
    while let tail = transitionTail {
      await tail.value
      if transitionTail == tail { return }
    }
  }

  private func recover(_ owed: Recovery) {
    enqueue(ifTimedOut: ()) { [weak self] in
      switch owed {
      case .startOver(let broken): await self?.startOver(broken)
      case .reset(let engine, let serial): await self?.resetFromElsewhere(engine, serial: serial)
      }
    }
  }

  private func quiesceCycles() async {
    debounce?.cancel()
    debounce = nil
    guard running else { return }
    engine?.cancelCoordination()
    await untilIdle()
  }

  private func adopt(_ engine: SyncEngine) {
    let generation = engineGeneration
    Task {
      let cached = await engine.cachedSnapshot()
      guard unchanged(since: generation) else { return }
      switch cached {
      case .read(let saved):
        if snapshot == .empty { takeSnapshot(saved, from: engine, readFromFolder: false) }
        spacesKnownGeneration = engineGeneration
      case .missing:
        spacesKnownGeneration = engineGeneration
      case .unreadable:
        break
      }
      await runCycle()
    }
  }

  private func openEngine() -> SyncEngine? {
    meta = files.loadMeta()
    folderName = meta.folder?.name
    if meta.retiringDeviceId != nil, retiring == nil { queueRetirement() }
    if meta.outOfSync {
      set(\.isEnabled, false)
      set(\.phase, .reset)
      return nil
    }
    guard meta.enabled, let deviceId = meta.deviceId, let location = meta.folder else {
      set(\.isEnabled, false)
      set(\.phase, .off)
      return nil
    }
    set(\.isEnabled, true)
    guard let entropy = keyStore.load(account: deviceId), entropy.count == 32 else {
      set(\.phase, .locked)
      return nil
    }
    guard case .resolved(let grant, let refreshed) = SyncFolderAccess.resolve(location) else {
      set(\.phase, .needsFolderAccess)
      return nil
    }
    if let refreshed {
      meta.folder = refreshed
      saveMeta()
    }
    return makeEngine(deviceId: deviceId, entropy: entropy, grant: grant)
  }

  public func check(phrase: String) -> PhraseCheck {
    Self.check(phrase: phrase)
  }

  nonisolated public static func check(phrase: String) -> PhraseCheck {
    let count = RecoveryPhrase.tokens(in: phrase).count
    let tooLong = count > Self.wordCount
    var problem: String?
    var valid = false
    if count == Self.wordCount {
      do {
        _ = try RecoveryPhrase.entropy(from: phrase)
        valid = true
      } catch let failure as RecoveryPhrase.Problem {
        problem = Self.message(for: failure)
      } catch {
        problem = Self.message(for: .checksum)
      }
    }
    return PhraseCheck(wordCount: count, counterText: tooLong ? "too many words" : "\(count)/\(Self.wordCount) words", isTooLong: tooLong, problem: problem, isValid: valid)
  }

  public func connect(phrase: String, folder: URL) async -> ConnectResult {
    guard !isDemo else { return .connected }
    return await enqueue(ifTimedOut: .busy) { [weak self] in await self?.connectNow(phrase: phrase, folder: folder) ?? .busy }.value
  }

  private func connectNow(phrase: String, folder: URL) async -> ConnectResult {
    guard !stopping else { return .busy }
    started = true
    if !backgrounded { foreground = true }
    let entropy: Data
    do {
      entropy = try RecoveryPhrase.entropy(from: phrase)
    } catch let failure as RecoveryPhrase.Problem {
      return .invalidPhrase(Self.message(for: failure))
    } catch {
      return .invalidPhrase(Self.message(for: .checksum))
    }
    let generation = engineGeneration
    guard let prepared = await checkFolder(folder, entropy: entropy) else { return .folderUnavailable }
    guard unchanged(since: generation) else { return .busy }
    switch prepared.check {
    case .matches: break
    case .mismatch: return .mismatch
    case .noSyncData: return .noSyncData
    case .unavailable: return .folderUnavailable
    }
    _ = await dropLoginsConnection()
    defer { settleIfStillOwned() }
    await quiesceCycles()
    guard unchanged(since: generation) else { return .busy }
    let abandoned = await finishPendingRetire(giveUp: true, generation: generation)
    guard unchanged(since: generation) else { return .busy }
    if let old = engine {
      await old.retire()
      if engine === old { engine = nil }
      await afterEngineRetired?()
      guard stillOwned else { return .busy }
    }
    let reuse = phase == .locked ? meta.deviceId.flatMap { id in Self.opensState(files, entropy: entropy) ? id : nil } : nil
    let deviceId = reuse ?? SyncKeys.newFileId()
    guard keyStore.save(entropy, account: deviceId) else { return .keychainFailed }
    if reuse == nil {
      let previous = meta.deviceId
      do {
        try SyncEngine.prepareFresh(directory: files.directory, deviceId: deviceId, ghosts: [abandoned, previous].compactMap(\.self))
      } catch {
        keyStore.delete(account: deviceId)
        return .keychainFailed
      }
      if let previous { keyStore.delete(account: previous) }
      meta.setupAt = now()
      meta.lastSyncedAt = nil
      meta.visitsSyncedThrough = nil
      meta.chainSeen = false
      lastSynced = nil
    }
    clearSnapshot()
    meta.deviceId = deviceId
    meta.folder = prepared.location
    meta.enabled = true
    meta.outOfSync = false
    saveMeta()
    Self.active = self
    folderName = prepared.location.name
    missingSince = nil
    guard let engine = makeEngine(deviceId: deviceId, entropy: entropy, grant: prepared.grant) else { return .connected }
    set(\.isEnabled, true)
    set(\.phase, .starting)
    visitsDue = true
    if foreground { startForegroundLoop() }
    if reuse != nil {
      adopt(engine)
    } else {
      Task { await runCycle() }
    }
    return .connected
  }

  @discardableResult
  public func changeFolder(_ folder: URL) async -> ConnectResult {
    guard !isDemo else { return .connected }
    return await enqueue(ifTimedOut: .busy) { [weak self] in await self?.changeFolderNow(folder) ?? .busy }.value
  }

  private func changeFolderNow(_ folder: URL) async -> ConnectResult {
    guard !stopping else { return .busy }
    guard meta.enabled, let deviceId = meta.deviceId, let entropy = keyStore.load(account: deviceId), entropy.count == 32 else { return .keychainFailed }
    let generation = engineGeneration
    guard let prepared = await checkFolder(folder, entropy: entropy) else { return .folderUnavailable }
    guard unchanged(since: generation) else { return .busy }
    switch prepared.check {
    case .matches: break
    case .mismatch: return .mismatch
    case .noSyncData: return .noSyncData
    case .unavailable: return .folderUnavailable
    }
    _ = await dropLoginsConnection()
    defer { settleIfStillOwned() }
    await quiesceCycles()
    guard unchanged(since: generation) else { return .busy }
    clearSnapshot()
    var waiting = meta
    waiting.loginsAwaitFolderRead = true
    do {
      try files.saveMeta(waiting)
      meta = waiting
    } catch {
      return .folderUnavailable
    }
    let selected: SyncEngine
    let opened: Bool
    if let engine {
      do {
        try await engine.changeFolder(prepared.grant)
      } catch {
        return .folderUnavailable
      }
      guard unchanged(since: generation) else { return .busy }
      selected = engine
      opened = false
    } else {
      guard let engine = makeEngine(deviceId: deviceId, entropy: entropy, grant: prepared.grant) else { return .folderUnavailable }
      selected = engine
      opened = true
    }
    var changed = meta
    changed.folder = prepared.location
    changed.chainSeen = false
    do {
      try files.saveMeta(changed)
      meta = changed
    } catch {
      selected.disown()
      if engine === selected { engine = nil }
      set(\.phase, .stalled(Self.stalledMessage))
      return .folderUnavailable
    }
    folderName = prepared.location.name
    missingSince = nil
    set(\.phase, .starting)
    if opened { adopt(selected) } else { Task { await runCycle() } }
    return .connected
  }

  public func acknowledgeReset() async {
    guard !isDemo else { return }
    await enqueue(ifTimedOut: ()) { [weak self] in await self?.acknowledgeResetNow() }.value
  }

  private func acknowledgeResetNow() async {
    guard phase == .reset else { return }
    _ = await dropLoginsConnection()
    defer { settleIfStillOwned() }
    guard stillOwned, phase == .reset else { return }
    if let deviceId = meta.deviceId { keyStore.delete(account: deviceId) }
    meta.deviceId = nil
    meta.enabled = false
    meta.outOfSync = false
    meta.lastSyncedAt = nil
    meta.visitsSyncedThrough = nil
    saveMeta()
    lastSynced = nil
    set(\.isEnabled, false)
    set(\.phase, .off)
  }

  public func syncNow() async {
    for _ in 0..<3 {
      await transitionsSettled()
      let before = transitionsRun
      if running {
        again = true
        await withCheckedContinuation { idle.append($0) }
      } else {
        await runCycle()
      }
      await transitionsSettled()
      guard transitionsRun != before else { return }
    }
  }

  public func localDidChange() {
    guard isEnabled, !isDemo else { return }
    localDirty = true
    visitsDue = true
    visitGeneration += 1
    debounce?.cancel()
    debounce = nil
    if backgrounded {
      guard let engine else { return }
      #if canImport(UIKit)
      let assertion = BackgroundAssertion()
      assertion.begin {
        engine.cancelCoordination()
      }
      Task {
        await syncNow()
        assertion.end()
      }
      #else
      Task { await syncNow() }
      #endif
      return
    }
    debounce = Task { [weak self] in
      await SyncLease.$current.withValue(nil) {
        try? await Task.sleep(for: Self.afterEdit)
        guard !Task.isCancelled else { return }
        await self?.runCycle()
      }
    }
  }

  public func appBecameActive() {
    guard !isDemo else { return }
    foreground = true
    backgrounded = false
    guard !stopping else { return }
    if meta.retiringDeviceId != nil, retiring == nil { queueRetirement() }
    if phase == .locked || (meta.enabled && !meta.outOfSync && engine == nil && phase != .needsFolderAccess) { start() }
    guard isEnabled, engine != nil else { return }
    startForegroundLoop()
    Task { await runCycle() }
  }

  public func appWillResignActive() {
    guard !isDemo else { return }
    foreground = false
    backgrounded = true
    missingSince = nil
    foregroundLoop?.cancel()
    foregroundLoop = nil
    meta.lastSyncedAt = lastSynced
    saveMeta()
    guard isEnabled, let engine else { return }
    scheduleBackgroundRefresh()
    guard running || localDirty || debounce != nil else { return }
    let flush = localDirty || debounce != nil
    debounce?.cancel()
    debounce = nil
    #if canImport(UIKit)
    let assertion = BackgroundAssertion()
    assertion.begin {
      engine.cancelCoordination()
    }
    Task {
      if flush { await syncNow() } else { await untilIdle() }
      assertion.end()
    }
    #else
    Task { if flush { await syncNow() } }
    #endif
  }

  public func close() async {
    await enqueue(ifTimedOut: ()) { [weak self] in await self?.closeNow() }.value
  }

  private func closeNow() async {
    foregroundLoop?.cancel()
    foregroundLoop = nil
    debounce?.cancel()
    debounce = nil
    meta.lastSyncedAt = lastSynced
    saveMeta()
    guard let engine else { return }
    self.engine = nil
    await engine.retire()
  }

  var engineIdentity: ObjectIdentifier? { engine.map(ObjectIdentifier.init) }

  func untilIdle() async {
    guard running else { return }
    await withCheckedContinuation { idle.append($0) }
  }

  @discardableResult
  public func stopSyncing() async -> Bool {
    guard !isDemo else { return false }
    return await enqueue(ifTimedOut: false) { [weak self] in await self?.stopSyncingNow() ?? false }.value
  }

  private func stopSyncingNow() async -> Bool {
    guard !stopping else { return false }
    stopping = true
    engineGeneration += 1
    defer { stopping = false }
    let deviceId = meta.deviceId
    let loginsRevoked = await dropLoginsConnection()
    await quiesceCycles()
    guard stillOwned else { return loginsRevoked }
    let ownsRetirement = meta.retiringDeviceId == nil && deviceId != nil
    meta.enabled = false
    if ownsRetirement { meta.retiringDeviceId = deviceId }
    saveMeta()
    await afterLoginsRevoked?()
    guard stillOwned else { return loginsRevoked }
    foregroundLoop?.cancel()
    foregroundLoop = nil
    debounce?.cancel()
    debounce = nil
    set(\.isEnabled, false)
    let local = LocalBrowsing(deviceName: meta.deviceName, tabs: nil, visits: nil)
    var landed = false
    if let engine {
      self.engine = nil
      if case .locked = phase {
        await engine.forget()
        landed = true
      } else {
        do {
          landed = try await engine.stop(local)
        } catch SyncError.stateUnreadable {
          await engine.forget()
          if let deviceId { await retireAsGhost(deviceId) }
          landed = true
        } catch {
          await engine.retire()
        }
      }
    } else if deviceId == nil || keyStore.load(account: deviceId!) == nil {
      files.removeSyncData()
      landed = true
    }
    guard stillOwned, meta.deviceId == deviceId else { return loginsRevoked }
    if landed {
      if let deviceId { keyStore.delete(account: deviceId) }
      if ownsRetirement { meta.retiringDeviceId = nil }
    } else {
      meta.retiringDeviceId = deviceId
    }
    meta.enabled = false
    meta.deviceId = nil
    meta.lastSyncedAt = nil
    meta.outOfSync = false
    meta.visitsSyncedThrough = nil
    saveMeta()
    clearSnapshot()
    lastSynced = nil
    missingSince = nil
    set(\.pendingDownloads, 0)
    set(\.isEnabled, false)
    set(\.phase, .off)
    return loginsRevoked
  }

  @discardableResult
  public func send(url: URL, title: String, to device: SyncedDevice, profileSyncId: String? = nil, key: UUID = UUID()) async -> Bool {
    guard !isDemo else { return true }
    guard let engine, let profile = profileSyncId ?? selectedProfile?.syncId,
          devicesThatReceiveTabs(in: profile).contains(where: { $0.id == device.id })
    else { return false }
    do {
      try await engine.send(url: url.absoluteString, title: title, to: device.id, profileSyncId: profile, key: key)
    } catch {
      return false
    }
    Task { await runCycle() }
    return true
  }

  public func sendState(key: UUID) async -> String? {
    guard !isDemo else { return "published" }
    guard let engine else { return nil }
    return try? await engine.sendState(key: key)
  }

  @discardableResult
  public func addBookmark(url: URL, title: String, profileSyncId: String? = nil) async -> PinOutcome {
    let page = url.absoluteString
    guard !isDemo else {
      pinnedThisSession.insert(PinnedPage(profile: profileSyncId ?? selectedProfile?.syncId ?? "", url: page))
      return .pinned
    }
    guard let engine, let profile = profileSyncId ?? selectedProfile?.syncId else { return .failed }
    let added: Bool
    do {
      added = try await engine.addBookmark(url: page, title: title, profileSyncId: profile)
    } catch {
      return .failed
    }
    guard added else { return .alreadyPinned }
    pinnedThisSession.insert(PinnedPage(profile: profile, url: page))
    Task { await runCycle() }
    return .pinned
  }

  public struct LoginSeal: Sendable, Equatable {
    public let sealed: String
    let engine: ObjectIdentifier
    let connection: LoginsConnection
  }

  public func loginsOwner(ofProfile syncId: String) -> String? {
    snapshot.profiles.first { $0.syncId == syncId }.map { $0.loginsOwner ?? $0.syncId }
  }

  public func sealLogin(_ password: String, origin: String, username: String) async -> LoginSeal? {
    guard !isDemo, let engine, loginsConnection.id != nil else { return nil }
    let connection = loginsConnection
    guard let sealed = try? await engine.sealPassword(password, origin: origin, username: username),
          self.engine === engine, loginsConnection == connection
    else { return nil }
    return LoginSeal(sealed: sealed, engine: ObjectIdentifier(engine), connection: connection)
  }

  nonisolated public static let loginPublishWait: Duration = .seconds(30)

  public func saveLogin(_ seal: LoginSeal, owner: String, origin: String, username: String, profileSyncId: String,
                        within deadline: @escaping @Sendable () async -> Void = { try? await Task.sleep(for: SyncService.loginPublishWait) }) async -> Bool {
    guard !isDemo, let engine, ObjectIdentifier(engine) == seal.engine, loginsConnection == seal.connection else { return false }
    do {
      try await engine.saveLogin(owner: owner, origin: origin, username: username, sealed: seal.sealed, profileSyncId: profileSyncId)
    } catch {
      return false
    }
    let cycle = Task { @MainActor [weak self] in await self?.nextCompletedCycle() }
    guard await DeadlineRace.value(of: cycle, until: deadline) != nil, self.engine === engine, loginsConnection == seal.connection, loginsContent != nil else { return false }
    return Self.viewHolds(snapshot, owner: owner, origin: origin, username: username, sealed: seal.sealed)
  }

  nonisolated public static func viewHolds(_ view: SyncSnapshot, owner: String, origin: String, username: String, sealed: String) -> Bool {
    view.logins?.contains { entry in
      entry.owner.utf8.elementsEqual(owner.utf8) && entry.logins.contains {
        $0.origin.utf8.elementsEqual(origin.utf8) && $0.username.utf8.elementsEqual(username.utf8) && $0.sealed.utf8.elementsEqual(sealed.utf8)
      }
    } == true
  }

  private func nextCompletedCycle() async {
    if running {
      again = true
      await withCheckedContinuation { idle.append($0) }
    } else {
      await runCycle()
    }
  }

  public static func registerBackgroundRefresh() {
    #if os(iOS)
    BGTaskScheduler.shared.register(forTaskWithIdentifier: backgroundTaskIdentifier, using: .main) { task in
      MainActor.assumeIsolated {
        guard let task = task as? BGAppRefreshTask else {
          task.setTaskCompleted(success: false)
          return
        }
        let completion = BackgroundCompletion(task)
        let work = Task { @MainActor in await SyncService.active?.backgroundCycle() ?? true }
        task.expirationHandler = {
          Task { @MainActor in
            SyncService.active?.cancelCoordination()
            work.cancel()
            completion.finish(success: false)
          }
        }
        Task { @MainActor in
          let success = await work.value
          SyncService.active?.scheduleBackgroundRefresh()
          completion.finish(success: success)
        }
      }
    }
    #endif
  }

  public func scheduleBackgroundRefresh() {
    #if os(iOS)
    guard isEnabled || meta.retiringDeviceId != nil, !isDemo else { return }
    let request = BGAppRefreshTaskRequest(identifier: Self.backgroundTaskIdentifier)
    request.earliestBeginDate = now().addingTimeInterval(15 * 60)
    try? BGTaskScheduler.shared.submit(request)
    #endif
  }

  func cancelCoordination() {
    engine?.cancelCoordination()
  }

  func backgroundCycle() async -> Bool {
    if engine == nil { start() }
    await transitionsSettled()
    guard isEnabled, engine != nil, !Task.isCancelled else { return true }
    await runCycle()
    return phase == .updated
  }

  private func makeEngine(deviceId: String, entropy: Data, grant: SyncFolderGrant) -> SyncEngine? {
    do {
      let engine = try SyncEngine(directory: files.directory, deviceId: deviceId, entropy: entropy, folder: grant, chainSeen: meta.chainSeen, coordinationTimeout: coordinationTimeout, coordinationSchedule: coordinationSchedule, now: now)
      self.engine = engine
      return engine
    } catch {
      set(\.phase, .stalled(Self.stalledMessage))
      return nil
    }
  }

  private func startForegroundLoop() {
    guard foregroundLoop == nil else { return }
    foregroundLoop = Task { [weak self] in
      await SyncLease.$current.withValue(nil) {
        while !Task.isCancelled {
          try? await Task.sleep(for: Self.cycleInterval)
          guard !Task.isCancelled, let self else { return }
          await self.runCycle()
        }
      }
    }
  }

  private func runCycle() async {
    guard engine != nil, isEnabled, !isDemo else { return }
    if transitioning {
      cycleOwed = true
      return
    }
    if running {
      again = true
      return
    }
    running = true
    defer {
      running = false
      if let owed = recoveryOwed {
        recoveryOwed = nil
        recover(owed)
      }
      let waiting = idle
      idle = []
      for continuation in waiting { continuation.resume() }
    }
    repeat {
      again = false
      guard let engine, isEnabled else { break }
      debounce?.cancel()
      debounce = nil
      let fetchedAt = now()
      let generation = visitGeneration
      let folderGeneration = loginsConnection.serial
      let local: LocalBrowsing
      do {
        local = try gatherLocal(at: fetchedAt)
      } catch is LocalBrowsingNotReady {
        set(\.phase, .stalled(Self.localNotReadyMessage))
        break
      } catch {
        set(\.phase, .stalled(Self.localDataMessage))
        break
      }
      let dirty = localDirty
      localDirty = false
      let slow = Task { [weak self] in
        try? await Task.sleep(for: .seconds(1))
        guard !Task.isCancelled, let self, self.currentCycle(engine, serial: folderGeneration), self.phase == .updated else { return }
        self.set(\.phase, .updating)
      }
      do {
        cycleStarted?()
        let outcome = try await engine.cycle(local)
        await cycleReturned?()
        guard currentCycle(engine, serial: folderGeneration) else {
          if self.engine === engine {
            snapshotConnection = nil
            await engine.forgetView()
            if self.engine === engine { again = true }
          }
          slow.cancel()
          continue
        }
        if local.visits != nil, outcome.status == .ok {
          if generation == visitGeneration { visitsDue = false }
          if !(outcome.snapshot ?? snapshot).profiles.isEmpty {
            meta.visitsSyncedThrough = fetchedAt
            saveMeta()
          }
        }
        if outcome.status == .ok, source != nil {
          dueVisits = outcome.visitsDue
          if !dueVisits.isEmpty, dueVisits != local.fetchedDue { again = true }
        }
        await apply(outcome, engine: engine, folderGeneration: folderGeneration)
      } catch SyncError.retired {
        localDirty = localDirty || dirty
      } catch SyncError.stateUnreadable {
        localDirty = localDirty || dirty
        await cycleReturned?()
        guard currentCycle(engine, serial: folderGeneration) else { slow.cancel(); continue }
        recoveryOwed = .startOver(engine)
        slow.cancel()
        break
      } catch SyncError.couldNotSave {
        guard currentCycle(engine, serial: folderGeneration) else { slow.cancel(); continue }
        localDirty = localDirty || dirty
        snapshotConnection = nil
        set(\.phase, .stalled(Self.stalledMessage))
      } catch SyncError.stateUnavailable {
        guard currentCycle(engine, serial: folderGeneration) else { slow.cancel(); continue }
        localDirty = localDirty || dirty
        set(\.phase, .stalled(Self.unavailableMessage))
      } catch is CancellationError {
        localDirty = localDirty || dirty
      } catch {
        guard currentCycle(engine, serial: folderGeneration) else { slow.cancel(); continue }
        localDirty = localDirty || dirty
        set(\.phase, .stalled(Self.stalledMessage))
      }
      slow.cancel()
    } while again && isEnabled && !transitioning
    if again, transitioning { cycleOwed = true }
  }

  private func currentCycle(_ engine: SyncEngine, serial: Int) -> Bool {
    self.engine === engine && engine.lease.isOwned && serial == loginsConnection.serial && isEnabled
  }

  private func apply(_ outcome: CycleOutcome, engine: SyncEngine, folderGeneration: Int) async {
    guard currentCycle(engine, serial: folderGeneration) else { return }
    if outcome.chainSeen, !meta.chainSeen {
      meta.chainSeen = true
      saveMeta()
    }
    switch outcome.status {
    case .unavailable:
      missingSince = nil
      set(\.phase, .offline)
    case .missing:
      guard foreground else {
        missingSince = nil
        set(\.phase, .offline)
        return
      }
      let seen = now()
      guard let since = missingSince, seen.timeIntervalSince(since) >= Self.resetConfirmation else {
        if missingSince == nil { missingSince = seen }
        set(\.phase, .offline)
        return
      }
      recoveryOwed = .reset(engine, serial: folderGeneration)
    case .ok:
      missingSince = nil
      takeSnapshot(outcome.snapshot, from: engine, readFromFolder: true)
      spacesKnownGeneration = engineGeneration
      set(\.pendingDownloads, outcome.pending)
      set(\.phase, .updated)
      lastSynced = now()
      if !outcome.historyRemoved.isEmpty, let source {
        do {
          for removal in outcome.historyRemoved {
            try source.removeVisits(urls: removal.urls, profileSyncId: removal.profileSyncId)
            if removal.includesUnassigned { try source.removeVisits(urls: removal.urls, profileSyncId: nil) }
          }
          try? await engine.acknowledgeRemovals(outcome.historyRemoved)
        } catch {
          guard currentCycle(engine, serial: folderGeneration) else { return }
          set(\.phase, .stalled(Self.localWriteMessage))
        }
      }
      guard currentCycle(engine, serial: folderGeneration) else { return }
      if !outcome.received.isEmpty, let source {
        if source.receive(outcome.received) {
          try? await engine.acknowledge(outcome.received)
        } else {
          set(\.phase, .stalled(Self.localWriteMessage))
        }
      }
    }
  }

  private func startOver(_ broken: SyncEngine) async {
    let generation = engineGeneration
    guard !stopping, self.engine === broken else { return }
    guard self.engine === broken, let oldId = meta.deviceId, let entropy = keyStore.load(account: oldId), entropy.count == 32,
          let location = meta.folder, case .resolved(let grant, _) = SyncFolderAccess.resolve(location)
    else {
      set(\.phase, .stalled(Self.stalledMessage))
      return
    }
    _ = await dropLoginsConnection()
    defer { settleIfStillOwned() }
    await quiesceCycles()
    guard unchanged(since: generation), self.engine === broken, meta.deviceId == oldId else { return }
    let deviceId = SyncKeys.newFileId()
    guard keyStore.save(entropy, account: deviceId) else {
      set(\.phase, .stalled(Self.stalledMessage))
      return
    }
    do {
      try SyncEngine.prepareFresh(directory: files.directory, deviceId: deviceId, ghosts: [oldId])
      meta.deviceId = deviceId
      meta.visitsSyncedThrough = nil
      try files.saveMeta(meta)
    } catch {
      meta.deviceId = oldId
      keyStore.delete(account: deviceId)
      set(\.phase, .stalled(Self.stalledMessage))
      return
    }
    await broken.retire()
    if engine === broken { engine = nil }
    await afterEngineRetired?()
    guard stillOwned, isEnabled else { return }
    keyStore.delete(account: oldId)
    clearSnapshot()
    visitsDue = true
    guard makeEngine(deviceId: deviceId, entropy: entropy, grant: grant) != nil else { return }
    cycleOwed = true
  }

  private func resetFromElsewhere(_ engine: SyncEngine, serial: Int) async {
    let generation = engineGeneration
    guard !stopping, loginsConnection.serial == serial else { return }
    _ = await dropLoginsConnection()
    defer { settleIfStillOwned() }
    await quiesceCycles()
    guard unchanged(since: generation), self.engine === engine else { return }
    meta.outOfSync = true
    saveMeta()
    await engine.setAside("reset")
    if self.engine === engine { self.engine = nil }
    await afterEngineSetAside?()
    guard stillOwned else { return }
    foregroundLoop?.cancel()
    foregroundLoop = nil
    missingSince = nil
    clearSnapshot()
    set(\.isEnabled, false)
    set(\.phase, .reset)
  }

  private func queueRetirement() {
    retiring = enqueue(ifTimedOut: ()) { [weak self] in await self?.retirePending() }
  }

  private func retirePending() async {
    defer { retiring = nil }
    await finishPendingRetire(giveUp: false)
  }

  private func retireAsGhost(_ oldId: String) async {
    guard let entropy = keyStore.load(account: oldId), entropy.count == 32, let location = meta.folder,
          case .resolved(let grant, _) = SyncFolderAccess.resolve(location)
    else { return }
    let temporary = SyncKeys.newFileId()
    guard (try? SyncEngine.prepareFresh(directory: files.directory, deviceId: temporary, ghosts: [oldId])) != nil,
          let engine = try? SyncEngine(directory: files.directory, deviceId: temporary, entropy: entropy, folder: grant, coordinationTimeout: coordinationTimeout, coordinationSchedule: coordinationSchedule, lease: SyncLease.current, now: now)
    else { return }
    let local = LocalBrowsing(deviceName: meta.deviceName, tabs: nil, visits: nil)
    for _ in 0..<2 {
      guard (try? await engine.cycle(local, retiring: true))?.status == .ok, stillOwned else { break }
    }
    await engine.forget()
  }

  @discardableResult
  private func finishPendingRetire(giveUp: Bool, generation: Int? = nil) async -> String? {
    guard let deviceId = meta.retiringDeviceId else { return nil }
    var landed = false
    if let entropy = keyStore.load(account: deviceId), entropy.count == 32, let location = meta.folder,
       case .resolved(let grant, _) = SyncFolderAccess.resolve(location) {
      if let engine = try? SyncEngine(directory: files.directory, deviceId: deviceId, entropy: entropy, folder: grant, coordinationTimeout: coordinationTimeout, coordinationSchedule: coordinationSchedule, lease: SyncLease.current, now: now) {
        do {
          landed = try await engine.stop(LocalBrowsing(deviceName: meta.deviceName, tabs: nil, visits: nil))
        } catch SyncError.stateUnreadable {
          await retirementWillForget?()
          guard stillOwned, generation.map(unchanged(since:)) ?? true else {
            await engine.retire()
            return nil
          }
          await engine.forget()
          await retireAsGhost(deviceId)
          landed = true
        } catch {
          await engine.retire()
        }
      }
    } else {
      landed = keyStore.load(account: deviceId) == nil
    }
    guard stillOwned, landed || giveUp, meta.retiringDeviceId == deviceId, generation.map(unchanged(since:)) ?? true else { return nil }
    keyStore.delete(account: deviceId)
    files.removeSyncData()
    meta.retiringDeviceId = nil
    saveMeta()
    return landed ? nil : deviceId
  }

  private func gatherLocal(at time: Date) throws -> LocalBrowsing {
    guard let source else { return LocalBrowsing(deviceName: meta.deviceName, tabs: nil, visits: nil) }
    try source.beginRead()
    defer { source.endRead() }
    var visits: [LocalVisitRecord]?
    if visitsDue {
      let window = time.addingTimeInterval(-Self.historyWindow)
      let since = meta.visitsSyncedThrough.map { max(window, $0.addingTimeInterval(-Self.visitOverlap)) } ?? window
      visits = try source.syncedVisits(since: since)
    }
    let due = dueVisits
    if !due.isEmpty { visits = (visits ?? []) + (try source.syncedVisits(urls: due)) }
    return LocalBrowsing(deviceName: meta.deviceName, tabs: try source.syncedTabs(), visits: visits, fetchedDue: due)
  }

  private func saveMeta() {
    guard !isDemo else { return }
    try? files.saveMeta(meta)
  }

  private func set<Value: Equatable>(_ keyPath: ReferenceWritableKeyPath<SyncService, Value>, _ value: Value) {
    if self[keyPath: keyPath] != value { self[keyPath: keyPath] = value }
  }

  private var waitingText: String {
    guard pendingDownloads > 0 else { return "" }
    return " · " + Self.waitingForDownloads(pendingDownloads)
  }

  static func waitingForDownloads(_ count: Int) -> String {
    String(AttributedString(localized: "Waiting for ^[\(count) file](inflect: true) to download").characters)
  }

  static func same(_ a: SyncSnapshot, _ b: SyncSnapshot) -> Bool {
    var a = a
    a.syncedAt = b.syncedAt
    return a == b
  }

  nonisolated static func message(for problem: RecoveryPhrase.Problem) -> String {
    switch problem {
    case .wordCount: "Recovery phrase must be exactly 24 words."
    case .unknownWord(let word): "“\(word)” is not a valid recovery phrase word."
    case .checksum: "This recovery phrase is not valid. Please check for typos."
    }
  }

  static let stalledMessage = "Ardia couldn’t read or write the sync folder. It will try again."
  static let unavailableMessage = "Ardia can’t read its sync data right now. It will try again."
  static let localNotReadyMessage = "Ardia is still moving your tabs and history. Sync starts when it’s done."
  static let localDataMessage = "Ardia couldn’t read this phone’s tabs and history. It will try again."
  static let localWriteMessage = "Ardia couldn’t save what your other devices sent. It will try again."

  private static let relative: RelativeDateTimeFormatter = {
    let formatter = RelativeDateTimeFormatter()
    formatter.unitsStyle = .full
    return formatter
  }()

  private struct Prepared: Sendable {
    var grant: SyncFolderGrant
    var location: SyncFolderLocation
    var check: FolderCheck
  }

  private func checkFolder(_ folder: URL, entropy: Data) async -> Prepared? {
    if let holdFolderCheck { await holdFolderCheck() }
    if labFolderCheckDelay > .zero { try? await Task.sleep(for: labFolderCheckDelay) }
    return await Self.prepare(folder: folder, entropy: entropy)
  }

  private static let folderChecks = DispatchQueue(label: "com.ardia.browser.ios.sync.folder-check", qos: .userInitiated)

  private static func prepare(folder: URL, entropy: Data) async -> Prepared? {
    await withCheckedContinuation { continuation in
      folderChecks.async {
        guard let (grant, location) = try? SyncFolderAccess.grant(picked: folder) else { return continuation.resume(returning: nil) }
        continuation.resume(returning: Prepared(grant: grant, location: location, check: SyncEngine.check(entropy: entropy, folder: grant.folder)))
      }
    }
  }

  private static func opensState(_ files: SyncFiles, entropy: Data) -> Bool {
    files.readSealed(files.stateURL, keys: SyncKeys(entropy: entropy), fileId: SyncFiles.stateFile) != nil
  }
}

#if canImport(UIKit)
@MainActor
private final class BackgroundAssertion {
  private var identifier = UIBackgroundTaskIdentifier.invalid

  func begin(onExpiry: @escaping @MainActor () -> Void) {
    identifier = UIApplication.shared.beginBackgroundTask(withName: "Sync") { [weak self] in
      MainActor.assumeIsolated {
        onExpiry()
        self?.end()
      }
    }
  }

  func end() {
    guard identifier != .invalid else { return }
    UIApplication.shared.endBackgroundTask(identifier)
    identifier = .invalid
  }
}
#endif

#if os(iOS)
@MainActor
private final class BackgroundCompletion {
  private var task: BGTask?

  init(_ task: BGTask) {
    self.task = task
  }

  func finish(success: Bool) {
    task?.setTaskCompleted(success: success)
    task = nil
  }
}
#endif

private struct DemoKeyStore: SyncKeyStore {
  func load(account: String) -> Data? { nil }
  func save(_ secret: Data, account: String) -> Bool { true }
  func delete(account: String) {}
}

private struct PinnedPage: Hashable {
  var profile: String
  var url: String
}
