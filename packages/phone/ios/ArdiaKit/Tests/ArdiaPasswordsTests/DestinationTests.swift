import CryptoKit
import Foundation
import Testing
@testable import ArdiaPasswords

@Suite struct DestinationTests {
  static let saved = "https://shop.example:8443"

  static func origin(_ identifiers: [(String, Bool)]) -> String? {
    RequestedOrigin.of(identifiers.map { RequestIdentifier(identifier: $0.0, isURL: $0.1) })
  }

  @Test func onlyTheExactHttpsOriginWithItsPortIsTheRequest() {
    #expect(Self.origin([("https://shop.example:8443/login?next=1", true)]) == Self.saved)
    #expect(Self.origin([("https://shop.example/login", true)]) == "https://shop.example")
    #expect(Self.origin([("https://shop.example:443/login", true)]) == "https://shop.example")
    #expect(Self.origin([("https://SHOP.example:8443/", true)]) == Self.saved)
    #expect(Self.origin([("https://shop.example.:8443/", true)]) == "https://shop.example.:8443")
  }

  @Test func round3_finding1_aWrittenPortThatIsNotOneTo65535RefusesTheRequest() {
    for page in ["https://shop.example:9223372036854775808/", "https://shop.example:18446744073709551617/login", "https://shop.example:0/", "https://shop.example:65536/", "https://shop.example:00443/", "https://shop.example:08443/", "https://shop.example:/", "https://shop.example:", "https://shop.example:-1/", "https://shop.example:44a/", "https://shop.example:+443/"] {
      #expect(Self.origin([(page, true)]) == nil, "\(page)")
    }
    #expect(Self.origin([("https://shop.example:65535/", true)]) == "https://shop.example:65535")
    #expect(Self.origin([("https://shop.example:1/", true)]) == "https://shop.example:1")
  }

  @Test func review2_aDomainHintBesideAURLIsIgnoredAndTheURLDecides() {
    #expect(Self.origin([("https://shop.example:8443/login", true), ("shop.example", false)]) == "https://shop.example:8443")
    #expect(Self.origin([("shop.example", false), ("https://shop.example:8443/login", true)]) == "https://shop.example:8443", "the order of the identifiers doesn't matter")
    #expect(Self.origin([("evil.example", false), ("https://shop.example/", true), ("other.example", false)]) == "https://shop.example", "a domain hint never adds an origin")
    #expect(Self.origin([("shop.example", false)]) == nil && Self.origin([("shop.example", false), ("news.example", false)]) == nil, "domain hints alone give no origin")
    #expect(Self.origin([("https://shop.example/", true), ("shop.example", false), ("https://evil.example/", true)]) == nil, "two URL origins are still refused")
    #expect(Self.origin([("https://shop.example/", true), ("shop.example", false), ("http://shop.example/", true)]) == nil, "an unusable URL identifier still refuses the request")
  }

  @Test func http_domainHints_emptyLists_mixedOrigins_andUnicodeGetNoRequestOrigin() {
    #expect(Self.origin([]) == nil)
    #expect(Self.origin([("http://shop.example:8443/login", true)]) == nil)
    #expect(Self.origin([("shop.example", false)]) == nil)
    #expect(Self.origin([("https://shop.example:8443/", true), ("https://evil.example/", true)]) == nil)
    #expect(Self.origin([("https://b\u{fc}cher.example/", true)]) == nil)
    #expect(Self.origin([("b\u{fc}cher.example", false)]) == nil)
    #expect(Self.origin([("https://user@shop.example:8443/", true)]) == nil)
    #expect(Self.origin([("https://%73hop.example/", true)]) == nil)
    #expect(Self.origin(Array(repeating: ("https://shop.example:8443/", true), count: RequestedOrigin.mostIdentifiers + 1)) == nil)
  }

}
