import ArdiaPasswords
import ArdiaShared
import ArdiaSyncCore
import Foundation
import JavaScriptCore
import Testing
@testable import ArdiaSync

@MainActor
@Suite struct SyncLoginsTransitionTests: SyncLoginsFixture {
  @Test func round5_finding2_anExtensionOnlyLaunchAfterAnInterruptedStopDeniesAndARelaunchFinishesTheTeardown() async throws {
    let sandbox = try Sandbox()
    defer { sandbox.remove() }
    let entropy = RecoveryPhrase.generateEntropy()
    _ = try await seeded(sandbox, entropy: entropy)
    let service = try await joined(sandbox, entropy: entropy)
    let kit = LoginsKit()
    let driver = LoginsDriver(service: service, publisher: kit.publisher, provider: { _ in .on })
    driver.start()
    await settle(driver)
    #expect(kit.shelf != nil)
    let held = Gate()
    defer { held.release() }
    service.afterLoginsRevoked = { await held.wait() }
    let stop = Task { @MainActor in await service.stopSyncing() }
    try #require(await held.untilWaiting())
    #expect(kit.shelf == nil && kit.store.state == nil && !kit.store.hasKey, "an extension launched now finds nothing to fill")
    #expect(kit.store.log.suffix(1) == ["delete all"])
    let relaunched = SyncService(directory: sandbox.state, keyStore: FileKeyStore(directory: sandbox.keys))
    relaunched.withoutWallClockDeadline()
    relaunched.start()
    #expect(!relaunched.isEnabled && relaunched.loginsConnection.id == nil, "a relaunch never adopts the old connection")
    #expect(relaunched.hasPendingRetirement, "and finishes retiring this device")
    held.release()
    #expect(await stop.value)
  }

  @Test func round5_finding5_changeFolderRevokesAndPublishesOnlyAfterReadingTheNewFolder() async throws {
    let first = try Sandbox()
    let second = try Sandbox()
    defer {
      first.remove()
      second.remove()
    }
    let entropy = RecoveryPhrase.generateEntropy()
    _ = try await seeded(first, entropy: entropy)
    let service = try await joined(first, entropy: entropy)
    let kit = LoginsKit()
    let driver = LoginsDriver(service: service, publisher: kit.publisher, provider: { _ in .on })
    driver.start()
    await settle(driver)
    let before = try #require(kit.store.state)
    #expect(await kit.filled().count == 4)
    try FileManager.default.removeItem(at: second.folder)
    try FileManager.default.copyItem(at: first.folder, to: second.folder)
    let mark = kit.store.log.count
    #expect(await service.changeFolder(second.root) == .connected)
    #expect(!service.loginsViewIsCurrent, "the view from the old folder never counts")
    #expect(kit.store.state == nil && kit.shelf == nil, "the old activation is gone before the new folder is read")
    await service.syncNow()
    await settle(driver)
    let after = Array(kit.store.log.dropFirst(mark))
    let removed = after.firstIndex(of: "delete all") ?? Int.max
    let added = after.firstIndex { $0.hasPrefix("add state") } ?? -1
    #expect(removed < added, "\(after)")
    let fillable = await kit.filled()
    #expect(service.loginsViewIsCurrent && fillable.count == 4)
    #expect(kit.store.state?.activation != before.activation)
    await service.stopSyncing()
  }

  @Test func round5_finding5_aRelaunchAfterChangeFolderStillWaitsForTheNewFolder() async throws {
    let first = try Sandbox()
    let second = try Sandbox()
    defer {
      first.remove()
      second.remove()
    }
    let entropy = RecoveryPhrase.generateEntropy()
    _ = try await seeded(first, entropy: entropy)
    let service = try await joined(first, entropy: entropy)
    try FileManager.default.removeItem(at: second.folder)
    try FileManager.default.copyItem(at: first.folder, to: second.folder)
    let cachedURL = first.state.appending(path: "sync-snapshot.nns")
    let oldCache = try Data(contentsOf: cachedURL)
    try FileManager.default.removeItem(at: cachedURL)
    try FileManager.default.createDirectory(at: cachedURL, withIntermediateDirectories: false)
    #expect(await service.changeFolder(second.root) == .connected)
    await service.syncNow()
    #expect(service.awaitsFolderRead && !service.loginsViewIsCurrent && service.loginsContent == nil)
    await service.close()
    try FileManager.default.removeItem(at: cachedURL)
    try oldCache.write(to: cachedURL)
    for name in try FileManager.default.contentsOfDirectory(atPath: second.folder.path) { try FileManager.default.removeItem(at: second.folder.appending(path: name)) }
    let relaunched = SyncService(directory: first.state, keyStore: FileKeyStore(directory: first.keys))
    relaunched.withoutWallClockDeadline()
    relaunched.source = FakeSource()
    relaunched.start()
    for _ in 0..<200 where !relaunched.hasReadCache {
      await relaunched.syncNow()
      await Task.yield()
    }
    #expect(relaunched.isEnabled && relaunched.loginsConnection.id != nil && relaunched.hasReadCache, "\(relaunched.phase)")
    #expect(!relaunched.loginsViewIsCurrent, "the cached view from before Change Folder never counts, even after a relaunch")
    #expect(relaunched.loginsView == .unread)
    await relaunched.close()
  }

  @Test func round7_blocker2a_noCycleRunsWhileChangeFolderIsUnderWayAndTheOneAskedForRunsOnTheNewFolder() async throws {
    let first = try Sandbox()
    let second = try Sandbox()
    defer {
      first.remove()
      second.remove()
    }
    let entropy = RecoveryPhrase.generateEntropy()
    _ = try await seeded(first, entropy: entropy)
    let service = try await joined(first, entropy: entropy)
    let kit = LoginsKit()
    let publisher = kit.publisher
    let driver = LoginsDriver(service: service, publisher: publisher, provider: { _ in .on })
    driver.start()
    await settle(driver)
    try FileManager.default.removeItem(at: second.folder)
    try FileManager.default.copyItem(at: first.folder, to: second.folder)
    let revoking = Gate()
    defer { revoking.release() }
    let revokes = Counter()
    service.loginsRevoker = { serial in
      if revokes.next() == 0 { await revoking.wait() }
      return await publisher.revoke(serial: serial) == .removed
    }
    let starts = Counter()
    service.cycleStarted = { _ = starts.next() }
    let changing = Task { @MainActor in await service.changeFolder(second.root) }
    try #require(await revoking.untilWaiting())
    await service.untilIdle()
    let startsBefore = starts.value
    let asked = service.transitionsAskedFor
    service.appBecameActive()
    for _ in 0..<2000 { await Task.yield() }
    #expect(starts.value == startsBefore, "no cycle starts while Change Folder waits on its revoke")
    #expect(service.transitionsAskedFor == asked, "and nothing else entered the queue")
    revoking.release()
    #expect(await changing.value == .connected)
    try #require(await Checkpoint.reached("the cycle asked for while Change Folder ran started after it") { starts.value > startsBefore })
    await service.untilIdle()
    await settle(driver)
    let fillable = await kit.filled()
    #expect(!service.awaitsFolderRead && service.loginsViewIsCurrent && fillable.count == 4)
    await service.stopSyncing()
  }

  @Test func round7_blocker2b_aDeletionSeenByADiscardedOldFolderCycleStillShowsAfterChangeFolderToACopy() async throws {
    let first = try Sandbox()
    let second = try Sandbox()
    defer {
      first.remove()
      second.remove()
    }
    let entropy = RecoveryPhrase.generateEntropy()
    let mac = try await seeded(first, entropy: entropy)
    let service = try await joined(first, entropy: entropy)
    let kit = LoginsKit()
    let driver = LoginsDriver(service: service, publisher: kit.publisher, provider: { _ in .on })
    driver.start()
    await settle(driver)
    #expect(await kit.filled()["https://shop.example ada Personal"] == "shop-secret")
    try await mac.delete("p:\(Self.personal)", key("https://shop.example", "ada"))
    try await mac.sync(["p:\(Self.personal)"])
    try FileManager.default.removeItem(at: second.folder)
    try FileManager.default.copyItem(at: first.folder, to: second.folder)
    let oldFolderCycle = Gate()
    defer { oldFolderCycle.release() }
    let cycles = Counter()
    service.cycleReturned = {
      if cycles.next() == 0 { await oldFolderCycle.wait() }
    }
    let cycling = Task { @MainActor in await service.syncNow() }
    try #require(await oldFolderCycle.untilWaiting())
    var published: [Int] = []
    driver.onReport = { _, report in
      if report.decision == .activate || report.decision == .replace { published.append(report.published) }
    }
    let changing = Task { @MainActor in await service.changeFolder(second.root) }
    try #require(await Checkpoint.reached("Change Folder dropped the connection and is waiting out the cycle") { service.loginsConnection.id == nil })
    #expect(!service.awaitsFolderRead, "Change Folder waits out the cycle in flight before it switches anything")
    oldFolderCycle.release()
    #expect(await changing.value == .connected)
    await cycling.value
    await service.syncNow()
    await settle(driver)
    #expect(!service.awaitsFolderRead && service.loginsViewIsCurrent)
    let afterDeletion = await kit.filled()
    #expect(afterDeletion["https://shop.example ada Personal"] == nil, "the deletion shows: \(afterDeletion.keys.sorted())")
    #expect(await kit.filled().count == 3)
    #expect(!published.contains(4), "the older list was never published again: \(published)")
    await service.stopSyncing()
  }

  @Test func aFolderChangeWaitsUntilItsFreshSnapshotIsAccepted() async throws {
    let first = try Sandbox()
    let second = try Sandbox()
    defer {
      first.remove()
      second.remove()
    }
    let entropy = RecoveryPhrase.generateEntropy()
    let mac = try await seeded(first, entropy: entropy)
    let service = try await joined(first, entropy: entropy)
    let kit = LoginsKit()
    let driver = LoginsDriver(service: service, publisher: kit.publisher, provider: { _ in .on })
    driver.start()
    await settle(driver)
    try await mac.delete("p:\(Self.personal)", key("https://shop.example", "ada"))
    try await mac.sync(["p:\(Self.personal)"])
    await service.syncNow()
    await settle(driver)
    #expect(await kit.filled().count == 3)
    try FileManager.default.removeItem(at: second.folder)
    try FileManager.default.copyItem(at: first.folder, to: second.folder)
    let reading = Gate()
    defer { reading.release() }
    service.cycleReturned = { await reading.wait() }
    var published: [Int] = []
    driver.onReport = { _, report in
      if report.decision == .activate || report.decision == .replace { published.append(report.published) }
    }
    #expect(await service.changeFolder(second.root) == .connected)
    try #require(await reading.untilWaiting())
    await settle(driver)
    #expect(service.awaitsFolderRead)
    #expect(!service.loginsViewIsCurrent && service.loginsContent == nil && kit.shelf == nil && !published.contains { $0 > 0 }, "\(published)")
    service.cycleReturned = nil
    reading.release()
    await service.syncNow()
    await settle(driver)
    #expect(service.loginsViewIsCurrent && service.loginsContent != nil && !service.awaitsFolderRead)
    #expect(await kit.filled().count == 3)
    await service.stopSyncing()
  }

  @Test func round7_blocker1_aStopAskedForWhileStartOverWaitsOnItsRevokeRunsOnlyAfterStartOverEnds() async throws {
    let sandbox = try Sandbox()
    defer { sandbox.remove() }
    let entropy = RecoveryPhrase.generateEntropy()
    _ = try await seeded(sandbox, entropy: entropy)
    let (service, keys) = try await startingOver(sandbox, entropy: entropy)
    let oldId = try #require(service.deviceIdNow)
    let startOverRevoke = Gate()
    defer { startOverRevoke.release() }
    let calls = Counter()
    service.loginsRevoker = { _ in
      if calls.next() == 0 { await startOverRevoke.wait() }
      return true
    }
    service.start()
    defer { startOverRevoke.release() }
    try #require(await startOverRevoke.untilWaiting())
    let asked = service.transitionsAskedFor
    let stop = Task { @MainActor in await service.stopSyncing() }
    try #require(await Checkpoint.reached("Stop entered the queue") { service.transitionsAskedFor == asked + 1 })
    #expect(calls.value == 1, "Stop waits for start-over instead of interleaving with it")
    #expect(service.deviceIdNow == oldId && service.isEnabled)
    startOverRevoke.release()
    _ = await stop.value
    #expect(calls.value == 2)
    #expect(keys.saved.count == 1 && keys.saved.first != oldId, "start-over finished its new device first: \(keys.saved)")
    #expect(service.deviceIdNow == nil && !service.isEnabled && service.phase == .off)
  }

  @Test func round6_blocker5_aStartOverThatBeginsWhileStopWaitsOnItsRevokeDoesNothing() async throws {
    let sandbox = try Sandbox()
    defer { sandbox.remove() }
    let entropy = RecoveryPhrase.generateEntropy()
    _ = try await seeded(sandbox, entropy: entropy)
    let (service, keys) = try await startingOver(sandbox, entropy: entropy)
    let oldId = try #require(service.deviceIdNow)
    let failedCycle = Gate()
    defer { failedCycle.release() }
    let stopRevoke = Gate()
    defer { stopRevoke.release() }
    let cycles = Counter()
    service.cycleReturned = {
      if cycles.next() == 0 { await failedCycle.wait() }
    }
    let revokeCalls = Counter()
    service.loginsRevoker = { _ in
      if revokeCalls.next() == 0 { await stopRevoke.wait() }
      return true
    }
    service.start()
    try #require(await failedCycle.untilWaiting())
    let stop = Task { @MainActor in await service.stopSyncing() }
    try #require(await stopRevoke.untilWaiting())
    let asked = service.transitionsAskedFor
    failedCycle.release()
    try #require(await Checkpoint.reached("the stale failed cycle ended while Stop waited") { !service.isCycleRunning })
    #expect(service.transitionsAskedFor == asked, "a stale cycle cannot queue recovery for the stopped connection")
    #expect(keys.saved == [], "start-over did nothing while Stop waited")
    #expect(service.deviceIdNow == oldId)
    stopRevoke.release()
    _ = await stop.value
    await service.transitionsSettled()
    #expect(keys.saved == [] && service.deviceIdNow == nil && !service.isEnabled, "the start-over queued behind Stop did nothing: \(keys.saved)")
  }

  @Test func round6_blocker5_aResetFromElsewhereThenAStopEndsWithSyncOff() async throws {
    let j = try await SyncHardeningTests().joined()
    defer { j.sandbox.remove() }
    try FileManager.default.removeItem(at: j.mac.vault.chainURL)
    try FileManager.default.createDirectory(at: j.sandbox.folder.appendingPathComponent(String(repeating: "b", count: 26)), withIntermediateDirectories: true)
    await j.service.syncNow()
    j.clock.advance(65)
    let resetRevoke = Gate()
    defer { resetRevoke.release() }
    let calls = Counter()
    j.service.loginsRevoker = { _ in
      if calls.next() == 0 { await resetRevoke.wait() }
      return true
    }
    let resetting = Task { @MainActor in await j.service.syncNow() }
    defer { resetRevoke.release() }
    try #require(await resetRevoke.untilWaiting())
    let asked = j.service.transitionsAskedFor
    let stop = Task { @MainActor in await j.service.stopSyncing() }
    try #require(await Checkpoint.reached("Stop entered the queue") { j.service.transitionsAskedFor == asked + 1 })
    #expect(calls.value == 1, "Stop waits for the reset")
    resetRevoke.release()
    await resetting.value
    _ = await stop.value
    #expect(j.service.phase == .off && !j.service.isEnabled, "\(j.service.phase)")
    let relaunched = SyncService(directory: j.sandbox.state, keyStore: FileKeyStore(directory: j.sandbox.keys))
    relaunched.withoutWallClockDeadline()
    relaunched.start()
    #expect(relaunched.phase == .off && !relaunched.isEnabled, "Stop, queued after the reset, wins: \(relaunched.phase)")
  }

  @Test func round7_blocker1_aConnectPausedBeforeItForgetsARetiredEngineCanNeverDeleteALaterConnectsState() async throws {
    let sandbox = try Sandbox()
    defer { sandbox.remove() }
    let entropy = RecoveryPhrase.generateEntropy()
    _ = try await seeded(sandbox, entropy: entropy)
    let joinedService = try await joined(sandbox, entropy: entropy)
    await joinedService.close()
    let files = SyncFiles(directory: sandbox.state)
    var meta = files.loadMeta()
    meta.retiringDeviceId = meta.deviceId
    meta.enabled = false
    meta.deviceId = nil
    try files.saveMeta(meta)
    try Data(repeating: 7, count: 512).write(to: sandbox.state.appendingPathComponent("sync-state.nns"))
    let service = SyncService(directory: sandbox.state, keyStore: FileKeyStore(directory: sandbox.keys))
    service.withoutWallClockDeadline()
    service.source = FakeSource()
    let beforeForget = Gate()
    defer { beforeForget.release() }
    let forgets = Counter()
    service.retirementWillForget = {
      if forgets.next() == 0 { await beforeForget.wait() }
    }
    let words = RecoveryPhrase.words(for: entropy).joined(separator: " ")
    let connectA = Task { @MainActor in await service.connect(phrase: words, folder: sandbox.root) }
    defer { beforeForget.release() }
    try #require(await beforeForget.untilWaiting())
    let asked = service.transitionsAskedFor
    let stop = Task { @MainActor in await service.stopSyncing() }
    try #require(await Checkpoint.reached("Stop entered the queue") { service.transitionsAskedFor == asked + 1 })
    let connectB = Task { @MainActor in await service.connect(phrase: words, folder: sandbox.root) }
    try #require(await Checkpoint.reached("Connect B entered the queue after Stop") { service.transitionsAskedFor == asked + 2 })
    #expect(!service.isEnabled && service.deviceIdNow == nil, "nothing else ran while Connect A was paused")
    beforeForget.release()
    #expect(await connectA.value == .connected)
    _ = await stop.value
    #expect(await connectB.value == .connected)
    let deviceB = try #require(service.deviceIdNow)
    await service.syncNow()
    #expect(service.phase == .updated && service.deviceIdNow == deviceB, "B's state survived: \(service.phase)")
    await service.close()
    let relaunched = SyncService(directory: sandbox.state, keyStore: FileKeyStore(directory: sandbox.keys))
    relaunched.withoutWallClockDeadline()
    relaunched.source = FakeSource()
    relaunched.start()
    await relaunched.syncNow()
    #expect(relaunched.phase == .updated && relaunched.deviceIdNow == deviceB, "and loads after a relaunch: \(relaunched.phase)")
    await relaunched.stopSyncing()
  }

  @Test func round7_blocker1_aStopAskedForDuringASlowConnectRunsRightAfterItAndWins() async throws {
    let sandbox = try Sandbox()
    defer { sandbox.remove() }
    let entropy = RecoveryPhrase.generateEntropy()
    _ = try await seeded(sandbox, entropy: entropy)
    let keys = RecordingKeys(FileKeyStore(directory: sandbox.keys))
    let service = SyncService(directory: sandbox.state, keyStore: keys)
    service.withoutWallClockDeadline()
    service.source = FakeSource()
    let slowFolder = Gate()
    defer { slowFolder.release() }
    service.holdFolderCheck = { await slowFolder.wait() }
    let revokes = Counter()
    service.loginsRevoker = { _ in
      _ = revokes.next()
      return true
    }
    let connect = Task { @MainActor in await service.connect(phrase: RecoveryPhrase.words(for: entropy).joined(separator: " "), folder: sandbox.root) }
    defer { slowFolder.release() }
    try #require(await slowFolder.untilWaiting())
    let asked = service.transitionsAskedFor
    let stop = Task { @MainActor in await service.stopSyncing() }
    try #require(await Checkpoint.reached("Stop entered the queue") { service.transitionsAskedFor == asked + 1 })
    #expect(revokes.value == 0, "Stop has not started while Connect is still checking the folder")
    slowFolder.release()
    #expect(await connect.value == .connected)
    #expect(await stop.value)
    #expect(revokes.value == 2)
    #expect(!service.isEnabled && service.deviceIdNow == nil && service.phase == .off)
    #expect(keys.saved.count == 1)
  }

  @Test func round7_blocker1_aTransitionWhoseAwaitNeverEndsReleasesTheQueueAtItsDeadline() async throws {
    let sandbox = try Sandbox()
    defer { sandbox.remove() }
    let entropy = RecoveryPhrase.generateEntropy()
    _ = try await seeded(sandbox, entropy: entropy)
    let service = try await joined(sandbox, entropy: entropy)
    let firstDeadline = firstTransitionTimesOutOn(service)
    defer { firstDeadline.release() }
    let never = Gate()
    defer { never.release() }
    let revokes = Counter()
    service.loginsRevoker = { _ in
      if revokes.next() == 0 { await never.wait() }
      return true
    }
    let change = Task { @MainActor in await service.changeFolder(sandbox.root) }
    try #require(await never.untilWaiting())
    firstDeadline.release()
    let stopped = await service.stopSyncing()
    #expect(await change.value == .busy, "the stuck transition gave up at its deadline")
    #expect(stopped && revokes.value == 2)
    #expect(!service.isEnabled && service.deviceIdNow == nil && service.phase == .off)
    never.release()
  }

  @Test func review_aDeletionReadJustBeforeAnAbortedChangeFolderStillReachesAutoFill() async throws {
    let sandbox = try Sandbox()
    defer { sandbox.remove() }
    let entropy = RecoveryPhrase.generateEntropy()
    let mac = try await seeded(sandbox, entropy: entropy)
    let service = try await joined(sandbox, entropy: entropy)
    let kit = LoginsKit()
    let publisher = kit.publisher
    let driver = LoginsDriver(service: service, publisher: publisher, provider: { _ in .on })
    driver.start()
    await settle(driver)
    #expect(await kit.filled()["https://shop.example ada Personal"] == "shop-secret")
    try await mac.delete("p:\(Self.personal)", key("https://shop.example", "ada"))
    try await mac.sync(["p:\(Self.personal)"])
    let oldCycle = Gate()
    defer { oldCycle.release() }
    let cycles = Counter()
    service.cycleReturned = {
      if cycles.next() == 0 { await oldCycle.wait() }
    }
    let cycling = Task { @MainActor in await service.syncNow() }
    try #require(await oldCycle.untilWaiting())
    let firstDeadline = firstTransitionTimesOutOn(service)
    defer { firstDeadline.release() }
    let never = Gate()
    defer { never.release() }
    let revokes = Counter()
    let resumed = Counter()
    service.loginsRevoker = { serial in
      if revokes.next() == 0 {
        await never.wait()
        _ = resumed.next()
      }
      return await publisher.revoke(serial: serial) == .removed
    }
    var published: [Int] = []
    driver.onReport = { _, report in
      if report.decision == .activate || report.decision == .replace { published.append(report.published) }
    }
    let change = Task { @MainActor in await service.changeFolder(sandbox.root) }
    try #require(await never.untilWaiting())
    firstDeadline.release()
    #expect(await change.value == .busy, "Change Folder gave up at its deadline")
    #expect(!service.awaitsFolderRead)
    oldCycle.release()
    await cycling.value
    never.release()
    try #require(await Checkpoint.reached("the aborted Change Folder's revoke returned") { resumed.value == 1 })
    await service.untilIdle()
    await service.syncNow()
    await settle(driver)
    let afterAbort = await kit.filled()
    #expect(afterAbort["https://shop.example ada Personal"] == nil, "after the aborted Change Folder the service reopened from its newest snapshot: \(afterAbort.keys.sorted())")
    #expect(await service.changeFolder(sandbox.root) == .connected)
    await service.syncNow()
    await settle(driver)
    #expect(service.loginsViewIsCurrent)
    let afterChange = await kit.filled()
    #expect(afterChange["https://shop.example ada Personal"] == nil, "the deletion shows: \(afterChange.keys.sorted())")
    #expect(await kit.filled().count == 3)
    #expect(!published.contains(4), "the list from before the deletion was never published again: \(published)")
    await service.stopSyncing()
  }

  @Test func review2_aStartOverThatTimesOutAfterRetiringTheOldEngineStillOpensTheReplacement() async throws {
    let sandbox = try Sandbox()
    defer { sandbox.remove() }
    let entropy = RecoveryPhrase.generateEntropy()
    _ = try await seeded(sandbox, entropy: entropy)
    let (service, keys) = try await startingOver(sandbox, entropy: entropy)
    let oldId = try #require(service.deviceIdNow)
    let firstDeadline = firstTransitionTimesOutOn(service)
    defer { firstDeadline.release() }
    let retiring = Gate()
    defer { retiring.release() }
    service.afterEngineRetired = { await retiring.wait() }
    service.start()
    try #require(await retiring.untilWaiting())
    firstDeadline.release()
    await service.transitionsSettled()
    retiring.release()
    let replaced = await Checkpoint.reached("the replacement device opened and synced") {
      if service.phase != .updated { await service.syncNow() }
      return service.phase == .updated
    }
    #expect(replaced)
    #expect(service.deviceIdNow != oldId && keys.saved.count == 1 && service.deviceIdNow == keys.saved.first, "\(keys.saved)")
    await service.stopSyncing()
  }

  @Test func round4_connectingAnotherFolderRemovesTheFirstFoldersLoginsBeforeTheSecondsArrive() async throws {
    let first = try Sandbox()
    let second = try Sandbox()
    defer {
      first.remove()
      second.remove()
    }
    let entropy = RecoveryPhrase.generateEntropy()
    _ = try await seeded(first, entropy: entropy)
    let otherEntropy = RecoveryPhrase.generateEntropy()
    let other = try await FakeMac(folder: second.folder, entropy: otherEntropy)
    try await other.put("app", "dev:\(other.device)", #"{"n":"Mac mini"}"#)
    try await other.put("app", "prof:\(Self.personal)", #"{"n":"Home","c":"blue","i":null,"d":true}"#)
    try await other.put("p:\(Self.personal)", key("https://second.example", "bo"), seal(other, "https://second.example", "bo", "second-secret"))
    try await other.sync(["app", "p:\(Self.personal)"])
    let service = try await joined(first, entropy: entropy)
    let kit = LoginsKit()
    let driver = LoginsDriver(service: service, publisher: kit.publisher, provider: { _ in .on })
    driver.start()
    await settle(driver)
    let firstConnection = try #require(kit.store.state?.connection)
    #expect(await kit.filled().count == 4)
    #expect(await service.connect(phrase: RecoveryPhrase.words(for: otherEntropy).joined(separator: " "), folder: second.root) == .connected)
    await service.syncNow()
    await settle(driver)
    let log = kit.store.log
    let removed = log.lastIndex(of: "delete all") ?? Int.max
    let arrived = log.lastIndex { $0.hasPrefix("add state") && !$0.contains(firstConnection) } ?? -1
    #expect(removed < arrived, "\(log)")
    #expect(await kit.filled() == ["https://second.example bo Home": "second-secret"])
    await service.stopSyncing()
  }

  @Test func review3_aConnectThatTimesOutAfterRetiringTheEngineOpensItAgain() async throws {
    let sandbox = try Sandbox()
    defer { sandbox.remove() }
    let entropy = RecoveryPhrase.generateEntropy()
    _ = try await seeded(sandbox, entropy: entropy)
    let service = try await joined(sandbox, entropy: entropy)
    let syncedBefore = try #require(service.lastSynced)
    let firstDeadline = firstTransitionTimesOutOn(service)
    defer { firstDeadline.release() }
    let retired = Gate()
    defer { retired.release() }
    service.afterEngineRetired = { await retired.wait() }
    let words = RecoveryPhrase.words(for: entropy).joined(separator: " ")
    let connecting = Task { @MainActor in await service.connect(phrase: words, folder: sandbox.root) }
    try #require(await retired.untilWaiting())
    firstDeadline.release()
    #expect(await connecting.value == .busy, "Connect gave up at its deadline after the old engine retired")
    retired.release()
    let reopened = await Checkpoint.reached("a working engine synced again") {
      await service.syncNow()
      return (service.lastSynced ?? .distantPast) > syncedBefore
    }
    #expect(reopened, "the retired engine was detached and the service opened a new one")
    await service.stopSyncing()
  }

  @Test func review3_aTimedOutChangeFolderNeverReconnectsWhileANewerOneRevokes() async throws {
    let sandbox = try Sandbox()
    defer { sandbox.remove() }
    let entropy = RecoveryPhrase.generateEntropy()
    _ = try await seeded(sandbox, entropy: entropy)
    let service = try await joined(sandbox, entropy: entropy)
    let firstDeadline = firstTransitionTimesOutOn(service)
    defer { firstDeadline.release() }
    let timedOut = Gate()
    defer { timedOut.release() }
    let newer = Gate()
    defer { newer.release() }
    let revokes = Counter()
    let resumed = Counter()
    service.loginsRevoker = { _ in
      switch revokes.next() {
      case 0:
        await timedOut.wait()
        _ = resumed.next()
      case 1:
        await newer.wait()
      default:
        break
      }
      return true
    }
    let changeA = Task { @MainActor in await service.changeFolder(sandbox.root) }
    try #require(await timedOut.untilWaiting())
    firstDeadline.release()
    #expect(await changeA.value == .busy)
    let changeB = Task { @MainActor in await service.changeFolder(sandbox.root) }
    try #require(await newer.untilWaiting())
    try #require(service.loginsConnection.id == nil)
    timedOut.release()
    try #require(await Checkpoint.reached("the timed-out Change Folder resumed") { resumed.value == 1 })
    await service.untilIdle()
    for _ in 0..<2000 { await Task.yield() }
    #expect(service.loginsConnection.id == nil, "the timed-out Change Folder never handed the connection back during the newer revoke")
    newer.release()
    #expect(await changeB.value == .connected)
    #expect(service.loginsConnection.id != nil)
    await service.stopSyncing()
  }
}
