import CoreGraphics
import Darwin
import Foundation
import ImageIO
import UniformTypeIdentifiers

@MainActor
public final class TabSnapshotStore {
  nonisolated public static let pointWidth = 390.0
  nonisolated static let pixelWidth = 600

  public let directory: URL
  private let cache = NSCache<NSString, CGImage>()
  private var deletedTabIDs = Set<UUID>()
  private var latestTickets: [UUID: Int] = [:]
  private var nextTicketValue = 0
  private let onAfterEncode: (@Sendable () async -> Void)?

  public convenience init(directory: URL = URL.cachesDirectory.appending(path: "TabSnapshots", directoryHint: .isDirectory)) {
    self.init(directory: directory, onAfterEncode: nil)
  }

  init(directory: URL, onAfterEncode: (@Sendable () async -> Void)? = nil) {
    self.directory = directory
    self.onAfterEncode = onAfterEncode
    cache.countLimit = 40
  }

  public func fileName(for tabID: UUID) -> String { "\(tabID.uuidString).jpg" }

  public func beginCapture(for tabID: UUID) -> Int {
    nextTicketValue += 1
    latestTickets[tabID] = nextTicketValue
    return nextTicketValue
  }

  public func invalidateCapture(for tabID: UUID) {
    nextTicketValue += 1
    latestTickets[tabID] = nextTicketValue
  }

  public func isCurrentCapture(_ ticket: Int, for tabID: UUID) -> Bool {
    !deletedTabIDs.contains(tabID) && latestTickets[tabID] == ticket
  }

  public func save(_ image: CGImage, scale: CGFloat, for tabID: UUID, ticket: Int? = nil) async -> String? {
    let name = fileName(for: tabID)
    let url = directory.appending(path: name)
    let directory = directory
    guard let staged = await Self.encodeTemporary(image, in: directory) else { return nil }
    if let onAfterEncode { await onAfterEncode() }
    guard !Task.isCancelled, !deletedTabIDs.contains(tabID), ticket == nil || latestTickets[tabID] == ticket else {
      await Self.removeFile(staged.temporary)
      return nil
    }
    guard Self.atomicRename(staged.temporary, to: url) else {
      await Self.removeFile(staged.temporary)
      return nil
    }
    cache.setObject(staged.image, forKey: name as NSString)
    return name
  }

  public func keepInMemory(_ image: CGImage, for tabID: UUID) -> String {
    let name = "memory-\(tabID.uuidString)"
    cache.setObject(Self.downscale(image, toWidth: Self.pixelWidth) ?? image, forKey: name as NSString)
    return name
  }

  public func image(named name: String) async -> CGImage? {
    if let cached = cache.object(forKey: name as NSString) { return cached }
    guard !name.hasPrefix("memory-") else { return nil }
    guard let image = await Self.decode(directory.appending(path: name)) else { return nil }
    cache.setObject(image, forKey: name as NSString)
    return image
  }

  public func removeTabs(_ tabIDs: [UUID]) {
    deletedTabIDs.formUnion(tabIDs)
    for tabID in tabIDs { latestTickets.removeValue(forKey: tabID) }
    remove(tabIDs.flatMap { [fileName(for: $0), "memory-\($0.uuidString)"] })
  }

  public func remove(_ names: [String]) {
    for name in names {
      cache.removeObject(forKey: name as NSString)
      try? FileManager.default.removeItem(at: directory.appending(path: name))
    }
  }

  private static func atomicRename(_ source: URL, to destination: URL) -> Bool {
    source.withUnsafeFileSystemRepresentation { src in
      guard let src else { return false }
      return destination.withUnsafeFileSystemRepresentation { dst in
        guard let dst else { return false }
        return Darwin.rename(src, dst) == 0
      }
    }
  }

  @concurrent
  static func encodeTemporary(_ image: CGImage, in directory: URL) async -> (image: CGImage, temporary: URL)? {
    let scaled = downscale(image, toWidth: pixelWidth) ?? image
    try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    let temporary = directory.appending(path: ".\(UUID().uuidString).jpg")
    guard let destination = CGImageDestinationCreateWithURL(temporary as CFURL, UTType.jpeg.identifier as CFString, 1, nil) else { return nil }
    CGImageDestinationAddImage(destination, scaled, [kCGImageDestinationLossyCompressionQuality: 0.72] as CFDictionary)
    guard CGImageDestinationFinalize(destination) else {
      try? FileManager.default.removeItem(at: temporary)
      return nil
    }
    return (scaled, temporary)
  }

  @concurrent
  static func removeFile(_ url: URL) async {
    try? FileManager.default.removeItem(at: url)
  }

  @concurrent
  static func decode(_ url: URL) async -> CGImage? {
    guard let source = CGImageSourceCreateWithURL(url as CFURL, nil) else { return nil }
    return CGImageSourceCreateImageAtIndex(source, 0, [kCGImageSourceShouldCacheImmediately: true] as CFDictionary)
  }

  nonisolated static func downscale(_ image: CGImage, toWidth width: Int) -> CGImage? {
    guard image.width > width else { return image }
    let height = Int((Double(image.height) * Double(width) / Double(image.width)).rounded())
    guard let context = CGContext(data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0, space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue) else { return nil }
    context.interpolationQuality = .high
    context.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
    return context.makeImage()
  }
}
