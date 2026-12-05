import CryptoKit
import Foundation
import Testing
@testable import ArdiaPasswords

@Suite(.offPool) struct LoginRecordTests {
  static func seal(_ i: Int = 0) -> String { TestSealer.seal("pw\(i)", origin: "https://x.example", username: "u") }

  @Test func linkedOwnersCountOnceAndTwoProfilesWithTheSameLoginStayTwo() {
    let shop = SyncedLoginInput(origin: "https://shop.example", username: "ada", sealed: Self.seal())
    let offered = LoginRecords.offered([OwnerLogins(owner: "personal", ownerName: "Personal", logins: [shop]), OwnerLogins(owner: "personal", ownerName: "Personal", logins: [shop]), OwnerLogins(owner: "work", ownerName: "Work", logins: [shop])])
    #expect(offered.entries.count == 2)
    #expect(Set(offered.entries.map(\.profile)) == ["Personal", "Work"])
  }

  @Test func refusesHostileOriginsUsernamesOwnersAndSeals() {
    var logins: [SyncedLoginInput] = []
    for hostile in HostileCorpus.strings {
      logins.append(SyncedLoginInput(origin: hostile, username: "ada", sealed: Self.seal()))
      logins.append(SyncedLoginInput(origin: "https://\(hostile)", username: "ada", sealed: Self.seal()))
      logins.append(SyncedLoginInput(origin: "https://shop.example", username: "a\(hostile)", sealed: Self.seal()))
      logins.append(SyncedLoginInput(origin: "https://shop.example", username: "s", sealed: hostile))
    }
    logins.append(SyncedLoginInput(origin: "https://shop.example", username: String(repeating: "u", count: LoginRecords.longestUsername + 1), sealed: Self.seal()))
    logins.append(SyncedLoginInput(origin: "https://shop.example", username: "control", sealed: Self.seal()))
    let offered = LoginRecords.offered([OwnerLogins(owner: "personal", ownerName: "Personal\u{202E}\n", logins: logins)])
    #expect(offered.entries.map(\.username).contains("control"), "the guard still admits a well-formed row")
    #expect(offered.entries.allSatisfy { $0.isWellFormed })
    #expect(offered.entries.allSatisfy { $0.profile == "Personal" })
    #expect(LoginRecords.offered([OwnerLogins(owner: "../etc", ownerName: "X", logins: [SyncedLoginInput(origin: "https://shop.example", username: "ada", sealed: Self.seal())])]).entries.isEmpty)
  }

  @Test func round5_finding6_onlyBase64SealsAreOfferedAndUTF8BytesFillTheBudget() {
    for bad in [String(repeating: "\"", count: 4000), String(repeating: "\u{1}", count: 4000), "QUJD\n", "QUJD=", "QU JD", "QUJ", "QUJD===", "=QUJ", "QUJD!", "QUJ\u{00E9}", String(repeating: "A", count: LoginRecords.longestSealed + 4)] {
      #expect(!LoginRecords.isSeal(bad), "\(bad.prefix(8).debugDescription)")
    }
    #expect(LoginRecords.isSeal(Self.seal()) && LoginRecords.isSeal("AQ" + String(repeating: "A", count: LoginRecords.longestSealed - 2)))
    let name = String(repeating: "ü", count: 90)
    let seal = "AQ" + String(repeating: "A", count: LoginRecords.longestSealed - 2)
    let many = (0..<600).map { SyncedLoginInput(origin: "https://s\(String(format: "%04d", $0)).example", username: name, sealed: seal) }
    let offered = LoginRecords.offered([OwnerLogins(owner: "a", ownerName: name, logins: many)])
    let perRow = LoginRecords.escapedBytes("https://s0000.example") + name.utf8.count + seal.utf8.count
    #expect(offered.entries.count == LoginRecords.mostLoginBytes / perRow && offered.truncated, "\(offered.entries.count)")
    #expect(offered.entries.reduce(0) { $0 + $1.charge } <= LoginRecords.mostLoginBytes)
  }

  @Test func round5_finding6_ownersWithNoLoginsTakeNoSlotAndOneBudgetCuts() {
    var owners = (0..<400).map { OwnerLogins(owner: "e\($0)", ownerName: "P", logins: []) }
    owners.append(OwnerLogins(owner: "last", ownerName: "Last", logins: [SyncedLoginInput(origin: "https://x.example", username: "u", sealed: Self.seal())]))
    let offered = LoginRecords.offered(owners)
    #expect(offered.entries.count == 1 && !offered.truncated)
    let many = (0..<(LoginRecords.mostLogins + 3)).map { SyncedLoginInput(origin: "https://site\($0).example", username: "u", sealed: Self.seal($0)) }
    let cut = LoginRecords.offered([OwnerLogins(owner: "a", ownerName: "A", logins: many)])
    #expect(cut.entries.count == LoginRecords.mostLogins && cut.truncated)
    let crowd = (0...LoginRecords.mostOwners).map { OwnerLogins(owner: "o\($0)", ownerName: "P", logins: [SyncedLoginInput(origin: "https://x\($0).example", username: "u", sealed: Self.seal($0))]) }
    #expect(LoginRecords.offered(crowd).entries.count == LoginRecords.mostOwners && LoginRecords.offered(crowd).truncated)
  }

  @Test func round6_blocker4_theWorstListAtTheLimitsFitsTheIndexFile() throws {
    let username = String(repeating: "\"", count: LoginRecords.longestUsername / 2)
    let profile = String(repeating: "\"", count: LoginRecords.longestProfileNameBytes)
    let owner = String(repeating: "o", count: LoginRecords.longestOwner)
    let origin = { (i: Int) in "https://w\(String(format: "%04d", i)).example" }
    let perLogin = LoginRecords.mostLoginBytes / LoginRecords.mostLogins
    #expect(LoginRecords.usernameFits(username) && !LoginRecords.usernameFits(username + "\""), "a username is bounded by its escaped bytes")
    func written(sealLength: Int) throws -> (count: Int, truncated: Bool) {
      let seal = "AQ" + String(repeating: "/", count: sealLength - 2)
      let logins = (0..<LoginRecords.mostLogins).map { SyncedLoginInput(origin: origin($0), username: username, sealed: seal) }
      let offered = LoginRecords.offered([OwnerLogins(owner: owner, ownerName: profile, logins: logins)])
      #expect(offered.entries.allSatisfy { $0.profile == profile })
      #expect(offered.entries.reduce(0) { $0 + $1.charge } <= LoginRecords.mostLoginBytes)
      let key = SymmetricKey(size: .bits256)
      let activation = UUID().uuidString
      let index = LoginIndex(activation: activation, connection: String(repeating: "/", count: LoginRecords.longestConnection), truncated: offered.truncated, entries: offered.entries)
      let sealed = try #require(index.sealed(with: key), "\(offered.entries.count) rows of seals \(sealLength) long fit the file")
      #expect(sealed.count <= LoginIndex.mostFileBytes)
      let state = LoginsState(activation: activation, connection: index.connection, serial: 1, content: offered.content, digest: LoginRecords.digest(sealed), indexKey: key.withUnsafeBytes { Data($0) })
      #expect(LoginIndex.open(sealed, state: state)?.entries.count == offered.entries.count)
      return (offered.entries.count, offered.truncated)
    }
    let atTheLimits = try written(sealLength: (perLogin - LoginRecords.escapedBytes(origin(0)) - LoginRecords.escapedBytes(username)) / 8 * 4)
    #expect(atTheLimits.count == LoginRecords.mostLogins && !atTheLimits.truncated)
    let sizedByRawBytes = try written(sealLength: (perLogin - origin(0).utf8.count - username.utf8.count) / 4 * 4)
    #expect(sizedByRawBytes.truncated && sizedByRawBytes.count < LoginRecords.mostLogins)
    #expect(LoginIndex.mostFileBytes == LoginRecords.mostLoginBytes + LoginRecords.mostLogins * LoginRecords.rowOverhead + LoginRecords.indexHeaderBytes)
  }

  @Test func round5_theIndexReaderEnforcesTheSameAggregateBound() throws {
    let key = SymmetricKey(size: .bits256)
    let activation = UUID().uuidString
    let entries = (0...LoginRecords.mostLogins).map { i in IndexEntry(id: LoginRecords.recordId(owner: "a", origin: "https://s\(i).example", username: "u"), owner: "a", profile: "P", origin: "https://s\(i).example", username: "u", sealed: Self.seal(i)) }
    let index = LoginIndex(activation: activation, connection: "A", truncated: false, entries: entries)
    let sealed = try #require(index.sealed(with: key))
    let state = LoginsState(activation: activation, connection: "A", serial: 1, content: OfferedLogins(entries: entries, truncated: false).content, digest: LoginRecords.digest(sealed), indexKey: key.withUnsafeBytes { Data($0) })
    #expect(LoginIndex.open(sealed, state: state) == nil, "one record past the bound")
  }
}
