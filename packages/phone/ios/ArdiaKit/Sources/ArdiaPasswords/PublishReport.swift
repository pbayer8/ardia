import CryptoKit
import Foundation

public struct PublishReport: Sendable, Equatable {
  public var decision: PublishDecision?
  public var revoke: RevokeOutcome?
  public var published = 0
  public var storeFailed = 0
  public var superseded = false
  public var stale = false
  public var lockBusy = false
  public var leftOnPhone = false

  public init(decision: PublishDecision? = nil) {
    self.decision = decision
  }
}
