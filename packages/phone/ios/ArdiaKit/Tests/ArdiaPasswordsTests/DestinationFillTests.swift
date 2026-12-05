import CryptoKit
import Foundation
import Testing
@testable import ArdiaPasswords

@Suite struct DestinationFillTests {
  @Test func theHandoffRefusesEveryOtherDestination() async throws {
    let kit = Kit()
    await kit.pass(Kit.view([("https://shop.example:8443", "ada", "pw"), ("https://shop.example.", "dot", "pw2")]))
    let pick = try #require(kit.pick("https://shop.example:8443", "ada"))
    func origin(_ page: String) -> String? { RequestedOrigin.of([RequestIdentifier(identifier: page, isURL: true)]) }
    let requested = try #require(origin("https://shop.example:8443/login"))
    #expect(await kit.fill(pick, request: requested).0 == .filled)
    #expect(LoginsFill.complete(pick, requestOrigin: requested, context: NSObject(), store: kit.store, files: kit.files, lock: kit.lock, expectedContent: "different-folder") { _, _ in
      Issue.record("A shelf from another sync view reached the page")
      return true
    } == .refused(.stale))
    for page in ["https://shop.example/login", "https://shop.example:9443/login", "https://login.shop.example:8443/", "https://example:8443/", "https://other.example:8443/", "https://shop.example.:8443/", "https://shop.example:9223372036854775808/", "https://shop.example:/", "http://shop.example:8443/"] {
      #expect(await kit.fill(pick, request: origin(page) ?? "none").0 == .refused(.origin), "\(page)")
    }
    #expect(await kit.fill(try #require(kit.pick("https://shop.example.", "dot")), request: "https://shop.example").0 == .refused(.origin))
  }

  @Test func thePickerListsOnlyExactMatchesAndCarriesNoSeals() async throws {
    let kit = Kit()
    await kit.pass(Kit.view([("https://shop.example:8443", "ada", "a"), ("https://shop.example", "bo", "b"), ("https://login.shop.example:8443", "cy", "c")]))
    #expect(LoginPicker.rows(shelf: kit.shelf, requestOrigin: "https://shop.example:8443").map(\.username) == ["ada"])
    #expect(LoginPicker.rows(shelf: kit.shelf, requestOrigin: "https://shop.example.com:8443").isEmpty)
    #expect(LoginPicker.rows(shelf: kit.shelf, requestOrigin: nil).isEmpty)
    #expect(LoginPicker.rows(shelf: nil, requestOrigin: "https://shop.example:8443").isEmpty)
  }

  @Test func aFillWaitsForTheLockAndIsRefusedIfItCantTakeIt() async throws {
    let kit = Kit()
    await kit.pass(Kit.view([("https://shop.example", "ada", "pw")]))
    let pick = try #require(kit.pick("https://shop.example", "ada"))
    let other = await holdLock(kit.lock, events: kit.events)
    defer { other.release() }
    #expect(await kit.fill(pick, lockWait: 0.05).0 == .refused(.lockBusy))
  }
}
