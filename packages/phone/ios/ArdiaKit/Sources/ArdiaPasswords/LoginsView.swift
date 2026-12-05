import CryptoKit
import Foundation

public enum LoginsView: Sendable, Equatable {
  case unread
  case current(OfferedLogins)
}
