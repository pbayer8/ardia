import Foundation
import Testing

enum Checkpoint {
  static let patience: Duration = .seconds(30)

  @discardableResult
  static func reached(_ what: String, within limit: Duration = patience, isolation: isolated (any Actor)? = #isolation, sourceLocation: SourceLocation = #_sourceLocation, _ condition: () async -> Bool) async -> Bool {
    let start = ContinuousClock.now
    while !(await condition()) {
      guard ContinuousClock.now - start < limit else {
        Issue.record("never reached: \(what)", sourceLocation: sourceLocation)
        return false
      }
      await Task.yield()
    }
    return true
  }
}
