import ArdiaPasswords
import UIKit

@MainActor
final class PageLoginPicker: UITableViewController, UISearchResultsUpdating, UIAdaptivePresentationControllerDelegate {
  var onPick: ((LoginPick?) -> Void)?
  private let all: [PickerRow]
  private let origin: String
  private var rows: [PickerRow]
  private var picked = false

  init(rows: [PickerRow], origin: String) {
    all = rows
    self.rows = rows
    self.origin = origin
    super.init(style: .insetGrouped)
  }

  required init?(coder: NSCoder) { nil }

  override func viewDidLoad() {
    super.viewDidLoad()
    title = String(localized: "Fill Password")
    navigationItem.leftBarButtonItem = UIBarButtonItem(systemItem: .cancel, primaryAction: UIAction { [weak self] _ in self?.choose(nil) })
    if all.count > 6 {
      let search = UISearchController(searchResultsController: nil)
      search.searchResultsUpdater = self
      search.obscuresBackgroundDuringPresentation = false
      navigationItem.searchController = search
      navigationItem.hidesSearchBarWhenScrolling = false
    }
  }

  func updateSearchResults(for searchController: UISearchController) {
    rows = LoginPicker.matching(all, search: searchController.searchBar.text ?? "")
    tableView.reloadData()
  }

  func presentationControllerDidDismiss(_ presentationController: UIPresentationController) {
    choose(nil)
  }

  override func numberOfSections(in tableView: UITableView) -> Int { 1 }

  override func tableView(_ tableView: UITableView, titleForHeaderInSection section: Int) -> String? { origin }

  override func tableView(_ tableView: UITableView, titleForFooterInSection section: Int) -> String? {
    rows.isEmpty ? String(localized: "No passwords from your desktop for this site.") : nil
  }

  override func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int { rows.count }

  override func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
    let row = rows[indexPath.row]
    let cell = UITableViewCell(style: .subtitle, reuseIdentifier: nil)
    var content = cell.defaultContentConfiguration()
    content.text = row.username.isEmpty ? String(localized: "No username") : row.username
    content.secondaryText = row.profile
    content.secondaryTextProperties.color = .secondaryLabel
    cell.contentConfiguration = content
    return cell
  }

  override func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
    tableView.deselectRow(at: indexPath, animated: true)
    guard rows.indices.contains(indexPath.row) else { return }
    choose(rows[indexPath.row].pick)
  }

  private func choose(_ pick: LoginPick?) {
    guard !picked else { return }
    picked = true
    onPick?(pick)
  }
}
