import ArdiaPasswords
import ArdiaShared
import ArdiaSyncCore
import Foundation
import JavaScriptCore
import Testing
@testable import ArdiaSync

@MainActor
protocol SyncLoginsFixture {}

@MainActor
extension SyncLoginsFixture {
  static var personal: String { "personal000000000000000000" }

  static var work: String { "work00000000000000000000000" }

  static var linked: String { "linked0000000000000000000000" }

  func seal(_ mac: FakeMac, _ origin: String, _ username: String, _ password: String, boundTo bound: String? = nil) throws -> String {
    let sealed = try mac.keys.sealPassword(password, origin: bound ?? origin, username: username)
    let value = try JSONSerialization.data(withJSONObject: ["o": origin, "u": username, "s": sealed])
    return String(decoding: value, as: UTF8.self)
  }

  func key(_ origin: String, _ username: String) -> String { "pws:\(origin)\n\(username)" }

  func seeded(_ sandbox: Sandbox, entropy: Data) async throws -> FakeMac {
    let mac = try await FakeMac(folder: sandbox.folder, entropy: entropy)
    try await mac.put("app", "dev:\(mac.device)", #"{"n":"MacBook Pro"}"#)
    try await mac.put("app", "prof:\(Self.personal)", #"{"n":"Personal","c":"blue","i":null,"d":true}"#)
    try await mac.put("app", "prof:\(Self.work)", #"{"n":"Work","c":"red","i":null,"d":false}"#)
    try await mac.put("app", "prof:\(Self.linked)", #"{"n":"Linked","c":"green","i":null,"d":false}"#)
    try await mac.put("app", "share:\(Self.linked)", "{\"o\":\"\(Self.personal)\"}")
    let p = "p:\(Self.personal)", w = "p:\(Self.work)"
    try await mac.put(p, key("https://shop.example", "ada"), seal(mac, "https://shop.example", "ada", "shop-secret"))
    try await mac.put(p, key("https://bank.example:8443", ""), seal(mac, "https://bank.example:8443", "", "bank-secret"))
    try await mac.put(p, key("http://plain.example", "ada"), seal(mac, "http://plain.example", "ada", "plain-secret"))
    try await mac.put(w, key("https://shop.example", "ada"), seal(mac, "https://shop.example", "ada", "work-secret"))
    try await mac.put(w, key("https://swapped.example", "ada"), seal(mac, "https://swapped.example", "ada", "wrong-binding", boundTo: "https://other.example"))
    try await mac.sync(["app", p, w, "p:\(Self.linked)"])
    return mac
  }

  func joined(_ sandbox: Sandbox, entropy: Data) async throws -> SyncService {
    let service = SyncService(directory: sandbox.state, keyStore: FileKeyStore(directory: sandbox.keys))
    service.withoutWallClockDeadline()
    service.source = FakeSource()
    try #require(await service.connect(phrase: RecoveryPhrase.words(for: entropy).joined(separator: " "), folder: sandbox.root) == .connected)
    await service.syncNow()
    return service
  }

  static var repoRoot: URL {
    var url = URL(filePath: #filePath)
    while url.path != "/", !FileManager.default.fileExists(atPath: url.appending(path: "scripts/security/hostile-inputs.mjs").path) { url.deleteLastPathComponent() }
    return url
  }

  func firstTransitionTimesOutOn(_ service: SyncService) -> Gate {
    let deadline = Gate()
    let transitions = Counter()
    service.transitionDeadlineElapsed = {
      if transitions.next() == 0 {
        await deadline.wait()
      } else {
        try? await Task.sleep(for: SyncService.transitionDeadline)
      }
    }
    return deadline
  }

  func settle(_ driver: LoginsDriver, sourceLocation: SourceLocation = #_sourceLocation) async {
    await Checkpoint.reached("the driver caught up with the service", sourceLocation: sourceLocation) {
      await driver.idle()
      guard driver.isActive, driver.canRun(), driver.service.isStarted else { return true }
      guard let last = driver.lastInputs else { return false }
      return last.view == driver.service.loginsView && last.connection == driver.service.loginsConnection
    }
    await driver.idle()
  }

  func startingOver(_ sandbox: Sandbox, entropy: Data) async throws -> (SyncService, RecordingKeys) {
    let service = try await joined(sandbox, entropy: entropy)
    await service.close()
    try Data(repeating: 7, count: 512).write(to: sandbox.state.appendingPathComponent("sync-state.nns"))
    let keys = RecordingKeys(FileKeyStore(directory: sandbox.keys))
    let relaunched = SyncService(directory: sandbox.state, keyStore: keys)
    relaunched.withoutWallClockDeadline()
    relaunched.source = FakeSource()
    return (relaunched, keys)
  }
}
