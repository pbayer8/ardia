import Foundation

public enum FillOutcome: Sendable, Equatable {
  case filled
  case refused(FillRefusal)
}
