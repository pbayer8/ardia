import CryptoKit
import Foundation
import LocalAuthentication
import Security
import Testing
@testable import ArdiaPasswords

private final class HardwareACLKeychain: LoginKeychainCalls, @unchecked Sendable {
  struct StoredItem {
    var data: Data
    var generic: Data?
    var requiresUserPresence: Bool
  }

  struct KeyQueryRecord {
    let wantsData: Bool
    let wantsAttributes: Bool
    let wantsPersistentRef: Bool
    let hasContext: Bool
    let interactionNotAllowed: Bool
  }

  private let lock = NSLock()
  private var items: [String: StoredItem] = [:]
  private var authorizedContext: ObjectIdentifier?
  var locked = false
  var persistentRefNeedsAuth = false
  var failAddAccount: String?
  var copyFailureAccount: String?
  private(set) var interactivePrompts = 0
  private(set) var keyQueries: [KeyQueryRecord] = []

  func authorize(_ context: LAContext) {
    lock.withLock { authorizedContext = ObjectIdentifier(context) }
  }

  func seed(service: String, account: String, data: Data, generic: Data? = nil, requiresUserPresence: Bool = false) {
    lock.withLock {
      items["\(service)\0\(account)"] = StoredItem(data: data, generic: generic, requiresUserPresence: requiresUserPresence)
    }
  }

  func has(service: String, account: String) -> Bool {
    lock.withLock { items["\(service)\0\(account)"] != nil }
  }

  func copyMatching(_ query: [String: Any]) -> (status: OSStatus, item: Any?) {
    lock.withLock {
      guard let service = query[kSecAttrService as String] as? String,
            let account = query[kSecAttrAccount as String] as? String else {
        return (errSecParam, nil)
      }
      let wantsData = query[kSecReturnData as String] as? Bool == true
      let wantsAttributes = query[kSecReturnAttributes as String] as? Bool == true
      let wantsPersistentRef = query[kSecReturnPersistentRef as String] as? Bool == true
      let context = query[kSecUseAuthenticationContext as String] as? LAContext
      let isAuthorized = context.map { ObjectIdentifier($0) == authorizedContext } == true
      let interactionNotAllowed = context?.interactionNotAllowed == true
      if account == KeychainLoginStore.keyAccount {
        keyQueries.append(KeyQueryRecord(
          wantsData: wantsData,
          wantsAttributes: wantsAttributes,
          wantsPersistentRef: wantsPersistentRef,
          hasContext: context != nil,
          interactionNotAllowed: interactionNotAllowed
        ))
      }
      if copyFailureAccount == account {
        return (errSecIO, nil)
      }
      guard let stored = items["\(service)\0\(account)"] else {
        return (errSecItemNotFound, nil)
      }

      if locked {
        if wantsData || wantsAttributes {
          return (errSecInteractionNotAllowed, nil)
        }
        if wantsPersistentRef && persistentRefNeedsAuth {
          return (errSecInteractionNotAllowed, nil)
        }
      }

      if stored.requiresUserPresence {
        let needsAuth = wantsData || wantsAttributes || (wantsPersistentRef && persistentRefNeedsAuth)
        if needsAuth && !isAuthorized {
          if interactionNotAllowed {
            return (errSecInteractionNotAllowed, nil)
          }
          interactivePrompts += 1
          return (errSecUserCanceled, nil)
        }
      }

      if wantsData && wantsAttributes {
        var row: [String: Any] = [kSecValueData as String: stored.data]
        if let generic = stored.generic { row[kSecAttrGeneric as String] = generic }
        return (errSecSuccess, row)
      }
      if wantsData {
        return (errSecSuccess, stored.data)
      }
      if wantsAttributes {
        var row: [String: Any] = [:]
        if let generic = stored.generic { row[kSecAttrGeneric as String] = generic }
        return (errSecSuccess, row)
      }
      if wantsPersistentRef {
        return (errSecSuccess, Data("\(service)\0\(account)".utf8))
      }
      return (errSecSuccess, nil)
    }
  }

  func add(_ attributes: [String: Any]) -> OSStatus {
    lock.withLock {
      guard let service = attributes[kSecAttrService as String] as? String,
            let account = attributes[kSecAttrAccount as String] as? String,
            let data = attributes[kSecValueData as String] as? Data else {
        return errSecParam
      }
      if failAddAccount == account {
        return errSecIO
      }
      let key = "\(service)\0\(account)"
      guard items[key] == nil else { return errSecDuplicateItem }
      let requiresUserPresence = attributes[kSecAttrAccessControl as String] != nil
      let generic = attributes[kSecAttrGeneric as String] as? Data
      items[key] = StoredItem(data: data, generic: generic, requiresUserPresence: requiresUserPresence)
      return errSecSuccess
    }
  }

  func update(_ query: [String: Any], _ attributes: [String: Any]) -> OSStatus {
    lock.withLock {
      guard let service = query[kSecAttrService as String] as? String,
            let account = query[kSecAttrAccount as String] as? String else {
        return errSecParam
      }
      let key = "\(service)\0\(account)"
      guard var stored = items[key] else { return errSecItemNotFound }
      if let data = attributes[kSecValueData as String] as? Data { stored.data = data }
      items[key] = stored
      return errSecSuccess
    }
  }

  func delete(_ query: [String: Any]) -> OSStatus {
    lock.withLock {
      guard let service = query[kSecAttrService as String] as? String,
            let account = query[kSecAttrAccount as String] as? String else {
        return errSecParam
      }
      return items.removeValue(forKey: "\(service)\0\(account)") == nil ? errSecItemNotFound : errSecSuccess
    }
  }
}

@Suite struct KeychainLoginStoreTests {
  static let shop = ("https://shop.example", "ada", "shop-pw")
  static let news = ("https://news.example", "bo", "news-pw")

  private func makePublisher(_ calls: HardwareACLKeychain) -> (KeychainLoginStore, LoginFiles, VaultLock, LoginsPublisher) {
    let store = KeychainLoginStore(calls: calls)
    let directory = FileManager.default.temporaryDirectory.appending(path: "keychain-logins-\(UUID().uuidString)", directoryHint: .isDirectory)
    let files = LoginFiles(directory: directory)
    let lock = VaultLock(url: directory.deletingLastPathComponent().appending(path: "\(directory.lastPathComponent).lock"))
    let publisher = LoginsPublisher(store: store, files: files, lock: lock, lockWait: 0.5, retryEvery: .milliseconds(50))
    return (store, files, lock, publisher)
  }

  @Test(arguments: [false, true])
  func backgroundChecksAndRefreshesNeverTriggerUserPresence(_ persistentRefNeedsAuth: Bool) async throws {
    let calls = HardwareACLKeychain()
    calls.persistentRefNeedsAuth = persistentRefNeedsAuth
    let (store, files, lock, publisher) = makePublisher(calls)
    defer { try? FileManager.default.removeItem(at: files.directory) }

    let first = await publisher.run(LoginsInputs(provider: .on, connection: LoginsConnection(id: "A", serial: 1), view: Kit.view([Self.shop])), key: { TestSealer.key })
    #expect(first.decision == .activate && first.published == 1)
    #expect(calls.interactivePrompts == 0)

    for _ in 0..<5 {
      let hold = await publisher.run(LoginsInputs(provider: .on, connection: LoginsConnection(id: "A", serial: 1), view: Kit.view([Self.shop])), key: { TestSealer.key })
      #expect(hold.decision == .hold && hold.published == 1)
    }
    #expect(calls.interactivePrompts == 0, "repeated refreshes never trigger Face ID")
    #expect(!calls.keyQueries.isEmpty)
    for query in calls.keyQueries {
      #expect(!query.wantsData && !query.wantsAttributes && query.wantsPersistentRef)
      #expect(query.hasContext && query.interactionNotAllowed)
    }

    let replaced = await publisher.run(LoginsInputs(provider: .on, connection: LoginsConnection(id: "A", serial: 2), view: Kit.view([Self.shop, Self.news])), key: { TestSealer.key })
    #expect(replaced.decision == .replace && replaced.revoke == .removed && replaced.published == 2)
    #expect(calls.interactivePrompts == 0)

    let shelf = try #require(LoginsFill.shelf(store: store, files: files))
    let entry = try #require(shelf.index.entries.first { $0.origin == "https://shop.example" })
    let authContext = LAContext()
    authContext.interactionNotAllowed = true
    calls.authorize(authContext)
    var filledPassword: String?
    let outcome = LoginsFill.complete(shelf.pick(entry), requestOrigin: entry.origin, context: authContext, store: store, files: files, lock: lock) { _, password in
      filledPassword = password
      return true
    }
    #expect(outcome == .filled && filledPassword == "shop-pw")
    #expect(calls.interactivePrompts == 0)
  }

  @Test(arguments: [false, true])
  func legacyKeyWithoutSeparateTagItemMigratesWithoutPromptingFaceID(_ persistentRefNeedsAuth: Bool) async throws {
    let calls = HardwareACLKeychain()
    calls.persistentRefNeedsAuth = persistentRefNeedsAuth
    let (store, files, _, publisher) = makePublisher(calls)
    defer { try? FileManager.default.removeItem(at: files.directory) }

    let activation = UUID().uuidString
    let tag = KeyTag(activation: activation, connection: "A")
    let indexKey = SymmetricKey(size: .bits256)
    let offered = Kit.offered([Self.shop])
    let index = LoginIndex(activation: activation, connection: "A", truncated: false, entries: offered.entries)
    let sealed = try #require(index.sealed(with: indexKey))
    let state = LoginsState(activation: activation, connection: "A", serial: 1, content: offered.content, digest: LoginRecords.digest(sealed), indexKey: indexKey.withUnsafeBytes { Data($0) })

    calls.seed(service: KeychainLoginStore.service, account: KeychainLoginStore.stateAccount, data: try JSONEncoder().encode(state))
    calls.seed(service: KeychainLoginStore.service, account: KeychainLoginStore.keyAccount, data: TestSealer.key, generic: try JSONEncoder().encode(tag), requiresUserPresence: true)
    try files.writeIndex(sealed)

    if case .malformed = store.keyTag() {} else { Issue.record("legacy vault without key-tag should read as malformed so it revokes cleanly") }
    #expect(calls.interactivePrompts == 0)

    let revoke = await publisher.run(LoginsInputs(provider: .on, connection: LoginsConnection(id: "A", serial: 1), view: Kit.view([Self.shop])), key: { TestSealer.key })
    #expect(revoke.decision == .revoke && revoke.revoke == .removed)
    #expect(calls.interactivePrompts == 0)

    let reactivate = await publisher.run(LoginsInputs(provider: .on, connection: LoginsConnection(id: "A", serial: 1), view: Kit.view([Self.shop])), key: { TestSealer.key })
    #expect(reactivate.decision == .activate && reactivate.published == 1)
    #expect(calls.interactivePrompts == 0)
    #expect(calls.has(service: KeychainLoginStore.service, account: KeychainLoginStore.keyTagAccount))
  }

  @Test func orphanedKeyOrKeyTagReadsAsMalformedAndLockedDeviceHoldsWithoutDeleting() async throws {
    let calls = HardwareACLKeychain()
    calls.persistentRefNeedsAuth = true
    let (store, files, _, publisher) = makePublisher(calls)
    defer { try? FileManager.default.removeItem(at: files.directory) }

    let tag = KeyTag(activation: UUID().uuidString, connection: "A")
    calls.seed(service: KeychainLoginStore.service, account: KeychainLoginStore.keyAccount, data: TestSealer.key, generic: try JSONEncoder().encode(tag), requiresUserPresence: true)
    if case .malformed = store.keyTag() {} else { Issue.record("orphaned key without key-tag should read as malformed") }
    #expect(calls.interactivePrompts == 0)

    try store.deleteAll()
    calls.seed(service: KeychainLoginStore.service, account: KeychainLoginStore.keyTagAccount, data: try JSONEncoder().encode(tag))
    if case .malformed = store.keyTag() {} else { Issue.record("orphaned key-tag without key should read as malformed") }
    #expect(calls.interactivePrompts == 0)

    try store.deleteAll()
    _ = await publisher.run(LoginsInputs(provider: .on, connection: LoginsConnection(id: "A", serial: 1), view: Kit.view([Self.shop])), key: { TestSealer.key })
    calls.locked = true
    let whileLocked = await publisher.run(LoginsInputs(provider: .on, connection: LoginsConnection(id: "A", serial: 2), view: Kit.view([Self.news])), key: { TestSealer.key })
    #expect(whileLocked.decision == .hold)
    #expect(calls.has(service: KeychainLoginStore.service, account: KeychainLoginStore.stateAccount))
    #expect(calls.has(service: KeychainLoginStore.service, account: KeychainLoginStore.keyTagAccount))
    #expect(calls.has(service: KeychainLoginStore.service, account: KeychainLoginStore.keyAccount))
    #expect(calls.interactivePrompts == 0)

    calls.locked = false
    calls.copyFailureAccount = KeychainLoginStore.keyAccount
    if case .unavailable = store.keyTag() {} else { Issue.record("transient keychain error should read as unavailable") }
    calls.copyFailureAccount = nil
    #expect(calls.interactivePrompts == 0)
  }

  @Test func addKeyCleansUpOnTagWriteFailureAndDeleteAllLeavesOtherServicesUntouched() throws {
    let calls = HardwareACLKeychain()
    let store = KeychainLoginStore(calls: calls)
    let tag = KeyTag(activation: UUID().uuidString, connection: "A")
    calls.seed(service: "Ardia Sync Key", account: "primary", data: Data([1, 2, 3]))

    calls.failAddAccount = KeychainLoginStore.keyTagAccount
    var key = TestSealer.key
    #expect(throws: StoreFailure.self) { try store.addKey(&key, tag: tag) }
    #expect(!calls.has(service: KeychainLoginStore.service, account: KeychainLoginStore.keyAccount))
    #expect(!calls.has(service: KeychainLoginStore.service, account: KeychainLoginStore.keyTagAccount))

    calls.failAddAccount = nil
    key = TestSealer.key
    try store.addKey(&key, tag: tag)
    #expect(calls.has(service: KeychainLoginStore.service, account: KeychainLoginStore.keyAccount))
    #expect(calls.has(service: KeychainLoginStore.service, account: KeychainLoginStore.keyTagAccount))

    try store.deleteAll()
    #expect(!calls.has(service: KeychainLoginStore.service, account: KeychainLoginStore.stateAccount))
    #expect(!calls.has(service: KeychainLoginStore.service, account: KeychainLoginStore.keyTagAccount))
    #expect(!calls.has(service: KeychainLoginStore.service, account: KeychainLoginStore.keyAccount))
    #expect(calls.has(service: "Ardia Sync Key", account: "primary"))
  }
}
