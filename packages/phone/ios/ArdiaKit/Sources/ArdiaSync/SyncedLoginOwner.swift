import Foundation

public struct SyncedLoginOwner: Codable, Equatable, Hashable, Sendable {
  public var owner: String
  public var logins: [SyncedLogin]

  public init(owner: String, logins: [SyncedLogin]) {
    self.owner = owner
    self.logins = logins
  }
}
