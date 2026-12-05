import CryptoKit
import Foundation

public struct LoginsStatus: Sendable, Equatable {
  public var provider: ProviderState
  public var leftOnPhone: Bool
  public var count: Int

  public init(provider: ProviderState, leftOnPhone: Bool, count: Int) {
    self.provider = provider
    self.leftOnPhone = leftOnPhone
    self.count = count
  }

  @MainActor
  public static func sample(_ publisher: LoginsPublisher, provider: @MainActor (Int) async -> ProviderState) async -> LoginsStatus {
    let state = await provider(publisher.currentEpoch)
    let left = await publisher.leftOnPhone
    let count = state == .on ? await publisher.publishedCount() : 0
    return LoginsStatus(provider: state, leftOnPhone: left, count: count)
  }
}
