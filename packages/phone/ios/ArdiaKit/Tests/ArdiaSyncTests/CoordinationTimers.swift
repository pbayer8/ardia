import ArdiaSyncCore
import Foundation

final class CoordinationTimers: @unchecked Sendable {
  private let lock = NSLock()
  private var armed: [TimeInterval] = []

  var delays: [TimeInterval] { lock.withLock { armed } }

  func forget() {
    lock.withLock { armed = [] }
  }

  var schedule: SyncCoordination.Schedule {
    { [self] delay, work in
      lock.withLock { armed.append(delay) }
      SyncCoordination.afterDelay(delay, work)
    }
  }
}
