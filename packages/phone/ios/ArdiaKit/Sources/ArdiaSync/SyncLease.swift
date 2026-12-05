import Foundation

public final class SyncLease: @unchecked Sendable {
  public struct Revoked: Error {}

  @TaskLocal public static var current: SyncLease?

  private let lock = NSLock()
  private var revoked = false

  public init() {}

  public var isOwned: Bool { lock.withLock { !revoked } }

  public func revoke() {
    lock.withLock { revoked = true }
  }

  static func permits(_ own: SyncLease?) -> Bool {
    (own?.isOwned ?? true) && (current?.isOwned ?? true)
  }
}
