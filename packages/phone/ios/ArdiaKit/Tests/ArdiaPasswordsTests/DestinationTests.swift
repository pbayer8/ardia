import CryptoKit
import Foundation
import Testing
@testable import ArdiaPasswords

@Suite struct DestinationTests {
  static let saved = "https://shop.example:8443"

  @Test func onlyTheExactHttpsOriginWithItsPortIsTheRequest() {
    #expect(RequestedOrigin.canonical("https://shop.example:8443/login?next=1") == Self.saved)
    #expect(RequestedOrigin.canonical("https://shop.example/login") == "https://shop.example")
    #expect(RequestedOrigin.canonical("https://shop.example:443/login") == "https://shop.example")
    #expect(RequestedOrigin.canonical("https://SHOP.example:8443/") == Self.saved)
    #expect(RequestedOrigin.canonical("https://shop.example.:8443/") == "https://shop.example.:8443")
  }

  @Test func round3_finding1_aWrittenPortThatIsNotOneTo65535RefusesTheRequest() {
    for page in ["https://shop.example:9223372036854775808/", "https://shop.example:18446744073709551617/login", "https://shop.example:0/", "https://shop.example:65536/", "https://shop.example:00443/", "https://shop.example:08443/", "https://shop.example:/", "https://shop.example:", "https://shop.example:-1/", "https://shop.example:44a/", "https://shop.example:+443/"] {
      #expect(RequestedOrigin.canonical(page) == nil, "\(page)")
    }
    #expect(RequestedOrigin.canonical("https://shop.example:65535/") == "https://shop.example:65535")
    #expect(RequestedOrigin.canonical("https://shop.example:1/") == "https://shop.example:1")
  }

  @Test func http_domainHints_userinfo_percentEncodedHost_andUnicodeGetNoRequestOrigin() {
    #expect(RequestedOrigin.canonical("") == nil)
    #expect(RequestedOrigin.canonical("http://shop.example:8443/login") == nil)
    #expect(RequestedOrigin.canonical("shop.example") == nil)
    #expect(RequestedOrigin.canonical("https://b\u{fc}cher.example/") == nil)
    #expect(RequestedOrigin.canonical("https://user@shop.example:8443/") == nil)
    #expect(RequestedOrigin.canonical("https://%73hop.example/") == nil)
  }

  @Test func round5_finding7_noIdentityRegistrySymbolsRemain() throws {
    let roots = ["packages/phone/ios", "apps/phone/ios/Ardia"].map { RepoFiles.root.appending(path: $0) }
    var found: [String] = []
    var unreadable: [String] = []
    var scanned = 0
    for root in roots {
      var isDirectory: ObjCBool = false
      try #require(FileManager.default.fileExists(atPath: root.path, isDirectory: &isDirectory) && isDirectory.boolValue, "\(root.path) is a folder")
      let walker = try #require(FileManager.default.enumerator(at: root, includingPropertiesForKeys: nil) { url, error in
        unreadable.append("\(url.path): \(error)")
        return true
      })
      while let url = walker.nextObject() as? URL {
        guard url.pathExtension == "swift", !url.path.contains("/Tests/") else { continue }
        let text = try String(contentsOf: url, encoding: .utf8)
        scanned += 1
        for symbol in ["IdentityRegistry", "replaceCredentialIdentities", "removeAllCredentialIdentities", "removeCredentialIdentities", "ArdiaLoginsRegisterIdentities", "ASPasswordCredentialIdentity("] where text.contains(symbol) {
          found.append("\(url.lastPathComponent): \(symbol)")
        }
      }
    }
    #expect(unreadable == [])
    #expect(scanned > 20, "the scan read the production sources")
    #expect(found == [])
  }
}
