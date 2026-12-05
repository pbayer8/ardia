import Foundation

public enum SaveOffer {
  public enum Decision: String, Sendable {
    case nothing
    case save
    case update
  }

  public struct Budget: Sendable {
    public static let most = 5
    public static let window: TimeInterval = 10
    public let document: Int
    private var charged: [TimeInterval] = []

    public init(document: Int) {
      self.document = document
    }

    public mutating func charge(at now: TimeInterval) -> Bool {
      charged.removeAll { now - $0 >= Self.window || $0 > now }
      guard charged.count < Self.most else { return false }
      charged.append(now)
      return true
    }
  }

  public static let mostNeverSaved = 500
  public static let mostNeverSavedBytes = 256 * 1024

  public static func watchedOrigin(isPrivate: Bool, committedURL: String?, loginsLive: Bool, offersToSave: Bool, neverSaved: [String]) -> String? {
    guard !isPrivate, loginsLive, offersToSave, let committedURL, let origin = RequestedOrigin.canonical(committedURL), !neverSaved.contains(origin) else { return nil }
    return origin
  }

  public static func isEligible(isPrivate: Bool, loginsLive: Bool, offersToSave: Bool, sessionCurrent: Bool, neverSaved: [String], origin: String) -> Bool {
    !isPrivate && loginsLive && offersToSave && sessionCurrent && !neverSaved.contains(origin)
  }

  public static func decide(_ entries: [IndexEntry]?, owner: String, origin: String, username: String, sealed: String) -> Decision {
    guard let entries else { return .save }
    let same = entries.filter { bytes($0.owner, owner) && bytes($0.origin, origin) && bytes($0.username, username) }
    if same.contains(where: { bytes($0.sealed, sealed) }) { return .nothing }
    return same.isEmpty ? .save : .update
  }

  static func bytes(_ left: String, _ right: String) -> Bool {
    left.utf8.elementsEqual(right.utf8)
  }

  public static func token() -> String {
    (0..<16).map { _ in String(format: "%02x", UInt8.random(in: 0...255)) }.joined()
  }

  public static func neverSaving(_ origin: String, in list: [String]) -> [String] {
    var kept = list.filter { $0 != origin }
    kept.append(origin)
    return Array(kept.suffix(mostNeverSaved))
  }
}

@MainActor
public final class SaveOfferFlow {
  public private(set) var generation: UInt64 = 0

  public init() {}

  @discardableResult
  public func invalidate() -> UInt64 {
    generation &+= 1
    return generation
  }

  public func isCurrent(_ ticket: UInt64) -> Bool {
    generation == ticket
  }

  public func prepare<Seal>(
    owner: String,
    origin: String,
    username: String,
    hasLoginForm: @escaping @MainActor () async -> Bool,
    seal: @escaping @MainActor () async -> (sealed: String, value: Seal)?,
    entries: @escaping @MainActor () async -> [IndexEntry]?,
    eligible: @escaping @MainActor () -> Bool
  ) async -> (decision: SaveOffer.Decision, seal: Seal)? {
    let ticket = invalidate()
    guard eligible() else { return nil }
    if await hasLoginForm() { return nil }
    guard generation == ticket, eligible() else { return nil }
    guard let prepared = await seal(), generation == ticket, eligible() else { return nil }
    let rows = await entries()
    guard generation == ticket, eligible() else { return nil }
    let decision = SaveOffer.decide(rows, owner: owner, origin: origin, username: username, sealed: prepared.sealed)
    guard decision != .nothing else { return nil }
    return (decision, prepared.value)
  }
}
