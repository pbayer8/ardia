import ArdiaShared
@preconcurrency import ArdiaSyncCore
import Foundation
import Synchronization

public struct LocalBrowsing: Sendable {
  public var deviceName: String
  public var tabs: [LocalTabRecord]?
  public var visits: [LocalVisitRecord]?
  public var fetchedDue: Set<String>

  public init(deviceName: String, tabs: [LocalTabRecord]?, visits: [LocalVisitRecord]?, fetchedDue: Set<String> = []) {
    self.deviceName = deviceName
    self.tabs = tabs
    self.visits = visits
    self.fetchedDue = fetchedDue
  }
}

public struct HistoryRemoval: Equatable, Sendable {
  public var profileSyncId: String?
  public var urls: Set<String>
  public var includesUnassigned = false
}

public struct CycleOutcome: Sendable {
  public enum Status: String, Sendable {
    case ok
    case missing
    case unavailable
  }

  public var status: Status
  public var snapshot: SyncSnapshot?
  public var received: [ReceivedTab]
  public var historyRemoved: [HistoryRemoval]
  public var visitsDue: Set<String> = []
  public var pending: Int
  public var published: Int
  public var changed: Int
  public var chainSeen = false

  static let offline = CycleOutcome(status: .unavailable, snapshot: nil, received: [], historyRemoved: [], pending: 0, published: 0, changed: 0)
}

public enum FolderCheck: Equatable, Sendable {
  case matches
  case mismatch
  case noSyncData
  case unavailable
}

public actor SyncEngine {
  private let queue = DispatchSerialQueue(label: "com.ardia.browser.ios.sync", qos: .utility)
  public nonisolated var unownedExecutor: UnownedSerialExecutor { queue.asUnownedSerialExecutor() }

  public let deviceId: String
  public nonisolated let lease: SyncLease
  private let token: UUID
  private var loadedScript: ScriptEngine?
  private let host: SyncHost
  private let now: @Sendable () -> Date
  private let coordination: SyncCoordination
  private var loaded = false
  private var retired = false

  private static let live = Mutex<[String: UUID]>([:])

  public init(
    directory: URL,
    deviceId: String,
    entropy: Data,
    folder: SyncFolderGrant,
    chainSeen: Bool = false,
    coordinationTimeout: TimeInterval = SyncFolderAccess.defaultTimeout,
    coordinationSchedule: SyncCoordination.Schedule? = nil,
    lease: SyncLease? = nil,
    now: @escaping @Sendable () -> Date = Date.init
  ) throws {
    let token = UUID()
    let lease = lease ?? SyncLease()
    guard Self.live.withLock({ live in
      guard live[deviceId] == nil else { return false }
      live[deviceId] = token
      return true
    }) else { throw SyncError.engineAlreadyRunning }
    let keys = SyncKeys(entropy: entropy)
    let coordination = SyncCoordination(timeout: coordinationTimeout, schedule: coordinationSchedule ?? SyncCoordination.afterDelay)
    let host = SyncHost(device: deviceId, files: SyncFiles(directory: directory, lease: lease), keys: keys, grant: folder, coordination: coordination)
    host.chainSeen = chainSeen
    self.host = host
    self.coordination = coordination
    self.deviceId = deviceId
    self.lease = lease
    self.token = token
    self.now = now
  }

  public nonisolated func disown() {
    lease.revoke()
    coordination.cancelAll()
    Self.release(deviceId, token)
  }

  public static func prepareFresh(directory: URL, deviceId: String, ghosts: [String]) throws {
    try SyncFiles(directory: directory).writeFresh(.init(device: deviceId, ghosts: ghosts.filter { $0 != deviceId }))
  }

  deinit {
    Self.release(deviceId, token)
  }

  private static func release(_ deviceId: String, _ token: UUID) {
    live.withLock { live in
      if live[deviceId] == token { live[deviceId] = nil }
    }
  }

  public static func check(entropy: Data, folder: URL) -> FolderCheck {
    guard SyncFolderAccess.isDirectory(folder), let names = SyncFolderAccess.coordinatedListing(folder) else { return .unavailable }
    if names.contains(SyncVault(folder: folder, keys: SyncKeys(entropy: entropy)).chainURL.lastPathComponent) { return .matches }
    return names.contains(where: SyncFolderAccess.isChainTag) ? .mismatch : .noSyncData
  }

  public nonisolated func cancelCoordination() {
    coordination.cancelAll()
  }

  private func script() throws -> ScriptEngine {
    if let loadedScript { return loadedScript }
    let made = try ScriptEngine(scripts: [.sync])
    host.register(on: made)
    loadedScript = made
    return made
  }

  public func forgetView() {
    _ = try? loadedScript?.call(.sync, "companionForgetView")
  }

  public func changeFolder(_ grant: SyncFolderGrant) throws {
    try checkLive()
    try load()
    let folder = String(decoding: try Self.encoder.encode(Self.folderIdentity(grant)), as: UTF8.self)
    let json = try script().call(.sync, "companionChangeFolder", json: ["{\"folder\":\(folder)}"])
    guard let result = try? Self.decoder.decode(Saved.self, from: Data(json.utf8)), result.saved else { throw SyncError.couldNotSave }
    try checkLive()
    host.use(grant)
  }

  private static func folderIdentity(_ grant: SyncFolderGrant) -> String {
    grant.folder.resolvingSymlinksInPath().standardizedFileURL.absoluteString
  }

  public enum CachedSnapshot: Equatable, Sendable {
    case missing
    case read(SyncSnapshot)
    case unreadable
  }

  public func cachedSnapshot() -> CachedSnapshot {
    guard !retired else { return .unreadable }
    switch host.files.read(host.files.snapshotURL, keys: host.keys, fileId: SyncFiles.snapshotFile) {
    case .missing: return .missing
    case .opened(let data): return (try? Self.decoder.decode(SyncSnapshot.self, from: data)).map(CachedSnapshot.read) ?? .unreadable
    case .unreadable, .failed: return .unreadable
    }
  }

  public func cycle(_ local: LocalBrowsing, retiring: Bool = false) throws -> CycleOutcome {
    try checkLive()
    try Task.checkCancellation()
    coordination.resume()
    host.timedOut = false
    try load()
    let input = CycleInput(
      name: local.deviceName,
      now: now().millisecondsSince1970,
      retiring: retiring,
      tabs: local.tabs?.map { .init(u: $0.url, t: $0.title, at: $0.lastActive.millisecondsSince1970, p: $0.profileSyncId) },
      visits: local.visits?.map { .init(u: $0.url, t: $0.title, vt: $0.visitedAt.map(\.millisecondsSince1970), p: $0.profileSyncId) },
      fetchedDue: local.fetchedDue.sorted()
    )
    let json: String
    do {
      json = try script().callAsync(.sync, "runCompanionCycle", json: [String(decoding: Self.encoder.encode(input), as: UTF8.self)])
    } catch {
      if host.timedOut { return .offline }
      throw error
    }
    let output = try Self.decoder.decode(CycleOutput.self, from: Data(json.utf8))
    var snapshot = output.view
    if var fresh = snapshot {
      fresh.syncedAt = now()
      snapshot = fresh
      do {
        try host.files.writeSealed(Self.encoder.encode(fresh), to: host.files.snapshotURL, keys: host.keys, fileId: SyncFiles.snapshotFile)
      } catch {
        forgetView()
        throw SyncError.couldNotSave
      }
    }
    return CycleOutcome(
      status: CycleOutcome.Status(rawValue: output.status) ?? .unavailable,
      snapshot: snapshot,
      received: output.received.map {
        ReceivedTab(key: $0.key, url: $0.u, title: $0.t, fromDevice: $0.fromName ?? "", sentAt: Date(millisecondsSince1970: $0.at), profileSyncId: $0.profile, fromDeviceId: $0.from)
      },
      historyRemoved: output.historyRemoved.map { HistoryRemoval(profileSyncId: $0.profile, urls: Set($0.urls), includesUnassigned: $0.unassigned) },
      visitsDue: Set(output.visitsDue),
      pending: output.pending,
      published: output.published,
      changed: output.changed,
      chainSeen: host.chainSeen
    )
  }

  public func send(url: String, title: String, to device: String, profileSyncId: String, key: UUID = UUID()) throws {
    try checkLive()
    try load()
    try mutate("companionSend", SendInput(profile: profileSyncId, key: key.uuidString.lowercased(), u: url, t: title, to: device, at: now().millisecondsSince1970))
  }

  public func sendState(key: UUID) throws -> String? {
    try checkLive()
    try load()
    let json = try script().call(.sync, "companionSendPublished", json: [String(decoding: Self.encoder.encode(SendStatusInput(key: key.uuidString.lowercased())), as: UTF8.self)])
    return (try? JSONDecoder().decode(SendPublished.self, from: Data(json.utf8)))?.state
  }

  public func acknowledge(_ tabs: [ReceivedTab]) throws {
    try checkLive()
    guard !tabs.isEmpty else { return }
    try load()
    try mutate("companionAcknowledge", AckInput(items: tabs.map { .init(profile: $0.profileSyncId, key: $0.key) }))
  }

  public func acknowledgeRemovals(_ removals: [HistoryRemoval]) throws {
    try checkLive()
    guard !removals.isEmpty else { return }
    try load()
    try mutate("companionRemovalsDone", RemovalsInput(items: removals.compactMap { removal in
      removal.profileSyncId.map { .init(profile: $0, urls: removal.urls.sorted()) }
    }))
  }

  @discardableResult
  public func addBookmark(url: String, title: String, profileSyncId: String) throws -> Bool {
    try checkLive()
    try load()
    let key = UUID().uuidString.lowercased()
    let saved = try mutate("companionAddBookmark", BookmarkInput(profile: profileSyncId, key: key, u: url, t: title, at: now().millisecondsSince1970))
    return saved.existing != true
  }

  public func sealPassword(_ password: String, origin: String, username: String) throws -> String {
    try checkLive()
    return try host.keys.sealPassword(password, origin: origin, username: username)
  }

  public func saveLogin(owner: String, origin: String, username: String, sealed: String, profileSyncId: String) throws {
    try checkLive()
    try load()
    try mutate("companionSaveLogin", LoginInput(profile: profileSyncId, owner: owner, origin: origin, username: username, sealed: sealed, at: now().millisecondsSince1970))
  }

  @discardableResult
  public func stop(_ local: LocalBrowsing) throws -> Bool {
    try checkLive()
    let outcome = try cycle(local, retiring: true)
    guard outcome.status != .unavailable else {
      retire()
      return false
    }
    forget()
    return true
  }

  public func forget() {
    retire()
    host.files.removeSyncData()
    host.journal = SyncJournal()
  }

  public func setAside(_ reason: String) {
    retire()
    host.files.setAside(reason)
  }

  public func retire() {
    guard !retired else { return }
    retired = true
    _ = try? loadedScript?.call(.sync, "companionUnload")
    loaded = false
    Self.release(deviceId, token)
  }

  private func checkLive() throws {
    if retired { throw SyncError.retired }
    guard SyncLease.permits(lease) else { throw SyncLease.Revoked() }
  }

  private func readWithRetry(_ url: URL, fileId: String) -> SyncFiles.SealedRead {
    let first = host.files.read(url, keys: host.keys, fileId: fileId)
    guard case .failed = first else { return first }
    Thread.sleep(forTimeInterval: 0.2)
    return host.files.read(url, keys: host.keys, fileId: fileId)
  }

  private struct Owner: Decodable {
    var device: String
  }

  private func load() throws {
    guard !loaded else { return }
    let marker = host.files.readFresh()
    let fresh = marker?.device == deviceId
    var state: String?
    switch readWithRetry(host.files.stateURL, fileId: SyncFiles.stateFile) {
    case .failed: throw SyncError.stateUnavailable
    case .unreadable:
      guard fresh else { throw SyncError.stateUnreadable }
      host.files.setAside("previous", journal: false)
    case .missing:
      guard fresh else { throw SyncError.stateUnreadable }
    case .opened(let data):
      if (try? JSONDecoder().decode(Owner.self, from: data))?.device == deviceId {
        state = String(decoding: data, as: UTF8.self)
      } else if fresh {
        host.files.setAside("previous", journal: false)
      } else {
        throw SyncError.stateUnreadable
      }
    }
    switch readWithRetry(host.files.journalURL, fileId: SyncFiles.journalFile) {
    case .failed: throw SyncError.stateUnavailable
    case .unreadable:
      guard fresh else { throw SyncError.stateUnreadable }
      host.files.setAside("previous", state: false)
      host.journal = SyncJournal()
    case .missing: host.journal = SyncJournal()
    case .opened(let data):
      guard let journal = try? JSONDecoder().decode(SyncJournal.self, from: data) else { throw SyncError.stateUnreadable }
      host.journal = journal.only(device: deviceId)
    }
    let ghosts = String(decoding: try JSONEncoder().encode(fresh && state == nil ? marker?.ghosts ?? [] : []), as: UTF8.self)
    let device = String(decoding: try JSONEncoder().encode(deviceId), as: UTF8.self)
    let folder = String(decoding: try Self.encoder.encode(Self.folderIdentity(host.grant)), as: UTF8.self)
    let argument = "{\"device\":\(device),\"folder\":\(folder),\"fresh\":\(state == nil),\"ghosts\":\(ghosts),\"state\":\(state ?? "null"),\"journal\":\(host.journal.scriptJSON)}"
    let json: String
    do {
      json = try script().call(.sync, "companionLoad", json: [argument])
    } catch {
      throw SyncError.stateUnreadable
    }
    guard let result = try? Self.decoder.decode(Saved.self, from: Data(json.utf8)), result.saved else { throw SyncError.stateUnavailable }
    loaded = true
  }

  @discardableResult
  private func mutate(_ function: String, _ input: some Encodable) throws -> Saved {
    let json = try script().call(.sync, function, json: [String(decoding: Self.encoder.encode(input), as: UTF8.self)])
    let result = try? JSONDecoder().decode(Saved.self, from: Data(json.utf8))
    if result?.refused == true { throw SyncError.refused }
    guard let result, result.saved else { throw SyncError.couldNotSave }
    return result
  }

  static let encoder: JSONEncoder = {
    let encoder = JSONEncoder()
    encoder.dateEncodingStrategy = .millisecondsSince1970
    return encoder
  }()

  static let decoder: JSONDecoder = {
    let decoder = JSONDecoder()
    decoder.dateDecodingStrategy = .millisecondsSince1970
    return decoder
  }()
}

public enum SyncError: Error, Equatable, Sendable {
  case couldNotSave
  case refused
  case retired
  case engineAlreadyRunning
  case stateUnavailable
  case stateUnreadable
}

private struct Saved: Decodable {
  var saved: Bool
  var refused: Bool?
  var existing: Bool?
}

private struct SendStatusInput: Encodable {
  var key: String
}

private struct SendPublished: Decodable {
  var published: Bool
  var state: String
}

private struct CycleInput: Encodable {
  struct Tab: Encodable {
    var u: String
    var t: String
    var at: Double
    var p: String?
  }

  struct Visit: Encodable {
    var u: String
    var t: String
    var vt: [Double]
    var p: String?
  }

  var name: String
  var now: Double
  var retiring: Bool
  var tabs: [Tab]?
  var visits: [Visit]?
  var fetchedDue: [String]
}

private struct CycleOutput: Decodable {
  struct Received: Decodable {
    var profile: String
    var key: String
    var u: String
    var t: String
    var from: String
    var fromName: String?
    var at: Double
  }

  struct Removal: Decodable {
    var profile: String
    var urls: [String]
    var unassigned: Bool
  }

  var status: String
  var view: SyncSnapshot?
  var received: [Received]
  var historyRemoved: [Removal]
  var visitsDue: [String]
  var published: Int
  var changed: Int
  var pending: Int
}

private struct SendInput: Encodable {
  var profile: String
  var key: String
  var u: String
  var t: String
  var to: String
  var at: Double
}

private struct AckInput: Encodable {
  struct Item: Encodable {
    var profile: String
    var key: String
  }

  var items: [Item]
}

private struct BookmarkInput: Encodable {
  var profile: String
  var key: String
  var u: String
  var t: String
  var at: Double
}

private struct LoginInput: Encodable {
  var profile: String
  var owner: String
  var origin: String
  var username: String
  var sealed: String
  var at: Double
}

private struct RemovalsInput: Encodable {
  struct Item: Encodable {
    var profile: String
    var urls: [String]
  }

  var items: [Item]
}

extension Date {
  var millisecondsSince1970: Double { (timeIntervalSince1970 * 1000).rounded() }

  init(millisecondsSince1970 ms: Double) {
    self.init(timeIntervalSince1970: ms / 1000)
  }
}
