import CryptoKit
import Foundation
import Testing
@testable import ArdiaPasswords

@Suite struct FillGateTests {
  @Test func aCancelledOrFinishedAttemptCanNeverClaimTheHandoff() {
    let gate = FillGate()
    let attempt = gate.begin()!
    gate.cancel()
    #expect(!gate.claim(attempt))
    #expect(gate.begin() == nil)
    let once = FillGate()
    let first = once.begin()!
    #expect(once.claim(first))
    #expect(!once.claim(first))
  }
}
