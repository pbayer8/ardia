import CryptoKit
import Foundation
import Testing
@testable import ArdiaPasswords

@Suite struct PublisherTests {
  static let shop = ("https://shop.example", "ada", "shop-pw")
  static let news = ("https://news.example", "bo", "news-pw")

  @Test func inAppOptInIsExplicitAndSurvivesVaultCleanup() async throws {
    let kit = Kit()
    #expect(!kit.files.isEnabled)
    try kit.files.setEnabled(true)
    await kit.pass(Kit.view([Self.shop]))
    _ = await kit.publisher.revoke()
    #expect(kit.files.isEnabled)
    try FileManager.default.setAttributes([.posixPermissions: 0o400], ofItemAtPath: kit.files.enabledURL.path)
    try kit.files.setEnabled(false)
    #expect(!kit.files.isEnabled && !FileManager.default.fileExists(atPath: kit.files.enabledURL.path))
    try kit.files.setEnabled(false)
    try Data([1, 0]).write(to: kit.files.enabledURL)
    #expect(!kit.files.isEnabled)
  }

  @Test func activationAddsTheKeyThenTheIndexThenTheStateLast() async throws {
    let kit = Kit()
    let report = await kit.pass(Kit.view([Self.shop, Self.news]))
    #expect(report.decision == .activate && report.published == 2)
    let state = try #require(kit.store.state)
    #expect(kit.store.keyTagStored == KeyTag(activation: state.activation, connection: "A"))
    #expect(kit.events.events.suffix(3).map { $0.split(separator: " ").prefix(2).joined(separator: " ") } == ["delete all", "add key", "add state"])
    let raw = try Data(contentsOf: kit.files.directory.appending(path: "index"))
    #expect(raw.range(of: Data("shop.example".utf8)) == nil)
    #expect(await kit.fill(try #require(kit.pick("https://shop.example", "ada"))).1 == "shop-pw")
  }

  @Test func round5_finding3_anUnchangedViewDoesNothingAndAnyChangeIsANewActivation() async throws {
    let kit = Kit()
    await kit.pass(Kit.view([Self.shop]))
    let first = try #require(kit.store.state)
    let deletes = kit.events.count("delete all")
    #expect(await kit.pass(Kit.view([Self.shop])).decision == .hold)
    #expect(kit.events.count("delete all") == deletes && kit.store.state == first)
    let changed = await kit.pass(Kit.view([Self.shop, Self.news]))
    #expect(changed.decision == .replace && changed.revoke == .removed && changed.published == 2)
    #expect(kit.store.state?.activation != first.activation)
  }

  @Test func round5_finding3_deleteAndRecreateOfAnIdenticalLoginRefusesTheOldPick() async throws {
    let kit = Kit()
    await kit.pass(Kit.view([Self.shop]))
    let old = try #require(kit.pick("https://shop.example", "ada"))
    await kit.pass(Kit.view([]))
    #expect(await kit.fill(old).0 == .refused(.stale))
    await kit.pass(Kit.view([Self.shop]))
    #expect(await kit.fill(old).0 == .refused(.stale), "the same login back under a new activation")
    #expect(await kit.fill(try #require(kit.pick("https://shop.example", "ada"))).1 == "shop-pw")
  }

  @Test(arguments: ["addKey", "writeIndex", "addState"])
  func round5_finding3_aViewThatRemovesALoginWhileActivationFailsLeavesNothingFillable(_ step: String) async throws {
    let kit = Kit()
    await kit.pass(Kit.view([Self.shop, Self.news]))
    let shop = try #require(kit.pick("https://shop.example", "ada"))
    let news = try #require(kit.pick("https://news.example", "bo"))
    if step == "writeIndex" {
      try FileManager.default.removeItem(at: kit.files.directory.appending(path: "index"))
      try FileManager.default.setAttributes([.posixPermissions: 0o500], ofItemAtPath: kit.files.directory.path)
    } else {
      kit.store.failing = [step]
    }
    let report = await kit.pass(Kit.view([Self.shop]))
    #expect(report.decision == .replace && report.storeFailed == 1, "\(step)")
    #expect(kit.shelf == nil && kit.store.state == nil, "\(step): no passwords until the next successful pass")
    let shopFill = await kit.fill(shop).0
    let newsFill = await kit.fill(news).0
    #expect(shopFill != .filled && newsFill != .filled, "\(step)")
    try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: kit.files.directory.path)
    kit.store.failing = []
    #expect(await kit.pass(Kit.view([Self.shop])).decision == .activate)
    #expect(kit.shelf?.index.entries.map(\.origin) == ["https://shop.example"], "\(step)")
  }

  @Test func round5_finding1_aFillPausedAfterItsChecksMakesRevokeWait() async throws {
    let events = EventLog()
    let kit = Kit(store: MemoryStore(events: events), lockWait: 60, lockPause: {
      events.add("revoke waits for the lock")
      usleep(5_000)
    })
    await kit.pass(Kit.view([Self.shop]))
    let fill = await holdLock(kit.lock, events: kit.events)
    defer { fill.release() }
    let publisher = kit.publisher
    let revoking = Task { await publisher.revoke(serial: 2) }
    let waitingSince = ContinuousClock.now
    while events.index("revoke waits for the lock") == nil, ContinuousClock.now - waitingSince < .seconds(20) { await Task.yield() }
    try #require(events.index("revoke waits for the lock") != nil, "the revoke reached the lock while the fill held it")
    #expect(kit.store.state != nil, "nothing is deleted while the fill holds the lock")
    fill.release()
    #expect(await revoking.value == .removed)
    let done = kit.events.index("extension done") ?? Int.max, deleted = kit.events.lastIndex("delete all") ?? -1
    #expect(done < deleted, "the revoke waited for the fill: \(kit.events.events)")
  }

  @Test func review_aLockThatComesFreeOnlyAfterTheDeadlineNeverRunsTheBody() async throws {
    let kit = Kit()
    let holder = await holdLock(kit.lock, events: kit.events)
    defer { holder.release() }
    var pausing = kit.lock
    pausing.pause = {
      holder.release()
      Thread.sleep(forTimeInterval: 0.3)
    }
    let lock = pausing
    let ran = await OffMain.value { lock.held(within: 0.05) { true } }
    #expect(ran == nil, "the deadline passed while the lock was busy")
    #expect(await OffMain.value { lock.held(within: 0) { true } } == true, "a free lock is taken on the first try")
  }

  @Test func review_aRevokeWhoseIndexCannotBeRemovedStaysPending() async throws {
    let kit = Kit(retryEvery: .seconds(60))
    await kit.pass(Kit.view([Self.shop]))
    #expect(kit.indexExists())
    try FileManager.default.setAttributes([.posixPermissions: 0o500], ofItemAtPath: kit.files.directory.path)
    defer { try? FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: kit.files.directory.path) }
    #expect(await kit.publisher.revoke(serial: 2) == .pending, "never reported removed while the index file remains")
    #expect(kit.store.state == nil && kit.indexExists())
    #expect(await kit.publisher.leftOnPhone)
    try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: kit.files.directory.path)
    #expect(await kit.publisher.revoke(serial: 3) == .removed)
    let cleared = await kit.publisher.leftOnPhone
    #expect(!kit.indexExists() && !cleared)
  }

  @Test func review_aSealOfferedForFillingHasTheOpenersStructure() {
    let short = Data([1] + Array(repeating: 0, count: 31)).base64EncodedString()
    let wrongVersion = Data([2] + Array(repeating: 0, count: 40)).base64EncodedString()
    let shortest = Data([1] + Array(repeating: 0, count: 32)).base64EncodedString()
    #expect(!LoginRecords.isSeal("QUJD") && !LoginRecords.isSeal(short) && !LoginRecords.isSeal(wrongVersion))
    #expect(LoginRecords.isSeal(shortest) && LoginRecords.isSeal(TestSealer.seal("pw", origin: "https://x.example", username: "u")))
    let rows = [SyncedLoginInput(origin: "https://a.example", username: "u", sealed: wrongVersion), SyncedLoginInput(origin: "https://b.example", username: "u", sealed: TestSealer.seal("pw", origin: "https://b.example", username: "u"))]
    #expect(LoginRecords.offered([OwnerLogins(owner: "a", ownerName: "A", logins: rows)]).entries.map(\.origin) == ["https://b.example"])
  }

  @Test func round6_blocker1_aRevokeThatCantTakeTheLockDeniesAtOnceAndStaysPendingUntilALockedPass() async throws {
    let kit = Kit(lockWait: 0.1, retryEvery: .milliseconds(100))
    await kit.pass(Kit.view([Self.shop]))
    let pick = try #require(kit.pick("https://shop.example", "ada"))
    let settled = EventLog()
    await kit.publisher.onRevokeSettled { settled.add("settled") }
    let fill = await holdLock(kit.lock, events: kit.events)
    defer { fill.release() }
    #expect(await kit.publisher.revoke(serial: 2) == .pending, "never removed while a fill holds the lock")
    #expect(kit.store.state == nil && kit.store.keyTagStored == nil, "denied without the lock: a fresh request finds no state")
    let lateFill = await kit.fill(pick, lockWait: 0.01).0
    #expect(kit.shelf == nil && lateFill != .filled)
    #expect(await kit.publisher.leftOnPhone)
    for _ in 0..<5 {
      try await Task.sleep(for: .milliseconds(100))
      #expect(await kit.publisher.leftOnPhone && settled.events.isEmpty, "still owed while the lock is held")
    }
    fill.release()
    await Checkpoint.reached("the owed revoke settled") { settled.count("settled") > 0 }
    #expect(settled.events == ["settled"], "the retry held the lock once and told the app")
    let cleared = await kit.publisher.leftOnPhone
    #expect(!cleared && !kit.indexExists())

    let failing = Kit(lockWait: 0.1)
    await failing.pass(Kit.view([Self.shop]))
    failing.store.failing = ["deleteAll", "deleteState", "denyState"]
    try FileManager.default.setAttributes([.posixPermissions: 0o500], ofItemAtPath: failing.files.directory.path)
    defer { try? FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: failing.files.directory.path) }
    let other = await holdLock(failing.lock, events: failing.events)
    defer { other.release() }
    #expect(await failing.publisher.revoke(serial: 2) == .failed, "an unlocked deny that fails is a failure, not pending")
  }

  @MainActor
  @Test func round6_blocker1_theStatusReadsLeftOnPhoneAfterTheProviderLookupThatRevoked() async throws {
    let kit = Kit(lockWait: 0.05)
    await kit.pass(Kit.view([Self.shop]))
    let fill = await holdLock(kit.lock, events: kit.events)
    defer { fill.release() }
    let publisher = kit.publisher
    let status = await LoginsStatus.sample(publisher) { _ in
      _ = await publisher.providerTurnedOff()
      return .off
    }
    #expect(status == LoginsStatus(provider: .off, leftOnPhone: true, count: 0), "JS never sees leftOnPhone false for a revoke still owed")
  }

  @Test func round6_strandedIndexTempFilesAreRemovedOnActivationAndRevoke() async throws {
    let kit = Kit()
    try FileManager.default.createDirectory(at: kit.files.directory, withIntermediateDirectories: true)
    let stranded = kit.files.directory.appending(path: ".\(UUID().uuidString).tmp")
    try Data("old".utf8).write(to: stranded)
    await kit.pass(Kit.view([Self.shop]))
    #expect(!FileManager.default.fileExists(atPath: stranded.path), "activation clears a temp file a crash left")
    try Data("old".utf8).write(to: stranded)
    #expect(await kit.publisher.revoke(serial: 2) == .removed)
    #expect(!FileManager.default.fileExists(atPath: stranded.path), "and so does revoke")
  }

  @Test func round6_noCountIsWrittenWhileTheRevokeLockIsHeld() async throws {
    let store = MemoryStore()
    let files = LoginFiles(directory: FileManager.default.temporaryDirectory.appending(path: "logins-\(UUID().uuidString)", directoryHint: .isDirectory))
    let lock = VaultLock(url: files.directory.deletingLastPathComponent().appending(path: "\(files.directory.lastPathComponent).lock"))
    let seen = EventLog()
    let publisher = LoginsPublisher(store: store, files: files, lock: lock, lockWait: 0.5, note: { _ in
      seen.add(lock.held(within: 0) { true } == true ? "noted outside the lock" : "noted inside the lock")
    })
    _ = await publisher.run(LoginsInputs(provider: .on, connection: LoginsConnection(id: "A", serial: 1), view: Kit.view([Self.shop])), key: { TestSealer.key })
    store.failing = ["deleteAll", "deleteState", "denyState"]
    try FileManager.default.setAttributes([.posixPermissions: 0o500], ofItemAtPath: files.directory.path)
    defer { try? FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: files.directory.path) }
    #expect(await publisher.revoke(serial: 2) == .failed)
    #expect(!seen.events.isEmpty && seen.events.allSatisfy { $0 == "noted outside the lock" }, "\(seen.events)")
  }

  @Test func round5_finding2_aFailedGroupDeleteStillDeniesTheStateOrReportsFailure() async throws {
    let kit = Kit()
    await kit.pass(Kit.view([Self.shop]))
    let pick = try #require(kit.pick("https://shop.example", "ada"))
    kit.store.failing = ["deleteAll"]
    #expect(await kit.publisher.revoke(serial: 2) == .denied)
    let deniedFill = await kit.fill(pick).0
    #expect(kit.store.state == nil && kit.shelf == nil && deniedFill != .filled)

    let denied = Kit()
    await denied.pass(Kit.view([Self.shop]))
    denied.store.failing = ["deleteAll", "deleteState"]
    #expect(await denied.publisher.revoke(serial: 2) == .denied)
    if case .malformed = denied.store.readState() {} else { Issue.record("the state should read as denied") }
    #expect(denied.shelf == nil)

    let failed = Kit()
    await failed.pass(Kit.view([Self.shop]))
    let retainedPick = try #require(failed.pick("https://shop.example", "ada"))
    failed.store.failing = ["deleteAll", "deleteState", "denyState"]
    try FileManager.default.setAttributes([.posixPermissions: 0o500], ofItemAtPath: failed.files.directory.path)
    defer { try? FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: failed.files.directory.path) }
    #expect(await failed.publisher.revoke(serial: 2) == .failed, "never reported as removed")
    #expect(await failed.publisher.leftOnPhone)
    #expect(failed.shelf != nil)
    #expect(LoginsFill.complete(retainedPick, requestOrigin: retainedPick.origin, context: NSObject(), store: failed.store, files: failed.files, lock: failed.lock, expectedContent: Kit.offered([]).content) { _, _ in
      Issue.record("A failed revoke released a credential from a superseded view")
      return true
    } == .refused(.stale))
  }

  @Test func round5_finding4_providerOffObservedRevokesEvenIfTheNextLookupTimesOut() async throws {
    let kit = Kit()
    await kit.pass(Kit.view([Self.shop]))
    #expect(await kit.publisher.providerTurnedOff() == .removed)
    let next = await kit.pass(Kit.view([Self.shop]), provider: .unknown, serial: 1)
    #expect(next.decision == .hold && kit.store.state == nil)
  }

  @Test func round5_finding4_aPassCapturesItsEpochBeforeItsFirstSuspension() async throws {
    let kit = Kit()
    let gate = Gate()
    defer { gate.release() }
    let publisher = kit.publisher
    let running = Task { await kit.pass(Kit.view([Self.shop]), key: { await gate.wait(); return TestSealer.key }) }
    try #require(await gate.untilWaiting())
    #expect(await publisher.providerTurnedOff() == .removed)
    gate.release()
    #expect(await running.value.superseded)
    #expect(kit.store.state == nil && kit.store.keyTagStored == nil && !kit.indexExists())
  }

  @Test func round5_aTransientKeychainReadErrorDeletesNothing() async throws {
    let kit = Kit()
    await kit.pass(Kit.view([Self.shop]))
    let deletes = kit.events.count("delete all")
    kit.store.transient = true
    for provider in [ProviderState.on, .unknown] {
      #expect(await kit.pass(Kit.view([Self.news]), provider: provider).decision == .hold)
    }
    #expect(kit.events.count("delete all") == deletes)
    kit.store.transient = false
    #expect(await kit.fill(try #require(kit.pick("https://shop.example", "ada"))).1 == "shop-pw")
  }

  @Test func revokeIsOneDeleteAndLeavesNothingOpenable() async throws {
    let kit = Kit()
    await kit.pass(Kit.view([Self.shop]))
    let pick = try #require(kit.pick("https://shop.example", "ada"))
    let deletes = kit.events.count("delete all")
    #expect(await kit.publisher.revoke(serial: 2) == .removed)
    #expect(kit.events.count("delete all") == deletes + 1)
    #expect(kit.store.state == nil && kit.store.keyTagStored == nil && !kit.indexExists())
    #expect(await kit.fill(pick).0 == .refused(.key))
  }

  @Test func aRolledBackOrTamperedIndexIsRefused() async throws {
    let kit = Kit()
    await kit.pass(Kit.view([Self.shop]))
    let url = kit.files.directory.appending(path: "index")
    let older = try Data(contentsOf: url)
    await kit.pass(Kit.view([Self.shop, Self.news]))
    let current = try Data(contentsOf: url)
    try older.write(to: url)
    #expect(kit.shelf == nil)
    var flipped = current
    flipped[flipped.count / 2] ^= 0x01
    try flipped.write(to: url)
    #expect(kit.shelf == nil)
    try current.write(to: url)
    #expect(kit.shelf?.index.entries.count == 2)
  }

  @Test func round5_theIndexAndConsentReadsRefuseNonRegularAndOversizedFiles() async throws {
    let kit = Kit()
    await kit.pass(Kit.view([Self.shop]))
    let url = kit.files.directory.appending(path: "index")
    let real = kit.files.directory.appending(path: "real")
    try FileManager.default.moveItem(at: url, to: real)
    try FileManager.default.createSymbolicLink(at: url, withDestinationURL: real)
    #expect(kit.files.readIndex() == nil && kit.shelf == nil)
    try FileManager.default.removeItem(at: url)
    try FileManager.default.createDirectory(at: url, withIntermediateDirectories: false)
    #expect(kit.files.readIndex() == nil)
    try FileManager.default.removeItem(at: url)
    try Data(count: LoginIndex.mostFileBytes + 1).write(to: url)
    #expect(kit.files.readIndex() == nil)
    try FileManager.default.removeItem(at: url)
    #expect(mkfifo(url.path, 0o600) == 0)
    #expect(kit.files.readIndex() == nil, "a pipe is refused without blocking")
    let countsDirectory = FileManager.default.temporaryDirectory.appending(path: "counts-\(UUID().uuidString)")
    let counts = AutoFillCounts(directory: countsDirectory)
    counts.setWindow(3)
    #expect(counts.window() == 3)
    let window = countsDirectory.appending(path: "consent-window")
    try FileManager.default.removeItem(at: window)
    try FileManager.default.createSymbolicLink(at: window, withDestinationURL: real)
    #expect(counts.window() == nil)
  }

  @Test func anIndexFromConnectionAWithStateFromBIsRefused() throws {
    let key = SymmetricKey(size: .bits256)
    let activation = UUID().uuidString
    let offered = Kit.offered([Self.shop])
    let index = LoginIndex(activation: activation, connection: "A", truncated: false, entries: offered.entries)
    let sealed = try #require(index.sealed(with: key))
    let keyData = key.withUnsafeBytes { Data($0) }
    #expect(LoginIndex.open(sealed, state: LoginsState(activation: activation, connection: "B", serial: 1, content: offered.content, digest: LoginRecords.digest(sealed), indexKey: keyData)) == nil)
    #expect(LoginIndex.open(sealed, state: LoginsState(activation: activation, connection: "A", serial: 1, content: offered.content, digest: LoginRecords.digest(sealed), indexKey: keyData)) == index)
    #expect(LoginIndex.open(sealed, state: LoginsState(activation: UUID().uuidString, connection: "A", serial: 1, content: offered.content, digest: LoginRecords.digest(sealed), indexKey: keyData)) == nil)
  }

  @Test func aNewConnectionRevokesTheOldActivationBeforeItsOwn() async throws {
    let kit = Kit()
    await kit.pass(Kit.view([Self.shop]), connection: "A", serial: 1)
    let switched = await kit.pass(.unread, connection: "B", serial: 2)
    #expect(switched.decision == .revoke && kit.store.state == nil)
    #expect(await kit.pass(Kit.view([Self.news]), connection: "B", serial: 2).decision == .activate)
    #expect(kit.shelf?.index.entries.map(\.origin) == ["https://news.example"])
  }

  @Test func aPhoneWithNoPasscodeHoldsNothing() async {
    let kit = Kit()
    kit.store.hasPasscode = false
    let report = await kit.pass(Kit.view([Self.shop]))
    #expect(report.storeFailed == 1 && kit.shelf == nil)
  }
}
