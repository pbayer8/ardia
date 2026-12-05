import CryptoKit
import Foundation
import Testing
@testable import ArdiaPasswords

final class HeldLock: @unchecked Sendable {
  fileprivate let letGo = DispatchSemaphore(value: 0)

  func release() {
    letGo.signal()
  }
}

func holdLock(_ lock: VaultLock, events: EventLog, label: String = "extension", sourceLocation: SourceLocation = #_sourceLocation) async -> HeldLock {
  let held = HeldLock()
  Thread {
    _ = lock.held(within: 60) {
      events.add("\(label) holds")
      held.letGo.wait()
      events.add("\(label) done")
    }
  }.start()
  await Checkpoint.reached("\(label) holds the lock", sourceLocation: sourceLocation) { events.index("\(label) holds") != nil }
  return held
}
