import CryptoKit
import Foundation
import JavaScriptCore
@testable import ArdiaPasswords

enum HostileCorpus {
  static let strings: [String] = {
    let source = (try? String(contentsOf: RepoFiles.root.appending(path: "scripts/security/hostile-inputs.mjs"), encoding: .utf8)) ?? ""
    let script = source.replacingOccurrences(of: "export const ", with: "var ").replacingOccurrences(of: "export function ", with: "function ")
    let context = JSContext()!
    context.evaluateScript(script)
    let values = context.evaluateScript("HOSTILE_STRINGS.map((entry) => entry.value)")?.toArray() as? [String] ?? []
    precondition(values.count > 50, "the shared hostile corpus did not load")
    return values
  }()
}
