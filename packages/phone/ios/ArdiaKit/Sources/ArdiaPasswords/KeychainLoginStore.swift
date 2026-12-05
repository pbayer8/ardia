import Foundation
import Security

public struct KeychainLoginStore: LoginStore {
  static let service = "com.ardia.browser.ios.in-app-logins"
  static let stateAccount = "state"
  static let keyAccount = "key"

  public let accessGroup: String?

  public init(accessGroup: String? = nil) {
    self.accessGroup = accessGroup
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

  public func readState() -> StoreRead<LoginsState> {
    var query = item(Self.stateAccount)
    query[kSecReturnData as String] = true
    query[kSecMatchLimit as String] = kSecMatchLimitOne
    var found: CFTypeRef?
    let status = SecItemCopyMatching(query as CFDictionary, &found)
    if status == errSecItemNotFound { return .missing }
    guard status == errSecSuccess else { return .unavailable }
    guard let data = found as? Data, data.count <= 4096, let state = try? JSONDecoder().decode(LoginsState.self, from: data), state.isWellFormed else { return .malformed }
    return .value(state)
  }

  public func addState(_ state: LoginsState) throws {
    guard state.isWellFormed else { throw StoreFailure(errSecParam) }
    var query = item(Self.stateAccount)
    query[kSecValueData as String] = try JSONEncoder().encode(state)
    query[kSecAttrAccessible as String] = kSecAttrAccessibleWhenPasscodeSetThisDeviceOnly
    let status = SecItemAdd(query as CFDictionary, nil)
    guard status == errSecSuccess else { throw StoreFailure(status) }
  }

  public func deleteState() throws {
    let status = SecItemDelete(item(Self.stateAccount) as CFDictionary)
    guard status == errSecSuccess || status == errSecItemNotFound else { throw StoreFailure(status) }
  }

  public func denyState() throws {
    let status = SecItemUpdate(item(Self.stateAccount) as CFDictionary, [kSecValueData as String: Data("{\"denied\":true}".utf8)] as CFDictionary)
    guard status == errSecSuccess else { throw StoreFailure(status) }
  }

  public func addKey(_ key: inout Data, tag: KeyTag) throws {
    defer { VaultSecrets.wipe(&key) }
    guard key.count == 32 else { throw StoreFailure(errSecParam) }
    guard let access = SecAccessControlCreateWithFlags(nil, kSecAttrAccessibleWhenPasscodeSetThisDeviceOnly, .userPresence, nil) else { throw StoreFailure(errSecParam) }
    var query = item(Self.keyAccount)
    query[kSecAttrGeneric as String] = try JSONEncoder().encode(tag)
    query[kSecAttrAccessControl as String] = access
    query[kSecValueData as String] = key
    let status = SecItemAdd(query as CFDictionary, nil)
    guard status == errSecSuccess else { throw StoreFailure(status) }
  }

  public func keyTag() -> StoreRead<KeyTag> {
    var query = item(Self.keyAccount)
    query[kSecReturnAttributes as String] = true
    query[kSecMatchLimit as String] = kSecMatchLimitOne
    var found: CFTypeRef?
    let status = SecItemCopyMatching(query as CFDictionary, &found)
    if status == errSecItemNotFound { return .missing }
    guard status == errSecSuccess else { return .unavailable }
    guard let row = found as? [String: Any], let generic = row[kSecAttrGeneric as String] as? Data, generic.count <= 1024, let tag = try? JSONDecoder().decode(KeyTag.self, from: generic) else { return .malformed }
    return .value(tag)
  }

  public func readKey(authenticatedWith context: AnyObject) -> KeyRead {
    var query = item(Self.keyAccount)
    query[kSecReturnData as String] = true
    query[kSecReturnAttributes as String] = true
    query[kSecMatchLimit as String] = kSecMatchLimitOne
    query[kSecUseAuthenticationContext as String] = context
    var found: CFTypeRef?
    let status = SecItemCopyMatching(query as CFDictionary, &found)
    switch status {
    case errSecSuccess: break
    case errSecItemNotFound: return .missing
    case errSecUserCanceled: return .cancelled
    default: return .refused
    }
    guard let row = found as? [String: Any], var key = row[kSecValueData as String] as? Data else { return .refused }
    guard key.count == 32, let generic = row[kSecAttrGeneric as String] as? Data, let tag = try? JSONDecoder().decode(KeyTag.self, from: generic) else {
      VaultSecrets.wipe(&key)
      return .refused
    }
    return .key(key, tag)
  }

  public func deleteAll() throws {
    let statuses = [Self.stateAccount, Self.keyAccount].map { SecItemDelete(item($0) as CFDictionary) }
    if let failure = statuses.first(where: { $0 != errSecSuccess && $0 != errSecItemNotFound }) { throw StoreFailure(failure) }
  }
}
