import ArdiaPasswords
import Foundation
import Observation

@MainActor
public final class LoginsDriver {
  public typealias Provider = @MainActor (Int) async -> ProviderState

  public let service: SyncService
  public let publisher: LoginsPublisher
  private let provider: Provider
  private let key: LoginsPublisher.KeySource
  private var running = false
  private var again = false
  private var waiters: [CheckedContinuation<Void, Never>] = []
  private var generation = 0
  private var retry: Task<Void, Never>?
  public var retryAfter: Duration = .seconds(10)
  public var canRun: () -> Bool = { true }
  public var wakeOn: Notification.Name?
  private var wakeObserver: NSObjectProtocol?
  public var onReport: ((LoginsInputs, PublishReport) -> Void)?
  public private(set) var lastInputs: LoginsInputs?
  public private(set) var isActive = false
  public private(set) var lastReport = PublishReport()

  public init(service: SyncService, publisher: LoginsPublisher, provider: @escaping Provider, key: LoginsPublisher.KeySource? = nil) {
    self.service = service
    self.publisher = publisher
    self.provider = provider
    self.key = key ?? { @MainActor [weak service] in service?.loginsPasswordKey() }
  }

  public func start() {
    generation += 1
    isActive = true
    service.loginsRevoker = { [publisher] serial in await publisher.revoke(serial: serial) == .removed }
    if let wakeOn, wakeObserver == nil {
      wakeObserver = NotificationCenter.default.addObserver(forName: wakeOn, object: nil, queue: nil) { [weak self] _ in
        Task { @MainActor [weak self] in self?.refresh() }
      }
    }
    track(generation)
    refresh()
  }

  public func stop() {
    generation += 1
    isActive = false
    retry?.cancel()
    retry = nil
    if let wakeObserver { NotificationCenter.default.removeObserver(wakeObserver) }
    wakeObserver = nil
    service.loginsRevoker = nil
  }

  public func refresh() {
    guard isActive, canRun(), service.isStarted else { return }
    if running {
      again = true
      return
    }
    running = true
    let owner = generation
    let service = service
    let latestView: LoginsPublisher.LatestView = { @MainActor [weak self, weak service] in
      guard let self, self.generation == owner else { return nil }
      return service?.loginsView
    }
    Task { @MainActor in
      var unsettled = false
      var reactivatedAfterRevoke = false
      repeat {
        again = false
        let begun = await publisher.currentEpoch
        let state = await provider(begun)
        guard generation == owner else {
          again = false
          break
        }
        let inputs = LoginsInputs(provider: state, connection: service.loginsConnection, view: service.loginsView)
        let report = await publisher.run(inputs, key: key, since: begun, latestView: latestView)
        guard generation == owner else {
          again = false
          break
        }
        lastInputs = inputs
        lastReport = report
        if report.superseded { again = true }
        if !reactivatedAfterRevoke, report.decision == .revoke, report.revoke == .removed, state == .on, inputs.connection.id != nil, case .current = inputs.view {
          reactivatedAfterRevoke = true
          again = true
        }
        unsettled = report.lockBusy || (state == .unknown && inputs.connection.id != nil)
        onReport?(inputs, report)
      } while again
      running = false
      if unsettled, generation == owner { retrySoon(owner) }
      let done = waiters
      waiters = []
      for waiter in done { waiter.resume() }
      if isActive, generation != owner { refresh() }
    }
  }

  private func retrySoon(_ owner: Int) {
    retry?.cancel()
    let delay = retryAfter
    retry = Task { @MainActor [weak self] in
      try? await Task.sleep(for: delay)
      guard !Task.isCancelled, let self, self.generation == owner else { return }
      self.retry = nil
      self.refresh()
    }
  }

  public func idle() async {
    guard running else { return }
    await withCheckedContinuation { waiters.append($0) }
  }

  private func track(_ current: Int) {
    let service = service
    withObservationTracking {
      _ = (service.snapshot, service.isEnabled, service.hasReadCache, service.phase, service.loginsConnection, service.isStarted, service.loginsViewIsCurrent)
    } onChange: { [weak self] in
      Task { @MainActor [weak self] in
        guard let self, self.generation == current else { return }
        self.refresh()
        self.track(current)
      }
    }
  }
}
