import CryptoKit
import Foundation

public struct LoginsConnection: Sendable, Equatable {
  public var id: String?
  public var serial: Int

  public init(id: String?, serial: Int) {
    self.id = id
    self.serial = serial
  }
}
