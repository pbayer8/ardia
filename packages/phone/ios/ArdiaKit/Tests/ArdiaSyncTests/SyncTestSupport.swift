import ArdiaShared
import ArdiaSyncCore
import Foundation
@testable import ArdiaSync

final class Sandbox {
  let root: URL
  var folder: URL { root.appendingPathComponent("Ardia Sync", isDirectory: true) }
  var state: URL { root.appendingPathComponent("State", isDirectory: true) }
  var keys: URL { root.appendingPathComponent("Keys", isDirectory: true) }

  init() throws {
    root = FileManager.default.temporaryDirectory.appendingPathComponent("ardia-sync-\(UUID().uuidString)", isDirectory: true)
    try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
  }

  func remove() {
    try? FileManager.default.removeItem(at: root)
  }

  func contents(_ url: URL) -> [String] {
    ((try? FileManager.default.contentsOfDirectory(atPath: url.path)) ?? []).sorted()
  }
}

@MainActor
final class FakeSource: LocalBrowsingSource {
  var tabs: [LocalTabRecord] = []
  var visits: [LocalVisitRecord] = []
  var received: [ReceivedTab] = []
  var savesReceived = true
  var removed: [(urls: Set<String>, profile: String?)] = []
  var visitFetches: [Date] = []
  var ready = true
  var failsRemovals = false
  var reads = 0

  func beginRead() throws {
    guard ready else { throw LocalBrowsingNotReady() }
    reads += 1
  }

  func syncedTabs() -> [LocalTabRecord] { tabs }
  var urlFetches: [Set<String>] = []

  func syncedVisits(since: Date) -> [LocalVisitRecord] {
    visitFetches.append(since)
    return visits.filter { $0.visitedAt.contains { $0 >= since } }
  }

  func syncedVisits(urls: Set<String>) -> [LocalVisitRecord] {
    urlFetches.append(urls)
    return visits.filter { urls.contains($0.url) }
  }
  func removeVisits(urls: Set<String>, profileSyncId: String?) throws {
    if failsRemovals { throw CocoaError(.fileWriteUnknown) }
    removed.append((urls, profileSyncId))
  }
  func receive(_ tabs: [ReceivedTab]) -> Bool {
    received += tabs
    return savesReceived
  }
}

final class FakeMac: @unchecked Sendable {
  let device = "macbookpro0000000000000000"
  let vault: SyncVault
  let keys: SyncKeys
  var clock: TestClock?
  private let script: ScriptEngine
  private let queue: DispatchQueue

  static let source = """
  (() => {
    const S = globalThis.ArdiaSync;
    const scopes = {};
    const stores = {};
    let clock = null;
    let current = null;
    const now = () => current ?? Date.now();
    const transport = {
      read: async (scope, known) => JSON.parse(__host.read(scope, JSON.stringify(known))),
      write: async (scope, payload) => __host.write(scope, payload),
      remove: async (scope, ids) => { __host.remove(scope, JSON.stringify(ids)); },
    };
    const adapter = (scope) => {
      const store = (stores[scope] ??= {});
      return {
        prefix: "",
        extract: () => ({ values: new Map(Object.entries(store)) }),
        apply: (view, changed) => {
          for (const key of changed) {
            if (view.has(key)) store[key] = view.get(key);
            else delete store[key];
          }
        },
      };
    };
    S.macPut = ({ scope, key, value }) => { (stores[scope] ??= {})[key] = value; return true; };
    S.macDelete = ({ scope, key }) => { delete (stores[scope] ??= {})[key]; return true; };
    S.macStore = ({ scope }) => stores[scope] ?? {};
    S.macSync = async ({ device, scopes: list, at }) => {
      current = at ?? null;
      clock ??= new S.Clock(device, undefined, now);
      for (const scope of list) {
        await S.syncScope({ scope, state: (scopes[scope] ??= S.emptyScope()), transport, adapters: [adapter(scope)], clock, device, now });
      }
      return true;
    };
  })();
  """

  init(folder: URL, entropy: Data) async throws {
    let keys = SyncKeys(entropy: entropy)
    let vault = SyncVault(folder: folder, keys: keys)
    let queue = DispatchQueue(label: "FakeMac")
    let shared = UncheckedBox(vault)
    let made = try await OffMain.run(on: queue) { () -> UncheckedBox<ScriptEngine> in
      let vault = shared.value
      try vault.createChain()
      let script = try ScriptEngine(scripts: [.sync], extra: [Self.source])
      script.register("read") { arguments in
        try SyncHost.listingJSON(vault.read(scope: arguments[0], skipping: Set(JSONDecoder().decode([String].self, from: Data(arguments[1].utf8)))))
      }
      script.register("write") { arguments in try vault.write(scope: arguments[0], payload: Data(arguments[1].utf8)) }
      script.register("remove") { arguments in
        try vault.remove(scope: arguments[0], ids: JSONDecoder().decode([String].self, from: Data(arguments[1].utf8)))
        return ""
      }
      return UncheckedBox(script)
    }
    self.keys = keys
    self.vault = vault
    self.queue = queue
    self.script = made.value
  }

  func put(_ scope: String, _ key: String, _ valueJSON: String) async throws {
    let argument = #"{"scope":\#(json(scope)),"key":\#(json(key)),"value":\#(valueJSON)}"#
    try await OffMain.run(on: queue) { _ = try self.script.call(.sync, "macPut", json: [argument]) }
  }

  func delete(_ scope: String, _ key: String) async throws {
    let argument = #"{"scope":\#(json(scope)),"key":\#(json(key))}"#
    try await OffMain.run(on: queue) { _ = try self.script.call(.sync, "macDelete", json: [argument]) }
  }

  func sync(_ scopes: [String]) async throws {
    let list = String(decoding: try JSONEncoder().encode(scopes), as: UTF8.self)
    let at = clock.map { String(Int($0.now.millisecondsSince1970)) } ?? "null"
    let argument = #"{"device":\#(json(device)),"scopes":\#(list),"at":\#(at)}"#
    try await OffMain.run(on: queue) { _ = try self.script.callAsync(.sync, "macSync", json: [argument]) }
  }

  func store(_ scope: String) async throws -> [String: Any] {
    let argument = #"{"scope":\#(json(scope))}"#
    let text = try await OffMain.run(on: queue) { try self.script.call(.sync, "macStore", json: [argument]) }
    return try JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any] ?? [:]
  }

  func scopeFolder(_ scope: String) -> URL {
    vault.chainURL.appendingPathComponent(try! keys.scopeTag(scope), isDirectory: true)
  }

  func logs(_ scope: String, device: String) -> [(seq: Int, json: String)] {
    ((try? vault.read(scope: scope, skipping: []))?.files ?? []).compactMap { file in
      guard let object = try? JSONSerialization.jsonObject(with: file.payload) as? [String: Any],
            object["kind"] as? String == "log", object["device"] as? String == device, let seq = object["seq"] as? Int
      else { return nil }
      return (seq, String(decoding: file.payload, as: UTF8.self))
    }
    .sorted { $0.seq < $1.seq }
  }

  private func json(_ string: String) -> String {
    String(decoding: (try? JSONEncoder().encode(string)) ?? Data("\"\"".utf8), as: UTF8.self)
  }
}

final class TestClock: @unchecked Sendable {
  private let lock = NSLock()
  private var current = Date.now

  var now: Date { lock.withLock { current } }

  func advance(_ seconds: TimeInterval) {
    lock.withLock { current = current.addingTimeInterval(seconds) }
  }
}
