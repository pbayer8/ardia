import Foundation

enum DeadlineRace {
  static func value<Value: Sendable>(of work: Task<Value, Never>, until elapsed: @escaping @Sendable () async -> Void) async -> Value? {
    let race = Race()
    return await withCheckedContinuation { (continuation: CheckedContinuation<Value?, Never>) in
      let timer = Task {
        await elapsed()
        if !Task.isCancelled, race.claim() { continuation.resume(returning: nil) }
      }
      Task {
        let value = await work.value
        timer.cancel()
        if race.claim() { continuation.resume(returning: value) }
      }
    }
  }

  private final class Race: @unchecked Sendable {
    private let lock = NSLock()
    private var done = false

    func claim() -> Bool {
      lock.withLock {
        guard !done else { return false }
        done = true
        return true
      }
    }
  }
}
