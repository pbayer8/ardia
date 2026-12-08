import Foundation

public enum LoginFocusReport: Equatable, Sendable {
  case focus
  case blur

  public static func parse(_ body: Any?) -> LoginFocusReport? {
    guard let fields = body as? [String: Any], fields.count == 1, let kind = fields["kind"] as? String else { return nil }
    switch kind {
    case "focus": return .focus
    case "blur": return .blur
    default: return nil
    }
  }
}

public struct LoginFocusBudget: Sendable {
  public static let most = 20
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

public enum LoginOfferPresentation: Equatable, Sendable {
  public static let maxMenuRows = 8

  case single(PickerRow)
  case menu(rows: [PickerRow], total: Int, showsProfile: Bool, hasMore: Bool)

  public static func make(from rows: [PickerRow]) -> LoginOfferPresentation? {
    guard !rows.isEmpty else { return nil }
    if rows.count == 1 { return .single(rows[0]) }
    let shown = Array(rows.prefix(maxMenuRows))
    let showsProfile = Set(shown.map(\.profile)).count > 1
    return .menu(rows: shown, total: rows.count, showsProfile: showsProfile, hasMore: rows.count > maxMenuRows)
  }
}
