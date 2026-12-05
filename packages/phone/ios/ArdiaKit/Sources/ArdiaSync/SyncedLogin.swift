import Foundation

public struct SyncedLogin: Codable, Equatable, Hashable, Sendable {
  public var origin: String
  public var username: String
  public var sealed: String

  public init(origin: String, username: String, sealed: String) {
    self.origin = origin
    self.username = username
    self.sealed = sealed
  }
}
