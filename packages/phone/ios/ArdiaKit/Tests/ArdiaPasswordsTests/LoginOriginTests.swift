import CryptoKit
import Foundation
import Testing
@testable import ArdiaPasswords

@Suite struct LoginOriginTests {
  static let fine = ["https://shop.example", "https://shop.example:8443", "https://a.b-c.shop.example", "https://xn--bcher-kva.example", "https://my_host.example", "https://shop.example.", "https://192.168.1.10", "https://192.168.1.10:8443", "https://localhost", "https://shop.0xg", "https://0xcafe.example", "https://a.0x-ray"]

  static let refused = [
    "http://shop.example", "https://shop.example/", "https://shop.example:443", "https://shop.example:0", "https://shop.example:65536", "https://shop.example:08443",
    "https://Shop.example", "https://user@shop.example", "https://user:pass@shop.example", "https://shop.example?next=https://evil.example", "https://shop.example#frag",
    "https://shop.example\\evil.example", "https://shop.example\u{0}.evil.example", "https://shop%2eexample", "https://b\u{fc}cher.example", "https://shop..example",
    "https://-shop.example", "https://shop-.example", "https://.shop.example", "https://[::1]", "https://2130706433", "https://0x7f.0.0.1", "https://a.0x", "https://a.0x1f",
    "https://a.0XFF", "https://127.1", "https://127.0.0.01", "https://256.1.1.1", "https://1.2.3.4.5", "https://shop.example\n", " https://shop.example", "https://", "https://:8443",
    "ftp://shop.example", "javascript:alert(1)", "https://\(String(repeating: "a", count: 64)).example", "https://\(Array(repeating: "a", count: 130).joined(separator: "."))",
  ]

  @Test func takesTheSameOriginsAsTheCompanionView() {
    #expect(Self.fine.filter { !LoginOrigin.fillable($0) } == [])
    #expect(Self.refused.filter { LoginOrigin.fillable($0) } == [])
  }

  @Test func noSharedHostileInputBecomesAnOrigin() {
    var tried = 0
    for hostile in HostileCorpus.strings {
      for candidate in [hostile, "https://\(hostile)", "https://shop.example\(hostile)", "https://\(hostile).example", "https://shop.example:\(hostile)", "\(hostile)https://shop.example"] {
        tried += 1
        if LoginOrigin.fillable(candidate), !["https://shop.example"].contains(candidate) {
          #expect(candidate.unicodeScalars.allSatisfy { $0.value > 0x20 && $0.value < 0x7F }, "\(candidate.debugDescription)")
          #expect(URLComponents(string: candidate)?.string == candidate)
        }
      }
    }
    #expect(tried > 300)
    #expect(LoginOrigin.fillable("https://shop.example") && LoginOrigin.fillable("https://shop.example:8443"), "the guard still admits a plain origin")
  }
}
