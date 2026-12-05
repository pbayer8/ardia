import Foundation
@testable import ArdiaSync

extension SyncService {
  @discardableResult
  func withoutWallClockDeadline() -> SyncService {
    transitionDeadlineElapsed = { try? await Task.sleep(for: .seconds(86_400)) }
    return self
  }
}
