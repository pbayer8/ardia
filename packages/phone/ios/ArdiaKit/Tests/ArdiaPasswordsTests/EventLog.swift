import CryptoKit
import Foundation
import JavaScriptCore
@testable import ArdiaPasswords

final class EventLog: @unchecked Sendable {
  private let lock = NSLock()
  private var seen: [String] = []
  var events: [String] { lock.withLock { seen } }
  func add(_ event: String) { lock.withLock { seen.append(event) } }
  func index(_ prefix: String) -> Int? { events.firstIndex { $0.hasPrefix(prefix) } }
  func lastIndex(_ prefix: String) -> Int? { events.lastIndex { $0.hasPrefix(prefix) } }
  func count(_ prefix: String) -> Int { events.filter { $0.hasPrefix(prefix) }.count }
}
