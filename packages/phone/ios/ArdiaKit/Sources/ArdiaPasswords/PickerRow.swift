import Foundation

public struct PickerRow: Sendable, Equatable, Identifiable {
  public var pick: LoginPick
  public var profile: String

  public var id: String { pick.id }
  public var username: String { pick.username }
  public var origin: String { pick.origin }
}
