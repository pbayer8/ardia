import CryptoKit
import Foundation

public struct IndexEntry: Codable, Sendable, Equatable, Hashable {
  public var id: String
  public var owner: String
  public var profile: String
  public var origin: String
  public var username: String
  public var sealed: String

  public init(id: String, owner: String, profile: String, origin: String, username: String, sealed: String) {
    self.id = id
    self.owner = owner
    self.profile = profile
    self.origin = origin
    self.username = username
    self.sealed = sealed
  }

  public var charge: Int { LoginRecords.escapedBytes(origin) + LoginRecords.escapedBytes(username) + LoginRecords.escapedBytes(sealed) }

  public var isWellFormed: Bool {
    LoginRecords.isRecordId(id) && LoginRecords.isOwner(owner) && LoginOrigin.fillable(origin) && LoginRecords.usernameFits(username)
      && !profile.isEmpty && profile.utf8.count <= LoginRecords.longestProfileNameBytes && LoginRecords.escapedBytes(profile) <= LoginRecords.longestProfileEscapedBytes
      && LoginRecords.isSeal(sealed)
      && id == LoginRecords.recordId(owner: owner, origin: origin, username: username)
  }
}
