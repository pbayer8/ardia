import CryptoKit
import Foundation
import JavaScriptCore
@testable import ArdiaPasswords

final class MemoryStore: LoginStore, @unchecked Sendable {
  private let lock = NSLock()
  let events: EventLog
  private var storedState: LoginsState?
  private var storedKey: (Data, KeyTag)?
  private var denied = false
  var failing: Set<String> = []
  var transient = false
  var hasPasscode = true

  init(events: EventLog = EventLog()) {
    self.events = events
  }

  var state: LoginsState? { lock.withLock { storedState } }
  var keyTagStored: KeyTag? { lock.withLock { storedKey?.1 } }

  func readState() -> StoreRead<LoginsState> {
    lock.withLock {
      if transient { return .unavailable }
      guard let storedState else { return .missing }
      return storedState.isWellFormed && !denied ? .value(storedState) : .malformed
    }
  }

  func addState(_ state: LoginsState) throws {
    try lock.withLock {
      guard hasPasscode, !failing.contains("addState"), storedState == nil else { throw StoreFailure(-1) }
      storedState = state
      denied = false
      events.add("add state \(state.content.prefix(6))")
    }
  }

  func deleteState() throws {
    try lock.withLock {
      guard !failing.contains("deleteState") else { throw StoreFailure(-1) }
      storedState = nil
      events.add("delete state")
    }
  }

  func denyState() throws {
    try lock.withLock {
      guard !failing.contains("denyState"), storedState != nil else { throw StoreFailure(-1) }
      denied = true
      events.add("deny state")
    }
  }

  func addKey(_ key: inout Data, tag: KeyTag) throws {
    defer { VaultSecrets.wipe(&key) }
    let copy = Data(key)
    try lock.withLock {
      guard hasPasscode, !failing.contains("addKey"), storedKey == nil else { throw StoreFailure(-1) }
      storedKey = (copy, tag)
      events.add("add key")
    }
  }

  func keyTag() -> StoreRead<KeyTag> {
    lock.withLock {
      if transient { return .unavailable }
      return storedKey.map { .value($0.1) } ?? .missing
    }
  }

  func readKey(authenticatedWith context: AnyObject) -> KeyRead {
    lock.withLock {
      events.add("read key")
      if failing.contains("readKeyCancelled") { return .cancelled }
      guard let storedKey else { return .missing }
      return .key(Data(storedKey.0), storedKey.1)
    }
  }

  func deleteAll() throws {
    try lock.withLock {
      events.add("delete all")
      guard !failing.contains("deleteAll") else { throw StoreFailure(-3) }
      storedState = nil
      storedKey = nil
      denied = false
    }
  }

  func forceState(_ state: LoginsState?) { lock.withLock { storedState = state } }
}
