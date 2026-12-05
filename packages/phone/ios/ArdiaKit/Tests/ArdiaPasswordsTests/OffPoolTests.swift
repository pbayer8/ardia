import Dispatch
import Testing

@Suite(.offPool) struct OffPoolTests {
  static func queueLabel() -> String { String(cString: __dispatch_queue_get_label(nil)) }

  @Test func aSynchronousTestRunsOnTheTestQueueAndNotTheCooperativePool() {
    #expect(Self.queueLabel() == "com.ardia.browser.ios.tests.off-pool")
  }

  @Test func anAsyncTestStaysOnTheTestQueueAcrossASuspension() async throws {
    try await Task.sleep(for: .milliseconds(1))
    #expect(Self.queueLabel() == "com.ardia.browser.ios.tests.off-pool")
  }
}

@Suite struct PoolTests {
  @Test func aTestWithoutTheTraitRunsOnTheCooperativePool() {
    #expect(OffPoolTests.queueLabel().hasSuffix(".cooperative"))
  }
}
