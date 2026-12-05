import Foundation

public enum StoreRead<Value: Sendable>: Sendable {
  case missing
  case value(Value)
  case unavailable
  case malformed
}
