import Foundation

public struct KeyTag: Codable, Sendable, Equatable {
  public var activation: String
  public var connection: String

  public init(activation: String, connection: String) {
    self.activation = activation
    self.connection = connection
  }
}
