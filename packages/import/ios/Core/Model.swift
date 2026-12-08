import Foundation
public enum ImportKind: String, Codable, CaseIterable, Sendable { case bookmarks, history, tabs, passwords, cookies, autofill, spaces, pinnedTabs, favorites, linkRules, archive }
public struct BookmarkNode: Codable, Equatable, Sendable {
  public enum NodeType: String, Codable, Sendable { case folder, url }
  public var type: NodeType
  public var title: String
  public var url: String?; public var dateAdded: Double?; public var children: [BookmarkNode]?; public var role: String?; public var pageTitle: String?
  public var icon: String? = nil
  public var color: String? = nil
  public static func folder(_ title: String, _ children: [BookmarkNode], role: String? = nil, dateAdded: Double? = nil) -> BookmarkNode {
    BookmarkNode(type: .folder, title: title, url: nil, dateAdded: dateAdded, children: children, role: role, pageTitle: nil) }
  public static func link(_ title: String, _ url: String, dateAdded: Double? = nil) -> BookmarkNode {
    BookmarkNode(type: .url, title: title, url: url, dateAdded: dateAdded, children: nil, role: nil, pageTitle: nil) }
  public var linkCount: Int { type == .url ? 1 : (children ?? []).reduce(0) { $0 + $1.linkCount } } }
public struct ImportCoreRead: Codable, Equatable, Sendable {
  public enum Format: String, Codable, Sendable { case chromiumBookmarks = "chromium_bookmarks" }
  public enum Backend: String, Codable, Sendable { case rust, native }
  public enum Outcome: String, Codable, Sendable { case ok, notFound, unreadable, tooLarge, argument }
  public var format: Format
  public var backend: Backend
  public var outcome: Outcome
}
public enum ImportError: Error, Equatable, CustomStringConvertible {
  case cancelled
  case notFound(String)
  case unreadable(String)
  case unsupported(String)
  case locked(String)
  case notRunning(String)
  public var code: String {
    switch self {
    case .cancelled: "cancelled"
    case .notFound: "notFound"
    case .unreadable: "unreadable"
    case .unsupported: "unsupported"
    case .locked: "locked"
    case .notRunning: "notRunning" } }
  public var description: String {
    switch self { case .cancelled: "Import cancelled" case .notFound(let s), .unreadable(let s), .unsupported(let s), .locked(let s), .notRunning(let s): s } }
}
enum Time {
  static func fromWebKit(_ micros: Int64) -> Double? { guard micros > 0 else { return nil };  return Double(micros - 11_644_473_600_000_000) / 1000 }
  static func fromWebKit(_ string: String?) -> Double? { string.flatMap { Int64($0) }.flatMap { fromWebKit($0) } } }
enum Hex {
  static func color(skColor: Int) -> String { let v = UInt32(truncatingIfNeeded: skColor);  return String(format: "#%02X%02X%02X", (v >> 16) & 0xFF, (v >> 8) & 0xFF, v & 0xFF) }
}