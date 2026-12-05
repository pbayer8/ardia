import Foundation

public enum LoginPicker {
  public static let mostRows = 500
  public static let longestSearch = 200

  public static func rows(shelf: LoginShelf?, requestOrigin: String?) -> [PickerRow] {
    guard let shelf, let requestOrigin, LoginOrigin.fillable(requestOrigin) else { return [] }
    var rows: [PickerRow] = []
    for entry in shelf.index.entries where entry.origin == requestOrigin && entry.isWellFormed {
      rows.append(PickerRow(pick: shelf.pick(entry), profile: entry.profile))
      if rows.count >= mostRows { break }
    }
    return rows.sorted { a, b in a.username != b.username ? a.username < b.username : a.profile < b.profile }
  }

  public static func matching(_ rows: [PickerRow], search: String) -> [PickerRow] {
    let needle = String(search.prefix(longestSearch)).lowercased().trimmingCharacters(in: .whitespacesAndNewlines)
    guard !needle.isEmpty else { return rows }
    return rows.filter { row in [row.username.lowercased(), row.profile.lowercased()].contains { $0.contains(needle) } }
  }
}
