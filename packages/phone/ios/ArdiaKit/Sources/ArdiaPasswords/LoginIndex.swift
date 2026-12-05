import CryptoKit
import Foundation

public struct LoginIndex: Codable, Sendable, Equatable {
  public static let mostFileBytes = LoginRecords.mostIndexBytes

  struct Content: Encodable {
    var truncated: Bool
    var entries: [IndexEntry]
  }

  public var activation: String
  public var connection: String
  public var truncated: Bool
  public var entries: [IndexEntry]

  public init(activation: String, connection: String, truncated: Bool, entries: [IndexEntry]) {
    self.activation = activation
    self.connection = connection
    self.truncated = truncated
    self.entries = entries
  }

  static func associatedData(activation: String) -> Data {
    Data("ardia.logins.index.v2\n\(activation)".utf8)
  }

  public func sealed(with key: SymmetricKey) -> Data? {
    guard let plain = try? JSONEncoder().encode(self),
          let box = try? AES.GCM.seal(plain, using: key, authenticating: Self.associatedData(activation: activation)),
          let combined = box.combined, combined.count <= Self.mostFileBytes
    else { return nil }
    return combined
  }

  public static func open(_ file: Data, state: LoginsState) -> LoginIndex? {
    guard file.count <= mostFileBytes, LoginRecords.digest(file) == state.digest,
          let box = try? AES.GCM.SealedBox(combined: file),
          let plain = try? AES.GCM.open(box, using: SymmetricKey(data: state.indexKey), authenticating: associatedData(activation: state.activation)),
          let index = try? JSONDecoder().decode(LoginIndex.self, from: plain)
    else { return nil }
    guard index.activation == state.activation, index.connection == state.connection, index.entries.count <= LoginRecords.mostLogins,
          index.entries.reduce(0, { $0 + $1.charge }) <= LoginRecords.mostLoginBytes, index.entries.allSatisfy(\.isWellFormed),
          OfferedLogins(entries: index.entries, truncated: index.truncated).content == state.content
    else { return nil }
    return index
  }
}
