import Foundation

public protocol LoginStore: Sendable {
  func readState() -> StoreRead<LoginsState>
  func addState(_ state: LoginsState) throws
  func deleteState() throws
  func denyState() throws
  func addKey(_ key: inout Data, tag: KeyTag) throws
  func keyTag() -> StoreRead<KeyTag>
  func readKey(authenticatedWith context: AnyObject) -> KeyRead
  func deleteAll() throws
}
