import CryptoKit
import Foundation

public enum LoginRecords {
  public static let mostLogins = 5000
  public static let mostLoginBytes = 4 << 20
  public static let mostOwners = 256
  public static let longestUsername = 512
  public static let longestSealed = 8192
  public static let longestOwner = 64
  public static let longestProfileNameBytes = 192
  public static let longestProfileEscapedBytes = 384
  public static let longestConnection = 128
  public static let rowOverhead = 640
  public static let indexHeaderBytes = 1024
  public static let mostIndexBytes = mostLoginBytes + mostLogins * rowOverhead + indexHeaderBytes

  public static func escapedBytes(_ text: String) -> Int {
    var bytes = 0
    for scalar in text.unicodeScalars {
      switch scalar.value {
      case 0x22, 0x5C, 0x2F: bytes += 2
      case 0..<0x20, 0x2028, 0x2029: bytes += 6
      default: bytes += UTF8.width(scalar)
      }
    }
    return bytes
  }

  public static func offered(_ owners: [OwnerLogins], truncated viewTruncated: Bool = false) -> OfferedLogins {
    var entries: [IndexEntry] = []
    var seen = Set<String>()
    var bytes = 0
    var truncated = viewTruncated
    var owned = Set<String>()
    var contributing = 0
    for owner in owners where isOwner(owner.owner) && owned.insert(owner.owner).inserted {
      let name = displayName(owner.ownerName)
      var contributed = false
      for login in owner.logins {
        let entry = IndexEntry(id: recordId(owner: owner.owner, origin: login.origin, username: login.username), owner: owner.owner, profile: name, origin: login.origin, username: login.username, sealed: login.sealed)
        guard entry.isWellFormed, seen.insert(entry.id).inserted else { continue }
        guard entries.count < mostLogins, bytes + entry.charge <= mostLoginBytes, contributed || contributing < mostOwners else {
          truncated = true
          continue
        }
        if !contributed {
          contributed = true
          contributing += 1
        }
        bytes += entry.charge
        entries.append(entry)
      }
    }
    return OfferedLogins(entries: entries, truncated: truncated)
  }

  static func digest(_ data: Data) -> String {
    SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
  }

  public static func recordId(owner: String, origin: String, username: String) -> String {
    var bytes = Data("ardia.login.v1".utf8)
    for part in [owner, "pws:\(origin)\n\(username)"] {
      bytes.append(0)
      bytes.append(Data(part.utf8))
    }
    return digest(bytes)
  }

  public static func isRecordId(_ text: String) -> Bool {
    text.utf8.count == 64 && text.utf8.allSatisfy { (0x30...0x39).contains($0) || (0x61...0x66).contains($0) }
  }

  public static func isOwner(_ owner: String) -> Bool {
    (1...longestOwner).contains(owner.utf8.count) && owner.utf8.allSatisfy { (0x30...0x39).contains($0) || (0x61...0x7A).contains($0) || (0x41...0x5A).contains($0) || $0 == 0x2D || $0 == 0x5F }
  }

  public static func isSeal(_ text: String) -> Bool {
    let bytes = text.utf8
    guard (4...longestSealed).contains(bytes.count), bytes.count % 4 == 0 else { return false }
    let padding = bytes.reversed().prefix { $0 == 0x3D }.count
    guard padding <= 2, bytes.dropLast(padding).allSatisfy({ (0x41...0x5A).contains($0) || (0x61...0x7A).contains($0) || (0x30...0x39).contains($0) || $0 == 0x2B || $0 == 0x2F }),
          let decoded = Data(base64Encoded: text)
    else { return false }
    return decoded.count >= SealedPassword.shortestSeal && decoded.first == SealedPassword.version
  }

  public static func isConnection(_ text: String) -> Bool {
    (1...longestConnection).contains(text.utf8.count) && text.utf8.allSatisfy { (0x21...0x7E).contains($0) }
  }

  public static func usernameFits(_ username: String) -> Bool {
    escapedBytes(username) <= longestUsername && !username.unicodeScalars.contains(where: isRefusedScalar)
  }

  public static func displayName(_ name: String) -> String {
    let kept = String(String.UnicodeScalarView(name.unicodeScalars.map { isRefusedScalar($0) ? " " : $0 }))
    let words = kept.split(whereSeparator: \.isWhitespace).joined(separator: " ")
    guard !words.isEmpty else { return "Profile" }
    var out = ""
    for character in words {
      guard out.utf8.count + String(character).utf8.count <= longestProfileNameBytes else { break }
      out.append(character)
    }
    return out.isEmpty ? "Profile" : out
  }

  static func isRefusedScalar(_ scalar: Unicode.Scalar) -> Bool {
    if scalar.value == 0x200D { return false }
    switch scalar.properties.generalCategory {
    case .control, .format, .lineSeparator, .paragraphSeparator, .surrogate, .privateUse, .unassigned: return true
    default: return false
    }
  }
}
