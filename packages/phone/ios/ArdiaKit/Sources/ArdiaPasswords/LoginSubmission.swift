import Foundation

public final class LoginSubmission {
  public let field: String
  public let username: String
  private var password: Data

  init(field: String, username: String, password: Data) {
    self.field = field
    self.username = username
    self.password = password
  }

  deinit {
    VaultSecrets.wipe(&password)
  }

  public var isWiped: Bool { password.isEmpty }

  public func passwordText() -> String? {
    password.isEmpty ? nil : String(decoding: password, as: UTF8.self)
  }

  public func wipe() {
    VaultSecrets.wipe(&password)
  }
}

public enum SubmissionReport {
  case submitted(armed: String, LoginSubmission)
  case gone(armed: String, field: String)

  public static let longestPassword = 4096
  public static let longestUsername = 512

  public static func armed(_ body: Any?) -> String? {
    guard let fields = body as? [String: Any], let armed = fields["armed"] as? String, isToken(armed) else { return nil }
    return armed
  }

  public static func parse(_ body: Any?) -> SubmissionReport? {
    guard let fields = body as? [String: Any], let kind = fields["kind"] as? String, let armed = armed(body),
          let field = fields["field"] as? String, isToken(field)
    else { return nil }
    switch kind {
    case "gone":
      return fields.count == 3 ? .gone(armed: armed, field: field) : nil
    case "submit":
      guard fields.count == 5, let username = wellFormed(fields["username"], longest: longestUsername), let password = wellFormed(fields["password"], longest: longestPassword),
            !password.isEmpty, password.utf8.count <= SealedPassword.longestPassword, LoginRecords.usernameFits(username)
      else { return nil }
      return .submitted(armed: armed, LoginSubmission(field: field, username: username, password: Data(password.utf8)))
    default:
      return nil
    }
  }

  public static func isToken(_ text: String) -> Bool {
    text.utf8.count == 32 && text.utf8.allSatisfy { (0x30...0x39).contains($0) || (0x61...0x66).contains($0) }
  }

  static func wellFormed(_ value: Any?, longest: Int) -> String? {
    guard let raw = value as? NSString, raw.length <= longest else { return nil }
    var units = [unichar](repeating: 0, count: raw.length)
    raw.getCharacters(&units, range: NSRange(location: 0, length: raw.length))
    let text = String(decoding: units, as: UTF16.self)
    return text.utf16.elementsEqual(units) ? text : nil
  }
}
