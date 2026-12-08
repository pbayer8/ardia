import Foundation
import LocalAuthentication
import Security

protocol LoginKeychainCalls: Sendable {
  func copyMatching(_ query: [String: Any]) -> (status: OSStatus, item: Any?)
  func add(_ attributes: [String: Any]) -> OSStatus
  func update(_ query: [String: Any], _ attributes: [String: Any]) -> OSStatus
  func delete(_ query: [String: Any]) -> OSStatus
}

struct SystemLoginKeychain: LoginKeychainCalls {
  func copyMatching(_ query: [String: Any]) -> (status: OSStatus, item: Any?) {
    var found: CFTypeRef?
    let status = SecItemCopyMatching(query as CFDictionary, &found)
    return (status, found)
  }

  func add(_ attributes: [String: Any]) -> OSStatus {
    SecItemAdd(attributes as CFDictionary, nil)
  }

  func update(_ query: [String: Any], _ attributes: [String: Any]) -> OSStatus {
    SecItemUpdate(query as CFDictionary, attributes as CFDictionary)
  }

  func delete(_ query: [String: Any]) -> OSStatus {
    SecItemDelete(query as CFDictionary)
  }
}

public struct KeychainLoginStore: LoginStore {
  static let service = "com.ardia.browser.ios.in-app-logins"
  static let stateAccount = "state"
  static let keyTagAccount = "key-tag"
  static let keyAccount = "key"

  public let accessGroup: String?
  private let calls: any LoginKeychainCalls

  public init(accessGroup: String? = nil) {
    self.init(accessGroup: accessGroup, calls: SystemLoginKeychain())
  }

  init(accessGroup: String? = nil, calls: any LoginKeychainCalls) {
    self.accessGroup = accessGroup
    self.calls = calls
  }

  public static func fromBundle() -> KeychainLoginStore? {
    KeychainLoginStore()
  }

  private var group: [String: Any] {
    var query: [String: Any] = [
      kSecClass as String: kSecClassGenericPassword,
      kSecAttrService as String: Self.service,
      kSecAttrSynchronizable as String: false,
      kSecUseDataProtectionKeychain as String: true,
    ]
    if let accessGroup { query[kSecAttrAccessGroup as String] = accessGroup }
    return query
  }

  private func item(_ account: String) -> [String: Any] {
    var query = group
    query[kSecAttrService as String] = Self.service
    query[kSecAttrAccount as String] = account
    return query
  }

  private func nonInteractiveContext() -> LAContext {
    let context = LAContext()
    context.interactionNotAllowed = true
    return context
  }

  public func readState() -> StoreRead<LoginsState> {
    let context = nonInteractiveContext()
    defer { context.invalidate() }
    var query = item(Self.stateAccount)
    query[kSecReturnData as String] = true
    query[kSecMatchLimit as String] = kSecMatchLimitOne
    query[kSecUseAuthenticationContext as String] = context
    let found = calls.copyMatching(query)
    if found.status == errSecItemNotFound { return .missing }
    guard found.status == errSecSuccess else { return .unavailable }
    guard let data = found.item as? Data, data.count <= 4096, let state = try? JSONDecoder().decode(LoginsState.self, from: data), state.isWellFormed else { return .malformed }
    return .value(state)
  }

  public func addState(_ state: LoginsState) throws {
    guard state.isWellFormed else { throw StoreFailure(errSecParam) }
    var query = item(Self.stateAccount)
    query[kSecValueData as String] = try JSONEncoder().encode(state)
    query[kSecAttrAccessible as String] = kSecAttrAccessibleWhenPasscodeSetThisDeviceOnly
    let status = calls.add(query)
    guard status == errSecSuccess else { throw StoreFailure(status) }
  }

  public func deleteState() throws {
    let status = calls.delete(item(Self.stateAccount))
    guard status == errSecSuccess || status == errSecItemNotFound else { throw StoreFailure(status) }
  }

  public func denyState() throws {
    let status = calls.update(item(Self.stateAccount), [kSecValueData as String: Data("{\"denied\":true}".utf8)])
    guard status == errSecSuccess else { throw StoreFailure(status) }
  }

  public func addKey(_ key: inout Data, tag: KeyTag) throws {
    defer { VaultSecrets.wipe(&key) }
    guard key.count == 32 else { throw StoreFailure(errSecParam) }
    let encodedTag = try JSONEncoder().encode(tag)
    guard let access = SecAccessControlCreateWithFlags(nil, kSecAttrAccessibleWhenPasscodeSetThisDeviceOnly, .userPresence, nil) else { throw StoreFailure(errSecParam) }
    var query = item(Self.keyAccount)
    query[kSecAttrGeneric as String] = encodedTag
    query[kSecAttrAccessControl as String] = access
    query[kSecValueData as String] = key
    let status = calls.add(query)
    guard status == errSecSuccess else { throw StoreFailure(status) }
    var tagQuery = item(Self.keyTagAccount)
    tagQuery[kSecAttrAccessible as String] = kSecAttrAccessibleWhenPasscodeSetThisDeviceOnly
    tagQuery[kSecValueData as String] = encodedTag
    let tagStatus = calls.add(tagQuery)
    guard tagStatus == errSecSuccess else {
      _ = calls.delete(item(Self.keyAccount))
      throw StoreFailure(tagStatus)
    }
  }

  private enum KeyPresence {
    case missing
    case present
    case unavailable
  }

  private func readKeyTagItem() -> StoreRead<KeyTag> {
    let context = nonInteractiveContext()
    defer { context.invalidate() }
    var query = item(Self.keyTagAccount)
    query[kSecReturnData as String] = true
    query[kSecMatchLimit as String] = kSecMatchLimitOne
    query[kSecUseAuthenticationContext as String] = context
    let found = calls.copyMatching(query)
    if found.status == errSecItemNotFound { return .missing }
    guard found.status == errSecSuccess else { return .unavailable }
    guard let data = found.item as? Data, data.count <= 1024, let tag = try? JSONDecoder().decode(KeyTag.self, from: data) else { return .malformed }
    return .value(tag)
  }

  private func keyPresence() -> KeyPresence {
    let context = nonInteractiveContext()
    defer { context.invalidate() }
    var query = item(Self.keyAccount)
    query[kSecReturnPersistentRef as String] = true
    query[kSecMatchLimit as String] = kSecMatchLimitOne
    query[kSecUseAuthenticationContext as String] = context
    let found = calls.copyMatching(query)
    switch found.status {
    case errSecSuccess, errSecInteractionNotAllowed, errSecAuthFailed:
      return .present
    case errSecItemNotFound:
      return .missing
    default:
      return .unavailable
    }
  }

  public func keyTag() -> StoreRead<KeyTag> {
    switch readKeyTagItem() {
    case .unavailable:
      return .unavailable
    case .missing:
      switch keyPresence() {
      case .missing: return .missing
      case .present: return .malformed
      case .unavailable: return .unavailable
      }
    case .malformed:
      switch keyPresence() {
      case .unavailable: return .unavailable
      case .missing, .present: return .malformed
      }
    case .value(let tag):
      switch keyPresence() {
      case .present: return .value(tag)
      case .missing: return .malformed
      case .unavailable: return .unavailable
      }
    }
  }

  public func readKey(authenticatedWith context: AnyObject) -> KeyRead {
    var query = item(Self.keyAccount)
    query[kSecReturnData as String] = true
    query[kSecReturnAttributes as String] = true
    query[kSecMatchLimit as String] = kSecMatchLimitOne
    query[kSecUseAuthenticationContext as String] = context
    let found = calls.copyMatching(query)
    switch found.status {
    case errSecSuccess: break
    case errSecItemNotFound: return .missing
    case errSecUserCanceled: return .cancelled
    default: return .refused
    }
    guard let row = found.item as? [String: Any], var key = row[kSecValueData as String] as? Data else { return .refused }
    guard key.count == 32, let generic = row[kSecAttrGeneric as String] as? Data, let tag = try? JSONDecoder().decode(KeyTag.self, from: generic) else {
      VaultSecrets.wipe(&key)
      return .refused
    }
    return .key(key, tag)
  }

  public func deleteAll() throws {
    let statuses = [Self.stateAccount, Self.keyTagAccount, Self.keyAccount].map { calls.delete(item($0)) }
    if let failure = statuses.first(where: { $0 != errSecSuccess && $0 != errSecItemNotFound }) { throw StoreFailure(failure) }
  }
}
