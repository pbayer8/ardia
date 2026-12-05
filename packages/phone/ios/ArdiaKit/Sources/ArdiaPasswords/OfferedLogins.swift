import CryptoKit
import Foundation

public struct OfferedLogins: Sendable, Equatable {
  public var entries: [IndexEntry]
  public var truncated: Bool

  public init(entries: [IndexEntry], truncated: Bool) {
    self.entries = entries
    self.truncated = truncated
  }

  public var content: String {
    let encoder = JSONEncoder()
    encoder.outputFormatting = [.sortedKeys]
    return LoginRecords.digest((try? encoder.encode(LoginIndex.Content(truncated: truncated, entries: entries))) ?? Data())
  }
}
