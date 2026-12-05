import Foundation

public enum LoginOrigin {
  public static let longest = 300
  private static let scheme = "https://"

  public static func fillable(_ origin: String) -> Bool {
    guard origin.utf8.count <= longest, origin.hasPrefix(scheme) else { return false }
    guard origin.unicodeScalars.allSatisfy({ $0.value > 0x20 && $0.value < 0x7F }) else { return false }
    let authority = origin.dropFirst(scheme.count)
    let host: Substring
    let port: Substring?
    if let colon = authority.firstIndex(of: ":") {
      host = authority[..<colon]
      port = authority[authority.index(after: colon)...]
    } else {
      host = authority
      port = nil
    }
    guard (1...253).contains(host.utf8.count), !host.contains(where: { "/:@".contains($0) }) else { return false }
    if let port, !isPort(port) { return false }
    let labels = (host.hasSuffix(".") ? host.dropLast() : host).split(separator: ".", omittingEmptySubsequences: false)
    guard let last = labels.last, labels.allSatisfy(isHostLabel) else { return false }
    if last.allSatisfy(\.isASCIIDigit) || (last.hasPrefix("0x") && last.dropFirst(2).allSatisfy(\.isHexDigit)) {
      guard isDottedQuad(host) else { return false }
    }
    return roundTrips(origin, host: host, port: port)
  }

  public static func host(of origin: String) -> String? {
    guard fillable(origin) else { return nil }
    let authority = origin.dropFirst(scheme.count)
    let host = authority.split(separator: ":", maxSplits: 1).first.map(String.init) ?? ""
    return host.hasSuffix(".") ? String(host.dropLast()) : host
  }

  private static func isPort(_ port: Substring) -> Bool {
    guard (1...5).contains(port.count), port.allSatisfy(\.isASCIIDigit), port.first != "0", let value = Int(port) else { return false }
    return value <= 65535 && value != 443
  }

  private static func isHostLabel(_ label: Substring) -> Bool {
    guard (1...63).contains(label.count), let first = label.first, let last = label.last else { return false }
    let allowed: (Character) -> Bool = { $0.isASCII && ($0.isLowercase || $0.isASCIIDigit || $0 == "_" || $0 == "-") }
    return label.allSatisfy(allowed) && first != "-" && last != "-"
  }

  private static func isDottedQuad(_ host: Substring) -> Bool {
    let parts = host.split(separator: ".", omittingEmptySubsequences: false)
    guard parts.count == 4 else { return false }
    return parts.allSatisfy { part in
      guard (1...3).contains(part.count), part.allSatisfy(\.isASCIIDigit), part == "0" || part.first != "0", let value = Int(part) else { return false }
      return value <= 255
    }
  }

  private static func roundTrips(_ origin: String, host: Substring, port: Substring?) -> Bool {
    guard let parts = URLComponents(string: origin), parts.scheme == "https", parts.user == nil, parts.password == nil,
          parts.path.isEmpty, parts.query == nil, parts.fragment == nil, parts.encodedHost == String(host),
          parts.port == port.flatMap({ Int($0) }), parts.string == origin
    else { return false }
    guard let url = URL(string: origin), url.absoluteString == origin, url.host(percentEncoded: true) == String(host) else { return false }
    return true
  }
}

extension Character {
  fileprivate var isASCIIDigit: Bool { isASCII && isNumber }
}
