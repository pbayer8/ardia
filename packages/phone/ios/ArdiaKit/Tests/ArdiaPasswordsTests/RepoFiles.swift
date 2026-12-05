import CryptoKit
import Foundation
import JavaScriptCore
@testable import ArdiaPasswords

enum RepoFiles {
  static var root: URL {
    var url = URL(filePath: #filePath)
    while url.path != "/" {
      url.deleteLastPathComponent()
      if FileManager.default.fileExists(atPath: url.appending(path: "scripts/security/hostile-inputs.mjs").path) { return url }
    }
    fatalError("no repository root above \(#filePath)")
  }

  static func json(_ path: String) -> [String: Any] {
    let data = try! Data(contentsOf: root.appending(path: path))
    return try! JSONSerialization.jsonObject(with: data) as! [String: Any]
  }
}
