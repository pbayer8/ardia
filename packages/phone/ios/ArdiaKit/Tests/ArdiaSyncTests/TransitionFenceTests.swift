import ArdiaSyncCore
import Foundation
import Testing
@testable import ArdiaSync

@MainActor
@Suite struct TransitionFenceTests: SyncLoginsFixture {
  enum Kind: String, CaseIterable {
    case connect, changeFolder, stopSyncing, startOver, reset, acknowledgeReset, retirement
  }

  struct Shared: Equatable {
    var files: [String: Data]
    var keys: [String]
    var engine: ObjectIdentifier?
  }

  let hardening = SyncHardeningTests()

  func shared(_ j: SyncHardeningTests.Joined, _ service: SyncService) throws -> Shared {
    var files: [String: Data] = [:]
    for name in try FileManager.default.contentsOfDirectory(atPath: j.sandbox.state.path) where name.hasPrefix("sync") {
      files[name] = try Data(contentsOf: j.sandbox.state.appending(path: name))
    }
    let keys = (try? FileManager.default.contentsOfDirectory(atPath: j.sandbox.keys.path))?.sorted() ?? []
    return Shared(files: files, keys: keys, engine: service.engineIdentity)
  }

  func words(_ j: SyncHardeningTests.Joined) -> String {
    RecoveryPhrase.words(for: j.entropy).joined(separator: " ")
  }

  func loseChain(_ j: SyncHardeningTests.Joined) throws {
    try FileManager.default.removeItem(at: j.mac.vault.chainURL)
    try FileManager.default.createDirectory(at: j.sandbox.folder.appendingPathComponent(String(repeating: "b", count: 26)), withIntermediateDirectories: true)
  }

  func pendingRetirement(_ j: SyncHardeningTests.Joined) async throws -> SyncService {
    await j.service.close()
    let files = SyncFiles(directory: j.sandbox.state)
    var meta = files.loadMeta()
    meta.retiringDeviceId = meta.deviceId
    meta.deviceId = nil
    meta.enabled = false
    try files.saveMeta(meta)
    try Data(repeating: 7, count: 512).write(to: files.stateURL)
    return hardening.makeService(j.sandbox, source: j.source, clock: j.clock)
  }

  func startingOver(_ j: SyncHardeningTests.Joined) async throws -> SyncService {
    await j.service.close()
    try Data(repeating: 9, count: 4096).write(to: SyncFiles(directory: j.sandbox.state).stateURL)
    return hardening.makeService(j.sandbox, source: j.source, clock: j.clock)
  }

  @Test func aResetThatTimesOutAfterSettingItsStateAsideEndsInResetWithNoEngine() async throws {
    let j = try await hardening.joined()
    defer { j.sandbox.remove() }
    try loseChain(j)
    await j.service.syncNow()
    #expect(j.service.phase != .reset)
    j.clock.advance(65)
    let deadline = firstTransitionTimesOutOn(j.service)
    defer { deadline.release() }
    let setAside = Gate()
    defer { setAside.release() }
    j.service.afterEngineSetAside = { await setAside.wait() }
    let confirming = Task { @MainActor in await j.service.syncNow() }
    try #require(await setAside.untilWaiting())
    deadline.release()
    await j.service.transitionsSettled()
    try #require(await Checkpoint.reached("the service reopened from what the reset had saved") { j.service.phase == .reset })
    #expect(!j.service.isEnabled && j.service.engineIdentity == nil, "no retired engine stays installed")
    let ended = Counter()
    j.service.transitionBodyEnded = { _ = ended.next() }
    setAside.release()
    try #require(await Checkpoint.reached("the timed-out reset's body ended") { ended.value >= 1 })
    #expect(j.service.phase == .reset && !j.service.isEnabled && j.service.engineIdentity == nil)
    await confirming.value
    await j.service.acknowledgeReset()
    #expect(j.service.phase == .off)
  }

  @Test func aRetirementThatTimesOutBeforeItsForgetLeavesTheNextConnectionsFilesIntact() async throws {
    let j = try await hardening.joined()
    defer { j.sandbox.remove() }
    let relaunched = try await pendingRetirement(j)
    let deadline = firstTransitionTimesOutOn(relaunched)
    defer { deadline.release() }
    let willForget = Gate()
    defer { willForget.release() }
    relaunched.retirementWillForget = { await willForget.wait() }
    relaunched.start()
    try #require(await willForget.untilWaiting())
    deadline.release()
    #expect(await relaunched.connect(phrase: words(j), folder: j.sandbox.root) == .connected)
    await relaunched.syncNow()
    #expect(relaunched.phase == .updated)
    await relaunched.untilIdle()
    let written = try shared(j, relaunched)
    try #require(written.files["sync-state.nns"] != nil, "\(written.files.keys.sorted())")
    let ended = Counter()
    relaunched.transitionBodyEnded = { _ = ended.next() }
    willForget.release()
    try #require(await Checkpoint.reached("the timed-out retirement's body ended") { ended.value >= 1 })
    await relaunched.untilIdle()
    #expect(try shared(j, relaunched) == written, "the new connection's state, journal, snapshot and keys are intact")
    await relaunched.syncNow()
    #expect(relaunched.phase == .updated)
    await relaunched.stopSyncing()
  }

  @Test func aTransitionStillWaitingToStartAtItsDeadlineNeverRuns() async throws {
    let j = try await hardening.joined()
    defer { j.sandbox.remove() }
    let deadline = firstTransitionTimesOutOn(j.service)
    defer { deadline.release() }
    let starting = Gate()
    defer { starting.release() }
    j.service.transitionWillRun = { await starting.wait() }
    let connecting = Task { @MainActor in await j.service.connect(phrase: words(j), folder: j.sandbox.root) }
    try #require(await starting.untilWaiting())
    deadline.release()
    #expect(await connecting.value == .busy)
    j.service.transitionWillRun = nil
    await j.service.transitionsSettled()
    for _ in 0..<500 { await Task.yield() }
    await j.service.untilIdle()
    let afterRelease = try shared(j, j.service)
    let ended = Counter()
    j.service.transitionBodyEnded = { _ = ended.next() }
    starting.release()
    try #require(await Checkpoint.reached("the late transition's task ended") { ended.value >= 1 })
    await j.service.untilIdle()
    #expect(try shared(j, j.service) == afterRelease, "the late connect never ran")
    await j.service.stopSyncing()
  }

  @Test(arguments: Kind.allCases)
  func aTransitionReleasedAtItsDeadlineChangesNoSharedFileOrEngineAfterwards(_ kind: Kind) async throws {
    let j = try await hardening.joined()
    defer { j.sandbox.remove() }
    var service = j.service
    switch kind {
    case .startOver:
      service = try await startingOver(j)
    case .retirement:
      service = try await pendingRetirement(j)
    case .reset:
      try loseChain(j)
      await service.syncNow()
      j.clock.advance(65)
    case .acknowledgeReset:
      try loseChain(j)
      await service.syncNow()
      j.clock.advance(65)
      await service.syncNow()
      try #require(service.phase == .reset)
    case .connect, .changeFolder, .stopSyncing:
      break
    }
    let deadline = firstTransitionTimesOutOn(service)
    defer { deadline.release() }
    let held = Gate()
    defer { held.release() }
    let revokes = Counter()
    if kind == .retirement {
      service.retirementWillForget = { await held.wait() }
    } else {
      service.loginsRevoker = { _ in
        if revokes.next() == 0 { await held.wait() }
        return true
      }
    }
    let trigger = Task { @MainActor [service] in
      switch kind {
      case .connect: _ = await service.connect(phrase: words(j), folder: j.sandbox.root)
      case .changeFolder: _ = await service.changeFolder(j.sandbox.root)
      case .stopSyncing: _ = await service.stopSyncing()
      case .startOver, .retirement: service.start()
      case .reset: await service.syncNow()
      case .acknowledgeReset: await service.acknowledgeReset()
      }
    }
    try #require(await held.untilWaiting(), "\(kind) reached its first await")
    deadline.release()
    await trigger.value
    for _ in 0..<3 {
      await service.transitionsSettled()
      for _ in 0..<500 { await Task.yield() }
      await service.untilIdle()
    }
    let afterRelease = try shared(j, service)
    let ended = Counter()
    service.transitionBodyEnded = { _ = ended.next() }
    held.release()
    try #require(await Checkpoint.reached("the timed-out \(kind) body ended") { ended.value >= 1 })
    for _ in 0..<500 { await Task.yield() }
    await service.untilIdle()
    #expect(try shared(j, service) == afterRelease, "\(kind): the late body changed nothing shared")
    await service.stopSyncing()
  }
}
