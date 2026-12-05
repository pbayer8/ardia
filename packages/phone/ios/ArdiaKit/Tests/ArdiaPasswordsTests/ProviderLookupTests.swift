import CryptoKit
import Foundation
import Testing
@testable import ArdiaPasswords

@Suite struct ProviderLookupTests {
  @Test func round5_aLookupThatNeverAnswersIsUnknown() async {
    let started = ContinuousClock.now
    #expect(await ProviderLookup { try? await Task.sleep(for: .seconds(60)); return true }.state(epoch: 0, within: 0.05) == .unknown)
    #expect(ContinuousClock.now - started < .seconds(5))
    #expect(await ProviderLookup { true }.state(epoch: 0, within: 5) == .on)
    #expect(await ProviderLookup { false }.state(epoch: 0, within: 5) == .off)
  }

  @Test func round7_blocker3_anAnswerFromALookupThatBeganInAnOlderEpochIsNeverUsed() async throws {
    let reads = EventLog()
    let slowOn = Gate()
    defer { slowOn.release() }
    let lookup = ProviderLookup {
      reads.add("read")
      if reads.count("read") == 1 {
        await slowOn.wait()
        return true
      }
      return false
    }
    defer { slowOn.release() }
    let before = Task { await lookup.state(epoch: 0, within: 5) }
    try #require(await Checkpoint.reached("the old epoch's read started") { reads.count("read") == 1 })
    let after = Task { await lookup.state(epoch: 1, within: 5) }
    try #require(await Checkpoint.reached("both epochs' callers wait on the old read") { await lookup.waiters == 2 })
    slowOn.release()
    #expect(await before.value == .on, "the caller of the old epoch gets its own answer")
    #expect(await after.value == .off, "a caller of the new epoch waits for the old read to end and reads again")
    #expect(reads.count("read") == 2)
  }

  @Test func round7_blocker3_aNativeCallThatNeverAnswersDoesNotBlockLaterCallers() async {
    let reads = EventLog()
    let never = Gate()
    defer { never.release() }
    let lookup = ProviderLookup {
      reads.add("read")
      if reads.count("read") == 1 { await never.wait() }
      return true
    }
    #expect(await lookup.state(epoch: 0, within: 0.05) == .unknown)
    #expect(await lookup.state(epoch: 0, within: 5) == .on, "a later caller starts a fresh read")
    #expect(reads.count("read") == 2)
    #expect(await lookup.waiters == 0)
    never.release()
  }

  @Test func review2_anOffAnswerOlderThanAnOnAnswerNeverCountsAsTheNewest() async {
    let reads = EventLog()
    let answers = [false, true, false]
    let lookup = ProviderLookup {
      reads.add("read")
      return answers[min(reads.count("read"), answers.count) - 1]
    }
    let older = await lookup.observe(epoch: 0, within: 5)
    #expect(older.state == .off)
    #expect(await lookup.offIsNewest(older), "nothing newer has answered yet")
    let newer = await lookup.observe(epoch: 1, within: 5)
    #expect(newer.state == .on && newer.read > older.read)
    #expect(!(await lookup.offIsNewest(older)), "an off answer from a read older than an on answer never revokes")
    let latest = await lookup.observe(epoch: 2, within: 5)
    let latestIsNewest = await lookup.offIsNewest(latest)
    #expect(latest.state == .off && latestIsNewest, "an off answer newer than every on answer still revokes")
    #expect(!(await lookup.offIsNewest(newer)), "an on answer is never an off")
  }

  @Test func round7_atMostOneAbandonedReadStaysOutstanding() async throws {
    let reads = EventLog()
    let answer = Gate()
    defer { answer.release() }
    let lookup = ProviderLookup {
      reads.add("read")
      await answer.wait()
      return true
    }
    for _ in 0..<20 {
      #expect(await lookup.state(epoch: 0, within: 0.01) == .unknown)
    }
    #expect(reads.count("read") == 2, "one abandoned read and one running read, however many callers time out")
    #expect(await lookup.nativeReadsInFlight == 2)
    #expect(await lookup.waiters == 0, "a caller that timed out leaves nothing waiting")
    async let shared = lookup.state(epoch: 0, within: 5)
    try #require(await Checkpoint.reached("the new caller joined the running read") { await lookup.waiters == 1 })
    answer.release()
    #expect(await shared == .on && reads.count("read") == 2)
    try #require(await Checkpoint.reached("both native reads ended") { await lookup.nativeReadsInFlight == 0 })
    #expect(await lookup.state(epoch: 0, within: 5) == .on && reads.count("read") == 3, "a finished read starts fresh")
  }

  @Test func round5_finding7_noIdentityRegistrySymbolsRemain() throws {
    let roots = ["packages/phone/ios", "apps/phone/ios/Ardia"].map { RepoFiles.root.appending(path: $0) }
    var found: [String] = []
    var unreadable: [String] = []
    var scanned = 0
    for root in roots {
      var isDirectory: ObjCBool = false
      try #require(FileManager.default.fileExists(atPath: root.path, isDirectory: &isDirectory) && isDirectory.boolValue, "\(root.path) is a folder")
      let walker = try #require(FileManager.default.enumerator(at: root, includingPropertiesForKeys: nil) { url, error in
        unreadable.append("\(url.path): \(error)")
        return true
      })
      while let url = walker.nextObject() as? URL {
        guard url.pathExtension == "swift", !url.path.contains("/Tests/") else { continue }
        let text = try String(contentsOf: url, encoding: .utf8)
        scanned += 1
        for symbol in ["IdentityRegistry", "replaceCredentialIdentities", "removeAllCredentialIdentities", "removeCredentialIdentities", "ArdiaLoginsRegisterIdentities", "ASPasswordCredentialIdentity("] where text.contains(symbol) {
          found.append("\(url.lastPathComponent): \(symbol)")
        }
      }
    }
    #expect(unreadable == [])
    #expect(scanned > 20, "the scan read the production sources")
    #expect(found == [])
  }
}
