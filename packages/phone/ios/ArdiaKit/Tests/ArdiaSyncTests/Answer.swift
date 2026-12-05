import ArdiaPasswords
import ArdiaShared
import ArdiaSyncCore
import Foundation
import JavaScriptCore
import Testing
@testable import ArdiaSync

final class Answer: @unchecked Sendable {
  private let lock = NSLock()
  private var stored: ProviderState = .on
  var value: ProviderState {
    get { lock.withLock { stored } }
    set { lock.withLock { stored = newValue } }
  }
}
