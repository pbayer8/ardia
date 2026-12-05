import Foundation

public struct StoreFailure: Error, Equatable {
  public let status: Int32

  public init(_ status: Int32) {
    self.status = status
  }
}
