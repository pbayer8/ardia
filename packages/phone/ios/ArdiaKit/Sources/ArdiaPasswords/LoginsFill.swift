import Foundation

public enum LoginsFill {
  public static let lockWait = 2.0

  public static func shelf(store: any LoginStore, files: LoginFiles) -> LoginShelf? {
    guard !files.isOff, case .value(let state) = store.readState(), let file = files.readIndex(), let index = LoginIndex.open(file, state: state) else { return nil }
    return LoginShelf(state: state, index: index)
  }

  public static func complete(_ pick: LoginPick, requestOrigin: String?, context: AnyObject, store: any LoginStore, files: LoginFiles, lock: VaultLock, lockWait: Double = lockWait, expectedContent: String? = nil, deliver: (String, String) -> Bool) -> FillOutcome {
    guard let requestOrigin, LoginOrigin.fillable(requestOrigin), pick.origin == requestOrigin else { return .refused(.origin) }
    var key: Data
    let tag: KeyTag
    switch store.readKey(authenticatedWith: context) {
    case .key(let data, let read):
      key = data
      tag = read
    case .cancelled: return .refused(.cancelled)
    case .missing, .refused: return .refused(.key)
    }
    defer { VaultSecrets.wipe(&key) }
    guard tag.activation == pick.activation else { return .refused(.stale) }
    let outcome = lock.held(within: lockWait) { () -> FillOutcome in
      guard let shelf = shelf(store: store, files: files) else { return .refused(.off) }
      guard expectedContent == nil || shelf.state.content == expectedContent else { return .refused(.stale) }
      guard shelf.state.activation == pick.activation, tag == KeyTag(activation: shelf.state.activation, connection: shelf.state.connection) else { return .refused(.stale) }
      guard let entry = shelf.entry(id: pick.id), entry.origin == pick.origin, entry.username == pick.username else { return .refused(.stale) }
      guard let password = try? SealedPassword.open(entry.sealed, origin: entry.origin, username: entry.username, key: key) else { return .refused(.open) }
      return deliver(entry.username, password) ? .filled : .refused(.claimed)
    }
    return outcome ?? .refused(.lockBusy)
  }
}
