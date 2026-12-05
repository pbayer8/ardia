import ArdiaPasswords
import ArdiaShared
import ArdiaSyncCore
import Foundation
import JavaScriptCore
import Testing
@testable import ArdiaSync

final class SyncTestStore: LoginStore, @unchecked Sendable {
  private let lock = NSLock()
  private var storedState: LoginsState?
  private var storedKey: (Data, KeyTag)?
  private var written: [String] = []
  var log: [String] { lock.withLock { written } }
  var state: LoginsState? { lock.withLock { storedState } }
  var hasKey: Bool { lock.withLock { storedKey != nil } }

  func readState() -> StoreRead<LoginsState> { lock.withLock { storedState.map { .value($0) } ?? .missing } }
  func addState(_ state: LoginsState) throws {
    lock.withLock {
      storedState = state
      written.append("add state \(state.connection) \(state.content.prefix(8))")
    }
  }
  func deleteState() throws {
    lock.withLock {
      storedState = nil
      written.append("delete state")
    }
  }
  func denyState() throws {
    lock.withLock { written.append("deny state") }
  }
  func addKey(_ key: inout Data, tag: KeyTag) throws {
    let copy = Data(key)
    VaultSecrets.wipe(&key)
    lock.withLock {
      storedKey = (copy, tag)
      written.append("add key")
    }
  }
  func keyTag() -> StoreRead<KeyTag> { lock.withLock { storedKey.map { .value($0.1) } ?? .missing } }
  func readKey(authenticatedWith context: AnyObject) -> KeyRead { lock.withLock { storedKey.map { .key(Data($0.0), $0.1) } ?? .missing } }
  func deleteAll() throws {
    lock.withLock {
      storedState = nil
      storedKey = nil
      written.append("delete all")
    }
  }
}
