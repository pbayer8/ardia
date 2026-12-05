import ArdiaPasswords
import ArdiaShared
import ArdiaSyncCore
import Foundation
import JavaScriptCore
import Testing
@testable import ArdiaSync

enum HostileStrings {
  static let all: [String] = {
    var url = URL(filePath: #filePath)
    while url.path != "/", !FileManager.default.fileExists(atPath: url.appending(path: "scripts/security/hostile-inputs.mjs").path) { url.deleteLastPathComponent() }
    let source = (try? String(contentsOf: url.appending(path: "scripts/security/hostile-inputs.mjs"), encoding: .utf8)) ?? ""
    let context = JSContext()!
    context.evaluateScript(source.replacingOccurrences(of: "export const ", with: "var ").replacingOccurrences(of: "export function ", with: "function "))
    return context.evaluateScript("HOSTILE_STRINGS.map((entry) => entry.value)")?.toArray() as? [String] ?? []
  }()
}
