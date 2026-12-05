import CryptoKit
import Foundation

public enum LoginsRules {
  public static func decide(revokeOwed: Bool, provider: ProviderState, connection: String?, state: StateBinding, view: LoginsView) -> PublishDecision {
    if revokeOwed { return .revoke }
    guard let connection else { return .revoke }
    if provider == .off { return .revoke }
    switch state {
    case .malformed: return .revoke
    case .bound(let written, _) where written != connection: return .revoke
    case .unavailable: return .hold
    case .none, .bound: break
    }
    if provider == .unknown { return .hold }
    guard case .current(let offered) = view else { return .hold }
    guard case .bound(_, let content) = state else { return .activate }
    return content == offered.content ? .hold : .replace
  }
}
