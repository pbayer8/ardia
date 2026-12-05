import CryptoKit
import Foundation
import JavaScriptCore
@testable import ArdiaPasswords

enum TestSealer {
  static let key = Data((0..<32).map { UInt8($0 * 7 & 0xFF) })

  static func seal(_ password: String, origin: String, username: String, key: Data = key) -> String {
    let payload = Data(password.utf8)
    var plain = withUnsafeBytes(of: UInt32(payload.count).bigEndian) { Data($0) } + payload
    plain.append(Data(count: (32 - plain.count % 32) % 32))
    let nonce = try! AES.GCM.Nonce(data: Data(SHA256.hash(data: Data("\(origin)\n\(username)\n\(password)".utf8))).prefix(12))
    let box = try! AES.GCM.seal(plain, using: SymmetricKey(data: key), nonce: nonce, authenticating: SealedPassword.associatedData(origin: origin, username: username))
    return (Data([1]) + box.nonce + box.ciphertext + box.tag).base64EncodedString()
  }
}
