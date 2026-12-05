import Dispatch
import Testing

final class QueueTaskExecutor: TaskExecutor {
  static let shared = QueueTaskExecutor()
  private let queue = DispatchQueue(label: "com.ardia.browser.ios.tests.off-pool", qos: .userInitiated, attributes: .concurrent)

  func enqueue(_ job: consuming ExecutorJob) {
    let job = UnownedJob(job)
    let executor = asUnownedTaskExecutor()
    queue.async { job.runSynchronously(on: executor) }
  }
}

struct OffPoolTrait: SuiteTrait, TestTrait, TestScoping {
  var isRecursive: Bool { true }

  func scopeProvider(for test: Test, testCase: Test.Case?) -> OffPoolTrait? {
    testCase == nil ? nil : self
  }

  func provideScope(for test: Test, testCase: Test.Case?, performing function: @Sendable () async throws -> Void) async throws {
    try await withTaskExecutorPreference(QueueTaskExecutor.shared) {
      try await function()
    }
  }
}

extension Trait where Self == OffPoolTrait {
  static var offPool: Self { OffPoolTrait() }
}
