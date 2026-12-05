import Foundation

public struct LoginPick: Sendable, Equatable {
  public var activation: String
  public var id: String
  public var origin: String
  public var username: String

  public init(activation: String, id: String, origin: String, username: String) {
    self.activation = activation
    self.id = id
    self.origin = origin
    self.username = username
  }
}
