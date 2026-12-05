import Foundation

public struct LoginShelf: Sendable, Equatable {
  public let state: LoginsState
  public let index: LoginIndex

  public func pick(_ entry: IndexEntry) -> LoginPick {
    LoginPick(activation: state.activation, id: entry.id, origin: entry.origin, username: entry.username)
  }

  public func entry(id: String) -> IndexEntry? {
    index.entries.first { $0.id == id }
  }
}
