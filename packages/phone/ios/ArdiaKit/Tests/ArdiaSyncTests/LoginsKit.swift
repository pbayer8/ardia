import ArdiaPasswords
import ArdiaShared
import ArdiaSyncCore
import Foundation
import JavaScriptCore
import Testing
@testable import ArdiaSync

struct LoginsKit {
  let store = SyncTestStore()
  let files = LoginFiles(directory: FileManager.default.temporaryDirectory.appending(path: "sync-logins-\(UUID().uuidString)", directoryHint: .isDirectory))
  var lock: VaultLock { VaultLock(url: files.directory.deletingLastPathComponent().appending(path: "\(files.directory.lastPathComponent).lock")) }
  var publisher: LoginsPublisher { LoginsPublisher(store: store, files: files, lock: lock) }

  var shelf: LoginShelf? { LoginsFill.shelf(store: store, files: files) }

  func filled() async -> [String: String] {
    let kit = UncheckedBox(self)
    return await OffMain.value(on: .global(qos: .userInitiated)) { kit.value.filledNow() }
  }

  private func filledNow() -> [String: String] {
    guard let shelf else { return [:] }
    var out: [String: String] = [:]
    for entry in shelf.index.entries {
      var opened = "refused"
      let outcome = LoginsFill.complete(shelf.pick(entry), requestOrigin: entry.origin, context: NSObject(), store: store, files: files, lock: lock) { _, password in
        opened = password
        return true
      }
      out["\(entry.origin) \(entry.username) \(entry.profile)"] = outcome == .filled ? opened : "\(outcome)"
    }
    return out
  }
}
