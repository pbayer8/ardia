import CryptoKit
import Foundation

public struct LoginsInputs: Sendable, Equatable {
  public var provider: ProviderState
  public var connection: LoginsConnection
  public var view: LoginsView

  public init(provider: ProviderState, connection: LoginsConnection, view: LoginsView) {
    self.provider = provider
    self.connection = connection
    self.view = view
  }
}
