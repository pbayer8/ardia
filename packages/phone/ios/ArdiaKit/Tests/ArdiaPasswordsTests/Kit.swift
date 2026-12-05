import CryptoKit
import Foundation
import Testing
@testable import ArdiaPasswords

final class Kit: @unchecked Sendable {
  let events: EventLog
  let store: MemoryStore
  let files: LoginFiles
  let lock: VaultLock
  let counts = CountLog()
  let publisher: LoginsPublisher
  static let scratch: URL = {
    let folder = FileManager.default.temporaryDirectory.appending(path: "ardia-logins-tests-\(getpid())", directoryHint: .isDirectory)
    try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
    atexit { Kit.removeScratch() }
    return folder
  }()

  static func removeScratch() {
    guard let names = try? FileManager.default.contentsOfDirectory(atPath: scratch.path) else { return }
    for name in names { try? FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: scratch.appending(path: name).path) }
    try? FileManager.default.removeItem(at: scratch)
  }

  init(store: MemoryStore? = nil, files: LoginFiles? = nil, lockWait: Double = 1, retryEvery: Duration = LoginsPublisher.retryEvery, lockPause: (@Sendable () -> Void)? = nil) {
    let events = store?.events ?? EventLog()
    self.events = events
    self.store = store ?? MemoryStore(events: events)
    self.files = files ?? LoginFiles(directory: Self.scratch.appending(path: "logins-\(UUID().uuidString)", directoryHint: .isDirectory))
    var lock = VaultLock(url: self.files.directory.deletingLastPathComponent().appending(path: "\(self.files.directory.lastPathComponent).lock"))
    if let lockPause { lock.pause = lockPause }
    self.lock = lock
    let counts = counts
    publisher = LoginsPublisher(store: self.store, files: self.files, lock: lock, lockWait: lockWait, retryEvery: retryEvery, note: { counts.note($0) })
  }

  static func offered(_ logins: [(String, String, String)], owner: String = "personal", name: String = "Personal") -> OfferedLogins {
    LoginRecords.offered([OwnerLogins(owner: owner, ownerName: name, logins: logins.map { SyncedLoginInput(origin: $0.0, username: $0.1, sealed: TestSealer.seal($0.2, origin: $0.0, username: $0.1)) })])
  }

  static func view(_ logins: [(String, String, String)], owner: String = "personal") -> LoginsView {
    .current(offered(logins, owner: owner))
  }

  @discardableResult
  func pass(_ view: LoginsView, provider: ProviderState = .on, connection: String? = "A", serial: Int = 1, key: @escaping LoginsPublisher.KeySource = { TestSealer.key }) async -> PublishReport {
    await publisher.run(LoginsInputs(provider: provider, connection: LoginsConnection(id: connection, serial: serial), view: view), key: key)
  }

  var shelf: LoginShelf? { LoginsFill.shelf(store: store, files: files) }

  func pick(_ origin: String, _ username: String) -> LoginPick? {
    guard let shelf, let entry = shelf.index.entries.first(where: { $0.origin == origin && $0.username == username }) else { return nil }
    return shelf.pick(entry)
  }

  func fill(_ pick: LoginPick, request: String? = nil, lockWait: Double = 0.2) async -> (FillOutcome, String?) {
    await OffMain.value { [self] in
      var password: String?
      let outcome = LoginsFill.complete(pick, requestOrigin: request ?? pick.origin, context: NSObject(), store: store, files: files, lock: lock, lockWait: lockWait) { _, opened in
        password = opened
        return true
      }
      return (outcome, password)
    }
  }

  func indexExists() -> Bool { FileManager.default.fileExists(atPath: files.directory.appending(path: "index").path) }
}
