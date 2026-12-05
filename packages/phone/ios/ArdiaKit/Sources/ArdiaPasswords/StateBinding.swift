import CryptoKit
import Foundation

public enum StateBinding: Sendable, Equatable {
  case none
  case bound(connection: String, content: String)
  case unavailable
  case malformed
}
