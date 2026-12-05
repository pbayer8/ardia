import CryptoKit
import Foundation

public enum ProviderState: String, Sendable, Equatable, CaseIterable {
  case on
  case off
  case unknown
}
