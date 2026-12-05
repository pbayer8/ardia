import Foundation

public actor ProviderLookup {
  public static let seconds: Double = 5

  public struct Observation: Sendable, Equatable {
    public let state: ProviderState
    public let read: Int
  }

  private struct NativeRead: Equatable {
    let id: UUID
    let epoch: Int
    let order: Int
  }

  private let read: @Sendable () async -> Bool
  private var running: NativeRead?
  private var abandoned: NativeRead?
  private var waiting: [UUID: [UUID: CheckedContinuation<Bool?, Never>]] = [:]
  private var reads = 0
  private var newestOn = 0

  public init(_ read: @escaping @Sendable () async -> Bool) {
    self.read = read
  }

  public var waiters: Int { waiting.values.reduce(0) { $0 + $1.count } }
  public var nativeReadsInFlight: Int { (running == nil ? 0 : 1) + (abandoned == nil ? 0 : 1) }

  public func state(epoch: Int, within seconds: Double = ProviderLookup.seconds) async -> ProviderState {
    await observe(epoch: epoch, within: seconds).state
  }

  public func offIsNewest(_ observation: Observation) -> Bool {
    observation.state == .off && observation.read > newestOn
  }

  public func observe(epoch: Int, within seconds: Double = ProviderLookup.seconds) async -> Observation {
    let deadline = ContinuousClock.now + .seconds(seconds)
    while ContinuousClock.now < deadline {
      guard let current = running else {
        running = start(epoch: epoch)
        continue
      }
      let left = deadline - ContinuousClock.now
      guard let enabled = await answer(of: current, within: left) else {
        if running == current, abandoned == nil {
          abandoned = current
          running = nil
        }
        return Observation(state: .unknown, read: 0)
      }
      if current.epoch == epoch { return Observation(state: enabled ? .on : .off, read: current.order) }
    }
    return Observation(state: .unknown, read: 0)
  }

  private func start(epoch: Int) -> NativeRead {
    reads += 1
    let native = NativeRead(id: UUID(), epoch: epoch, order: reads)
    let read = read
    Task { [weak self] in
      let enabled = await read()
      await self?.finished(native, enabled: enabled)
    }
    return native
  }

  private func answer(of native: NativeRead, within left: Duration) async -> Bool? {
    let waiter = UUID()
    return await withCheckedContinuation { continuation in
      waiting[native.id, default: [:]][waiter] = continuation
      Task { [weak self] in
        try? await Task.sleep(for: left)
        await self?.timeOut(native.id, waiter)
      }
    }
  }

  private func finished(_ native: NativeRead, enabled: Bool) {
    if enabled { newestOn = max(newestOn, native.order) }
    if running == native { running = nil }
    if abandoned == native { abandoned = nil }
    for continuation in (waiting.removeValue(forKey: native.id) ?? [:]).values {
      continuation.resume(returning: enabled)
    }
  }

  private func timeOut(_ id: UUID, _ waiter: UUID) {
    guard let continuation = waiting[id]?.removeValue(forKey: waiter) else { return }
    if waiting[id]?.isEmpty == true { waiting[id] = nil }
    continuation.resume(returning: nil)
  }
}
