import ArdiaPasswords
import ArdiaShared
import ArdiaSyncCore
import Foundation
import JavaScriptCore
import Testing
@testable import ArdiaSync

@MainActor
@Suite struct SyncLoginsPublicationTests: SyncLoginsFixture {
  @Test func round4_theDriverPublishesTheMacsLoginsAndAFillOpensTheCoresOwnSeal() async throws {
    let sandbox = try Sandbox()
    defer { sandbox.remove() }
    let entropy = RecoveryPhrase.generateEntropy()
    let mac = try await seeded(sandbox, entropy: entropy)
    let service = try await joined(sandbox, entropy: entropy)
    let kit = LoginsKit()
    let driver = LoginsDriver(service: service, publisher: kit.publisher, provider: { _ in .on })
    driver.start()
    await settle(driver)
    #expect(await kit.filled() == [
      "https://shop.example ada Personal": "shop-secret",
      "https://bank.example:8443  Personal": "bank-secret",
      "https://shop.example ada Work": "work-secret",
      "https://swapped.example ada Work": "refused(ArdiaPasswords.FillRefusal.open)",
    ])

    try await mac.delete("p:\(Self.personal)", key("https://shop.example", "ada"))
    try await mac.sync(["p:\(Self.personal)"])
    await service.syncNow()
    await settle(driver)
    #expect(await kit.filled().keys.sorted() == ["https://bank.example:8443  Personal", "https://shop.example ada Work", "https://swapped.example ada Work"])

    #expect(await service.stopSyncing())
    await settle(driver)
    #expect(kit.store.state == nil && !kit.store.hasKey && kit.shelf == nil)
    #expect(service.loginsConnection.id == nil && !service.loginsRevokeFailed)
  }

  @Test func round4_stopSyncingDuringAnActivationDeletesAtOnceAndThatActivationNeverLands() async throws {
    let sandbox = try Sandbox()
    defer { sandbox.remove() }
    let entropy = RecoveryPhrase.generateEntropy()
    _ = try await seeded(sandbox, entropy: entropy)
    let service = try await joined(sandbox, entropy: entropy)
    let kit = LoginsKit()
    let held = Gate()
    defer { held.release() }
    let driver = LoginsDriver(service: service, publisher: kit.publisher, provider: { _ in .on }, key: { [weak service] in
      await held.wait()
      return await service?.loginsPasswordKey()
    })
    driver.start()
    try #require(await held.untilWaiting())
    let stop = Task { @MainActor in await service.stopSyncing() }
    try #require(await Checkpoint.reached("Stop Syncing deleted the activation") { kit.store.log.contains("delete all") })
    #expect(kit.store.log == ["delete all"], "deleted before Stop Syncing does any sync work")
    held.release()
    #expect(await stop.value)
    await settle(driver)
    #expect(kit.store.state == nil && !kit.store.hasKey && kit.shelf == nil)
    #expect(!kit.store.log.contains { $0.hasPrefix("add") }, "\(kit.store.log)")
  }

  @Test func round6_blocker2_aProviderAnswerOlderThanARevokeNeverActivates() async throws {
    let sandbox = try Sandbox()
    defer { sandbox.remove() }
    let entropy = RecoveryPhrase.generateEntropy()
    _ = try await seeded(sandbox, entropy: entropy)
    let service = try await joined(sandbox, entropy: entropy)
    let kit = LoginsKit()
    let publisher = kit.publisher
    let stale = Gate()
    defer { stale.release() }
    let answer = Answer()
    let lookups = Counter()
    let driver = LoginsDriver(service: service, publisher: publisher, provider: { _ in
      if lookups.next() == 0 {
        await stale.wait()
        return .on
      }
      return answer.value
    })
    driver.start()
    try #require(await stale.untilWaiting())
    answer.value = .off
    #expect(await publisher.providerTurnedOff() == .removed, "another lookup saw the provider off")
    let mark = kit.store.log.count
    stale.release()
    await settle(driver)
    #expect(lookups.value >= 2, "the stale answer was asked again")
    #expect(!kit.store.log.dropFirst(mark).contains { $0.hasPrefix("add") }, "\(kit.store.log.dropFirst(mark))")
    #expect(kit.store.state == nil && kit.shelf == nil)
    answer.value = .on
    driver.refresh()
    await settle(driver)
    #expect(kit.shelf != nil, "a fresh answer still activates")
    await service.stopSyncing()
  }

  @Test func round7_blocker3_aDriverPassNeverPairsAnOlderLookupsAnswerWithItsEpoch() async throws {
    let sandbox = try Sandbox()
    defer { sandbox.remove() }
    let entropy = RecoveryPhrase.generateEntropy()
    _ = try await seeded(sandbox, entropy: entropy)
    let service = try await joined(sandbox, entropy: entropy)
    let kit = LoginsKit()
    let publisher = kit.publisher
    let reads = Counter()
    let statusRead = Gate()
    defer { statusRead.release() }
    let lookup = ProviderLookup {
      if reads.next() == 0 {
        await statusRead.wait()
        return true
      }
      return false
    }
    defer { statusRead.release() }
    let status = Task { await lookup.state(epoch: await publisher.currentEpoch, within: 10) }
    try #require(await Checkpoint.reached("the status read started") { reads.value == 1 })
    #expect(await publisher.providerTurnedOff() == .removed)
    let driver = LoginsDriver(service: service, publisher: publisher, provider: { epoch in await lookup.state(epoch: epoch, within: 10) })
    driver.start()
    try #require(await Checkpoint.reached("the driver joined the older lookup before its answer came") { await lookup.waiters == 2 })
    let mark = kit.store.log.count
    statusRead.release()
    #expect(await status.value == .on)
    await settle(driver)
    #expect(reads.value >= 2, "the pass read the provider again under its own epoch")
    #expect(!kit.store.log.dropFirst(mark).contains { $0.hasPrefix("add") } && kit.shelf == nil, "\(kit.store.log.dropFirst(mark))")
    await service.stopSyncing()
  }

  @Test func review_aPassNeverPublishesAViewTheDesktopReplacedWhileItWaitedForTheKey() async throws {
    let sandbox = try Sandbox()
    defer { sandbox.remove() }
    let entropy = RecoveryPhrase.generateEntropy()
    let mac = try await seeded(sandbox, entropy: entropy)
    let service = try await joined(sandbox, entropy: entropy)
    let kit = LoginsKit()
    let held = Gate()
    defer { held.release() }
    let keys = Counter()
    let driver = LoginsDriver(service: service, publisher: kit.publisher, provider: { _ in .on }, key: { [weak service] in
      if keys.next() == 0 { await held.wait() }
      return await service?.loginsPasswordKey()
    })
    var published: [Int] = []
    driver.onReport = { _, report in
      if report.decision == .activate || report.decision == .replace { published.append(report.published) }
    }
    driver.start()
    try #require(await held.untilWaiting())
    try await mac.delete("p:\(Self.personal)", key("https://shop.example", "ada"))
    try await mac.sync(["p:\(Self.personal)"])
    await service.syncNow()
    guard case .current(let newer) = service.loginsView else { throw CancellationError() }
    #expect(newer.entries.count == 3, "the newer view arrived while the pass waited")
    held.release()
    await settle(driver)
    #expect(!published.contains(4), "the view read before the key never landed: \(published)")
    let fillable = await kit.filled()
    #expect(fillable.count == 3 && fillable["https://shop.example ada Personal"] == nil)
    #expect(kit.store.log.filter { $0.hasPrefix("add state") }.count == 1, "\(kit.store.log)")
    await service.stopSyncing()
  }

  @Test func review_aPassThatFoundTheVaultBusyRetriesOnItsOwn() async throws {
    let sandbox = try Sandbox()
    defer { sandbox.remove() }
    let entropy = RecoveryPhrase.generateEntropy()
    _ = try await seeded(sandbox, entropy: entropy)
    let service = try await joined(sandbox, entropy: entropy)
    let kit = LoginsKit()
    let publisher = LoginsPublisher(store: kit.store, files: kit.files, lock: kit.lock, lockWait: 0.05)
    let driver = LoginsDriver(service: service, publisher: publisher, provider: { _ in .on })
    driver.retryAfter = .milliseconds(200)
    let lock = kit.lock
    let held = Counter()
    let letGo = DispatchSemaphore(value: 0)
    defer { letGo.signal() }
    Thread {
      _ = lock.held(within: 5) {
        _ = held.next()
        letGo.wait()
      }
    }.start()
    try #require(await Checkpoint.reached("the worker holds the vault lock") { held.value == 1 })
    driver.start()
    await settle(driver)
    #expect(driver.lastReport.lockBusy && kit.shelf == nil, "the first pass found the vault busy")
    letGo.signal()
    let waiting = ContinuousClock.now
    while kit.shelf == nil, ContinuousClock.now - waiting < .seconds(10) { try await Task.sleep(for: .milliseconds(20)) }
    #expect(await kit.filled().count == 4, "a later pass published without any sync change")
    await service.stopSyncing()
  }

  @Test func review_anUnknownProviderIsAskedAgainWithoutASyncChange() async throws {
    let sandbox = try Sandbox()
    defer { sandbox.remove() }
    let entropy = RecoveryPhrase.generateEntropy()
    _ = try await seeded(sandbox, entropy: entropy)
    let service = try await joined(sandbox, entropy: entropy)
    let kit = LoginsKit()
    let answer = Answer()
    answer.value = .unknown
    let driver = LoginsDriver(service: service, publisher: kit.publisher, provider: { _ in answer.value })
    driver.retryAfter = .milliseconds(200)
    driver.start()
    await settle(driver)
    #expect(kit.shelf == nil)
    answer.value = .on
    let waiting = ContinuousClock.now
    while kit.shelf == nil, ContinuousClock.now - waiting < .seconds(10) { try await Task.sleep(for: .milliseconds(20)) }
    #expect(await kit.filled().count == 4, "the provider was read again once its answer came")
    await service.stopSyncing()
  }

  @Test func review_aDriverStoppedDuringAPassNeverReports() async throws {
    let sandbox = try Sandbox()
    defer { sandbox.remove() }
    let entropy = RecoveryPhrase.generateEntropy()
    _ = try await seeded(sandbox, entropy: entropy)
    let service = try await joined(sandbox, entropy: entropy)
    let kit = LoginsKit()
    let held = Gate()
    defer { held.release() }
    let driver = LoginsDriver(service: service, publisher: kit.publisher, provider: { _ in .on }, key: { [weak service] in
      await held.wait()
      return await service?.loginsPasswordKey()
    })
    var reports = 0
    driver.onReport = { _, _ in reports += 1 }
    driver.start()
    try #require(await held.untilWaiting())
    driver.stop()
    held.release()
    await settle(driver)
    #expect(reports == 0 && driver.lastInputs == nil, "a stopped driver reports nothing")
    #expect(!kit.store.log.contains { $0.hasPrefix("add") }, "a driver stopped during its key read never activates: \(kit.store.log)")
    await service.stopSyncing()
  }

  @Test func review2_aDriverStoppedWhileReadingTheProviderNeverRevokesTheNextDriversPublication() async throws {
    let sandbox = try Sandbox()
    defer { sandbox.remove() }
    let entropy = RecoveryPhrase.generateEntropy()
    _ = try await seeded(sandbox, entropy: entropy)
    let service = try await joined(sandbox, entropy: entropy)
    let kit = LoginsKit()
    let publisher = kit.publisher
    let providerRead = Gate()
    defer { providerRead.release() }
    let stopped = LoginsDriver(service: service, publisher: publisher, provider: { _ in
      await providerRead.wait()
      return .off
    })
    stopped.start()
    try #require(await providerRead.untilWaiting())
    stopped.stop()
    let next = LoginsDriver(service: service, publisher: publisher, provider: { _ in .on })
    next.start()
    await settle(next)
    try #require(await kit.filled().count == 4)
    let mark = kit.store.log.count
    providerRead.release()
    await settle(stopped)
    await settle(next)
    #expect(await kit.filled().count == 4, "the stopped driver's late provider answer never reached the publisher")
    #expect(!kit.store.log.dropFirst(mark).contains { $0.hasPrefix("delete") || $0.hasPrefix("deny") }, "\(kit.store.log.dropFirst(mark))")
    next.stop()
    await service.stopSyncing()
  }

  @Test func review2_aPassSkippedWhileProtectedDataWasLockedRunsOnTheWakeNotification() async throws {
    let sandbox = try Sandbox()
    defer { sandbox.remove() }
    let entropy = RecoveryPhrase.generateEntropy()
    _ = try await seeded(sandbox, entropy: entropy)
    let service = try await joined(sandbox, entropy: entropy)
    let kit = LoginsKit()
    let unlocked = Counter()
    let wake = Notification.Name("review2.wake.\(UUID().uuidString)")
    let driver = LoginsDriver(service: service, publisher: kit.publisher, provider: { _ in .on })
    driver.canRun = { unlocked.value > 0 }
    driver.wakeOn = wake
    driver.start()
    await settle(driver)
    #expect(kit.shelf == nil, "nothing runs while protected data is unavailable")
    _ = unlocked.next()
    NotificationCenter.default.post(name: wake, object: nil)
    #expect(await Checkpoint.reached("the pass after unlock published") { kit.shelf != nil })
    #expect(await kit.filled().count == 4)
    driver.stop()
    await service.stopSyncing()
  }

  @Test func round4_anUnknownProviderKeepsThePublicationButNeverAStoppedOne() async throws {
    let sandbox = try Sandbox()
    defer { sandbox.remove() }
    let entropy = RecoveryPhrase.generateEntropy()
    _ = try await seeded(sandbox, entropy: entropy)
    let service = try await joined(sandbox, entropy: entropy)
    let kit = LoginsKit()
    let answer = Answer()
    let driver = LoginsDriver(service: service, publisher: kit.publisher, provider: { _ in answer.value })
    driver.start()
    await settle(driver)
    #expect(await kit.filled().count == 4)
    answer.value = .unknown
    driver.refresh()
    await settle(driver)
    #expect(await kit.filled().count == 4)
    #expect(await service.stopSyncing())
    await settle(driver)
    #expect(kit.shelf == nil && kit.store.state == nil, "an unknown provider never masks Stop Syncing")
  }

  @Test func round4_aCachedViewFromBeforeLoginsSyncedIsUnreadAndACurrentEmptyOneIsNot() throws {
    let old = #"{"devices":[],"profiles":[{"syncId":"p1","name":"Personal","color":null,"icon":null,"isDefault":true,"theme":null,"deviceTabs":[],"pinned":{"tiles":[],"sections":[]},"bookmarks":[],"history":[],"loginsOwner":"p1"}]}"#
    let snapshot = try JSONDecoder().decode(SyncSnapshot.self, from: Data(old.utf8))
    #expect(SyncService.loginsView(in: snapshot) == .unread)
    #expect(SyncService.loginsView(in: .empty) == .unread)
    let bare = try JSONDecoder().decode(SyncSnapshot.self, from: Data(#"{"devices":[],"profiles":[],"logins":[],"loginsTruncated":false}"#.utf8))
    #expect(SyncService.loginsView(in: bare) == .current(OfferedLogins(entries: [], truncated: false)))
    let older = try JSONDecoder().decode(SyncSnapshot.self, from: Data(#"{"devices":[],"profiles":[],"logins":[{"owner":"p1","complete":true,"present":[],"logins":[]}]}"#.utf8))
    #expect(SyncService.loginsView(in: older) == .current(OfferedLogins(entries: [], truncated: false)), "a round-3 cache still reads")
  }

  @Test func review3_aWakeQueuedBeforeStopNeverRunsAPass() async throws {
    let sandbox = try Sandbox()
    defer { sandbox.remove() }
    let entropy = RecoveryPhrase.generateEntropy()
    _ = try await seeded(sandbox, entropy: entropy)
    let service = try await joined(sandbox, entropy: entropy)
    let kit = LoginsKit()
    let wake = Notification.Name("review3.wake.\(UUID().uuidString)")
    let driver = LoginsDriver(service: service, publisher: kit.publisher, provider: { _ in .on })
    driver.wakeOn = wake
    driver.start()
    await settle(driver)
    try #require(await kit.filled().count == 4)
    let reports = Counter()
    driver.onReport = { _, _ in _ = reports.next() }
    NotificationCenter.default.post(name: wake, object: nil)
    driver.stop()
    for _ in 0..<2000 { await Task.yield() }
    await driver.idle()
    #expect(reports.value == 0, "a wake queued before stop never ran a pass")
    await service.stopSyncing()
  }

  @Test func review3_aDriverRestartedWhileItsPassWaitsStillRunsTheNewGenerationsPass() async throws {
    let sandbox = try Sandbox()
    defer { sandbox.remove() }
    let entropy = RecoveryPhrase.generateEntropy()
    _ = try await seeded(sandbox, entropy: entropy)
    let service = try await joined(sandbox, entropy: entropy)
    let kit = LoginsKit()
    let firstRead = Gate()
    defer { firstRead.release() }
    let reads = Counter()
    let driver = LoginsDriver(service: service, publisher: kit.publisher, provider: { _ in
      if reads.next() == 0 { await firstRead.wait() }
      return .on
    })
    driver.start()
    try #require(await firstRead.untilWaiting())
    driver.stop()
    driver.start()
    firstRead.release()
    #expect(await Checkpoint.reached("the restarted driver published") { kit.shelf != nil })
    #expect(await kit.filled().count == 4)
    driver.stop()
    await service.stopSyncing()
  }
}
