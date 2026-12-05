import CryptoKit
import Foundation

public enum SealedPassword {
  public enum Failure: Error, Equatable {
    case format
    case authentication
  }

  static let version: UInt8 = 1
  static let shortestSeal = 1 + 12 + 16 + 4
  static let magic = Data("NNS1".utf8)
  public static let longestPassword = 4096

  static func associatedData(origin: String, username: String) -> Data {
    let origin = Data(origin.utf8)
    return magic + Data("password/".utf8) + withUnsafeBytes(of: UInt32(origin.count).bigEndian) { Data($0) } + origin + Data(username.utf8)
  }

  public static func open(_ sealed: String, origin: String, username: String, key: Data) throws -> String {
    guard key.count == 32, sealed.utf8.count <= LoginRecords.longestSealed, origin.utf8.count <= LoginOrigin.longest, username.utf8.count <= LoginRecords.longestUsername,
          var data = Data(base64Encoded: sealed), data.count >= shortestSeal, data.first == version
    else { throw Failure.format }
    defer { VaultSecrets.wipe(&data) }
    let body = data.dropFirst()
    var plain: Data
    do {
      let box = try AES.GCM.SealedBox(nonce: AES.GCM.Nonce(data: body.prefix(12)), ciphertext: body.dropFirst(12).dropLast(16), tag: body.suffix(16))
      plain = try AES.GCM.open(box, using: SymmetricKey(data: key), authenticating: associatedData(origin: origin, username: username))
    } catch {
      throw Failure.authentication
    }
    defer { VaultSecrets.wipe(&plain) }
    let length = plain.prefix(4).reduce(0) { $0 << 8 | Int($1) }
    guard length <= plain.count - 4 else { throw Failure.format }
    let text = plain.withUnsafeBytes { raw in String(bytes: raw[4..<(4 + length)], encoding: .utf8) }
    guard let password = text else { throw Failure.format }
    guard !password.isEmpty, password.utf8.count <= longestPassword else { throw Failure.format }
    return password
  }
}
