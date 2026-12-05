import CryptoKit
import Foundation

public struct SyncedLoginInput: Sendable, Equatable {
  public var origin: String
  public var username: String
  public var sealed: String

  public init(origin: String, username: String, sealed: String) {
    self.origin = origin
    self.username = username
    self.sealed = sealed
  }
}
