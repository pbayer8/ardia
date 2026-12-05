import Foundation

public final class FillGate: @unchecked Sendable {
  private let lock = NSLock()
  private var attempt = 0
  private var ended = false

  public init() {}

  public var isEnded: Bool { lock.withLock { ended } }

  public func begin() -> Int? {
    lock.withLock {
      guard !ended else { return nil }
      attempt += 1
      return attempt
    }
  }

  public func cancel() {
    lock.withLock {
      ended = true
      attempt += 1
    }
  }

  public func claim(_ attempt: Int) -> Bool {
    lock.withLock {
      guard !ended, attempt == self.attempt else { return false }
      ended = true
      return true
    }
  }
}
