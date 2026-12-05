import Foundation

public struct LoginFiles: Sendable {
  public let directory: URL

  public init(directory: URL) {
    self.directory = directory
  }

  public static var shared: LoginFiles? {
    FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first.map {
      LoginFiles(directory: $0.appending(path: "Ardia/InAppLogins", directoryHint: .isDirectory))
    }
  }

  var indexURL: URL { directory.appending(path: "index") }
  var offURL: URL { directory.appending(path: "off") }
  var enabledURL: URL { directory.appending(path: "enabled") }

  public var isEnabled: Bool { RegularFile.read(enabledURL, limit: 1) == Data([1]) }

  public func setEnabled(_ on: Bool) throws {
    if !on {
      guard unlink(enabledURL.path) == 0 || errno == ENOENT else { throw StoreFailure(errno) }
      return
    }
    try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    var folder = directory
    var values = URLResourceValues()
    values.isExcludedFromBackup = true
    try folder.setResourceValues(values)
    try Data([1]).write(to: enabledURL, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
    guard isEnabled == on else { throw StoreFailure(-5) }
  }

  var saveOffersURL: URL { directory.appending(path: "save-offers") }
  var neverSavedURL: URL { directory.appending(path: "never-saved") }

  public var offersToSave: Bool { RegularFile.read(saveOffersURL, limit: 1) != Data([0]) }

  public func setOffersToSave(_ on: Bool) throws {
    if on {
      guard unlink(saveOffersURL.path) == 0 || errno == ENOENT else { throw StoreFailure(errno) }
      return
    }
    try writePreference(Data([0]), to: saveOffersURL)
    guard !offersToSave else { throw StoreFailure(-5) }
  }

  public var neverSaved: [String] {
    guard let data = RegularFile.read(neverSavedURL, limit: SaveOffer.mostNeverSavedBytes),
          let origins = try? JSONDecoder().decode([String].self, from: data)
    else { return [] }
    return Array(origins.filter(LoginOrigin.fillable).suffix(SaveOffer.mostNeverSaved))
  }

  public func setNeverSaved(_ origins: [String]) throws {
    let kept = Array(origins.filter(LoginOrigin.fillable).suffix(SaveOffer.mostNeverSaved))
    if kept.isEmpty {
      guard unlink(neverSavedURL.path) == 0 || errno == ENOENT else { throw StoreFailure(errno) }
      return
    }
    try writePreference(JSONEncoder().encode(kept), to: neverSavedURL)
    guard neverSaved == kept else { throw StoreFailure(-5) }
  }

  private func writePreference(_ data: Data, to url: URL) throws {
    try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    var folder = directory
    var values = URLResourceValues()
    values.isExcludedFromBackup = true
    try folder.setResourceValues(values)
    try data.write(to: url, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
  }

  public func writeIndex(_ data: Data) throws {
    let manager = FileManager.default
    try manager.createDirectory(at: directory, withIntermediateDirectories: true)
    var folder = directory
    var values = URLResourceValues()
    values.isExcludedFromBackup = true
    try? folder.setResourceValues(values)
    let temporary = directory.appending(path: ".\(UUID().uuidString).tmp")
    guard manager.createFile(atPath: temporary.path, contents: nil, attributes: [.protectionKey: FileProtectionType.complete]) else { throw StoreFailure(-2) }
    do {
      let handle = try FileHandle(forWritingTo: temporary)
      try handle.write(contentsOf: data)
      try handle.synchronize()
      try handle.close()
      guard rename(temporary.path, indexURL.path) == 0 else { throw StoreFailure(-3) }
    } catch {
      try? manager.removeItem(at: temporary)
      throw error
    }
  }

  public func readIndex() -> Data? {
    RegularFile.read(indexURL, limit: LoginIndex.mostFileBytes)
  }

  @discardableResult
  public func removeIndex() -> Bool {
    try? FileManager.default.removeItem(at: indexURL)
    return !FileManager.default.fileExists(atPath: indexURL.path)
  }

  public func removeStrandedTemps() {
    let manager = FileManager.default
    for name in (try? manager.contentsOfDirectory(atPath: directory.path)) ?? [] where name.hasPrefix(".") && name.hasSuffix(".tmp") {
      try? manager.removeItem(at: directory.appending(path: name))
    }
  }

  public var isOff: Bool { FileManager.default.fileExists(atPath: offURL.path) }

  public func setOff() throws {
    try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    guard FileManager.default.createFile(atPath: offURL.path, contents: Data(), attributes: [.protectionKey: FileProtectionType.completeUntilFirstUserAuthentication]) else { throw StoreFailure(-4) }
  }

  public func clearOff() throws {
    guard isOff else { return }
    try FileManager.default.removeItem(at: offURL)
  }
}
