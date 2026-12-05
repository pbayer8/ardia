import Foundation

public enum FillRefusal: String, Sendable, Equatable {
  case origin
  case key
  case cancelled
  case lockBusy
  case off
  case stale
  case open
  case claimed
}
