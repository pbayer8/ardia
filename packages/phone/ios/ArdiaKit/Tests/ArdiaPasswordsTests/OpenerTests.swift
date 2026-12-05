import CryptoKit
import Foundation
import Testing
@testable import ArdiaPasswords

@Suite struct OpenerTests {
  @Test func aSealOpensOnlyWithItsOwnKeyOriginAndUsername() throws {
    let sealed = TestSealer.seal("pw", origin: "https://shop.example", username: "ada")
    #expect(try SealedPassword.open(sealed, origin: "https://shop.example", username: "ada", key: TestSealer.key) == "pw")
    #expect(throws: SealedPassword.Failure.authentication) { try SealedPassword.open(sealed, origin: "https://shop.example:8443", username: "ada", key: TestSealer.key) }
    #expect(throws: SealedPassword.Failure.authentication) { try SealedPassword.open(sealed, origin: "https://shop.example", username: "bo", key: TestSealer.key) }
    #expect(throws: SealedPassword.Failure.authentication) { try SealedPassword.open(sealed, origin: "https://shop.example", username: "ada", key: Data(repeating: 1, count: 32)) }
    #expect(throws: SealedPassword.Failure.format) { try SealedPassword.open(sealed, origin: "https://shop.example", username: "ada", key: Data(count: 31)) }
    #expect(throws: SealedPassword.Failure.format) { try SealedPassword.open(String(repeating: "A", count: LoginRecords.longestSealed + 4), origin: "https://shop.example", username: "ada", key: TestSealer.key) }
  }
}
