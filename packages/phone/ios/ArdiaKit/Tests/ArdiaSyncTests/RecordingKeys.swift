import ArdiaPasswords
import ArdiaShared
import ArdiaSyncCore
import Foundation
import JavaScriptCore
import Testing
@testable import ArdiaSync

final class RecordingKeys: SyncKeyStore, @unchecked Sendable {
  private let base: FileKeyStore
  private let lock = NSLock()
  private var accounts: [String] = []
  var saved: [String] { lock.withLock { accounts } }

  init(_ base: FileKeyStore) {
    self.base = base
  }

  func load(account: String) -> Data? { base.load(account: account) }

  func save(_ secret: Data, account: String) -> Bool {
    lock.withLock { accounts.append(account) }
    return base.save(secret, account: account)
  }

  func delete(account: String) { base.delete(account: account) }
}
