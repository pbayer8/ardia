import Foundation

public struct AutoFillCounts: Sendable {
  public enum Field: String, CaseIterable, Sendable {
    case fillsSuggestion = "autofill_fills_suggestion"
    case fillsList = "autofill_fills_list"
    case authCancelled = "autofill_auth_cancelled"
    case authFailed = "autofill_auth_failed"
    case openFailed = "passwords_open_failed"
  }

  public static let appGroup = "group.com.ardia.browser.ios"
  public static let mostPerField = 1000
  static let windowFile = "consent-window"

  public let directory: URL

  public init(directory: URL) {
    self.directory = directory
  }

  public static var shared: AutoFillCounts? {
    FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: appGroup).map { AutoFillCounts(directory: $0.appending(path: "AutoFillCounts", directoryHint: .isDirectory)) }
  }

  public func setWindow(_ window: Int?) {
    let manager = FileManager.default
    let url = directory.appending(path: Self.windowFile)
    guard let window, window > 0 else {
      try? manager.removeItem(at: url)
      return
    }
    try? manager.createDirectory(at: directory, withIntermediateDirectories: true)
    try? Data(String(window).utf8).write(to: url, options: .atomic)
  }

  public func window() -> Int? {
    guard let data = RegularFile.read(directory.appending(path: Self.windowFile), limit: 20),
          let window = Int(String(decoding: data, as: UTF8.self)), window > 0
    else { return nil }
    return window
  }

  public func add(_ field: Field, window: Int?) {
    guard let window, window > 0 else { return }
    let manager = FileManager.default
    let prefix = "\(field.rawValue).\(window)."
    let existing = (try? manager.contentsOfDirectory(atPath: directory.path)) ?? []
    guard existing.lazy.filter({ $0.hasPrefix(prefix) }).count < Self.mostPerField else { return }
    manager.createFile(atPath: directory.appending(path: prefix + UUID().uuidString).path, contents: nil)
  }

  public func take(window current: Int?) -> [Field: Int] {
    let manager = FileManager.default
    var counts: [Field: Int] = [:]
    for name in (try? manager.contentsOfDirectory(atPath: directory.path)) ?? [] where name != Self.windowFile {
      guard (try? manager.removeItem(atPath: directory.appending(path: name).path)) != nil else { continue }
      let parts = name.split(separator: ".", maxSplits: 2)
      guard let current, parts.count == 3, let field = Field(rawValue: String(parts[0])), Int(parts[1]) == current else { continue }
      counts[field, default: 0] = min(Self.mostPerField, counts[field, default: 0] + 1)
    }
    return counts
  }
}
