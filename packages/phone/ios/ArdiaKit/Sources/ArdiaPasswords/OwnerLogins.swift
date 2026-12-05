import CryptoKit
import Foundation

public struct OwnerLogins: Sendable, Equatable {
  public var owner: String
  public var ownerName: String
  public var logins: [SyncedLoginInput]

  public init(owner: String, ownerName: String, logins: [SyncedLoginInput]) {
    self.owner = owner
    self.ownerName = ownerName
    self.logins = logins
  }
}
