import CryptoKit
import Foundation

public enum PublishDecision: String, Sendable, Equatable {
  case revoke
  case hold
  case activate
  case replace
}
