import CryptoKit
import Foundation
import Testing
@testable import ArdiaPasswords

@Suite struct LoginsRulesTests {
  static let table = """
    yes  *       *  *           *        revoke
    no   *       -  *           *        revoke
    no   off     A  *           *        revoke
    no   *       A  malformed   *        revoke
    no   *       A  boundB      *        revoke
    no   *       A  unavailable *        hold
    no   unknown A  *           *        hold
    no   on      A  *           unread   hold
    no   on      A  none        current  activate
    no   on      A  boundSame   current  hold
    no   on      A  boundOther  current  replace
    """

  @Test func round5_everyInputCombinationDecidesByTheFirstTableRowThatMatches() {
    let rows = Self.table.split(separator: "\n").map { $0.split(separator: " ").map(String.init) }
    let offered = OfferedLogins(entries: [], truncated: false)
    var checked = 0
    for pending in ["yes", "no"] {
      for provider in ProviderState.allCases {
        for connection in ["-", "A"] {
          for state in ["none", "boundSame", "boundOther", "boundB", "unavailable", "malformed"] {
            for view in ["unread", "current"] {
              let values = [pending, provider.rawValue, connection, state, view]
              let row = rows.first { row in zip(row.prefix(5), values).allSatisfy { $0 == "*" || $0 == $1 } }
              #expect(row != nil, "no row for \(values)")
              let binding: StateBinding = switch state {
              case "none": .none
              case "boundSame": .bound(connection: "A", content: offered.content)
              case "boundOther": .bound(connection: "A", content: String(repeating: "0", count: 64))
              case "boundB": .bound(connection: "B", content: offered.content)
              case "unavailable": .unavailable
              default: .malformed
              }
              let decision = LoginsRules.decide(revokeOwed: pending == "yes", provider: provider, connection: connection == "-" ? nil : "A", state: binding, view: view == "unread" ? .unread : .current(offered))
              #expect(decision.rawValue == row?.last, "\(values)")
              checked += 1
            }
          }
        }
      }
    }
    #expect(checked == 144)
  }
}
