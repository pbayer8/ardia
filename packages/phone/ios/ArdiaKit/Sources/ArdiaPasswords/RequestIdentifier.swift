import Foundation

public struct RequestIdentifier: Sendable, Equatable {
  public var identifier: String
  public var isURL: Bool

  public init(identifier: String, isURL: Bool) {
    self.identifier = identifier
    self.isURL = isURL
  }
}
