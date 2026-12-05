import CryptoKit
import Foundation

public enum RevokeOutcome: String, Sendable, Equatable {
  case removed
  case denied
  case pending
  case failed
}
