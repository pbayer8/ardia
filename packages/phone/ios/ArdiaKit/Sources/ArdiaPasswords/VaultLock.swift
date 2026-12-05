import Foundation

public struct VaultLock: Sendable {
  public let url: URL
  public var pause: @Sendable () -> Void = { usleep(5_000) }

  public init(url: URL) {
    self.url = url
  }

  public static var shared: VaultLock? {
    LoginFiles.shared.map { VaultLock(url: $0.directory.appending(path: "vault.lock")) }
  }

  public func held<Value>(within seconds: Double, _ body: () throws -> Value) rethrows -> Value? {
    guard (try? FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)) != nil else { return nil }
    let descriptor = open(url.path, O_CREAT | O_RDWR | O_CLOEXEC | O_NOFOLLOW, 0o600)
    guard descriptor >= 0 else { return nil }
    defer { close(descriptor) }
    let deadline = DispatchTime.now().uptimeNanoseconds + UInt64(max(0, seconds) * 1_000_000_000)
    while flock(descriptor, LOCK_EX | LOCK_NB) != 0 {
      guard errno == EWOULDBLOCK || errno == EINTR, DispatchTime.now().uptimeNanoseconds < deadline else { return nil }
      pause()
      guard DispatchTime.now().uptimeNanoseconds < deadline else { return nil }
    }
    defer { flock(descriptor, LOCK_UN) }
    return try body()
  }
}
