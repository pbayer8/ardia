import CoreGraphics
import Foundation
import Testing
@testable import ArdiaBrowser

@MainActor
struct TabSnapshotStoreTests {
  func solidImage(gray: CGFloat) -> CGImage {
    let context = CGContext(data: nil, width: 40, height: 80, bitsPerComponent: 8, bytesPerRow: 0, space: CGColorSpaceCreateDeviceGray(), bitmapInfo: CGImageAlphaInfo.none.rawValue)!
    context.setFillColor(gray: gray, alpha: 1)
    context.fill(CGRect(x: 0, y: 0, width: 40, height: 80))
    return context.makeImage()!
  }

  func centerGray(of image: CGImage) -> Double {
    let context = CGContext(data: nil, width: 1, height: 1, bitsPerComponent: 8, bytesPerRow: 1, space: CGColorSpaceCreateDeviceGray(), bitmapInfo: CGImageAlphaInfo.none.rawValue)!
    context.draw(image, in: CGRect(x: 0, y: 0, width: 1, height: 1))
    let pixel = context.data!.load(as: UInt8.self)
    return Double(pixel) / 255.0
  }

  @Test func firstAndLaterSavesBothReachDisk() async throws {
    let directory = FileManager.default.temporaryDirectory.appending(path: "snapshots-\(UUID().uuidString)", directoryHint: .isDirectory)
    defer { try? FileManager.default.removeItem(at: directory) }
    let id = UUID()
    let first = TabSnapshotStore(directory: directory)
    let name = try #require(await first.save(solidImage(gray: 0.2), scale: 1, for: id))
    #expect(FileManager.default.fileExists(atPath: directory.appending(path: name).path))
    #expect(try #require(await first.save(solidImage(gray: 0.8), scale: 1, for: id)) == name)

    let relaunched = TabSnapshotStore(directory: directory)
    #expect(await relaunched.image(named: name) != nil)
    let leftovers = try FileManager.default.contentsOfDirectory(atPath: directory.path).filter { $0.hasPrefix(".") }
    #expect(leftovers.isEmpty)
  }

  @Test func aTabDeletedDuringItsFirstSaveLeavesNoImage() async throws {
    let directory = FileManager.default.temporaryDirectory.appending(path: "snapshots-\(UUID().uuidString)", directoryHint: .isDirectory)
    defer { try? FileManager.default.removeItem(at: directory) }
    let id = UUID()
    let store = TabSnapshotStore(directory: directory)
    let saving = Task { await store.save(solidImage(gray: 0.4), scale: 1, for: id) }
    store.removeTabs([id])
    #expect(await saving.value == nil)
    #expect(await store.save(solidImage(gray: 0.6), scale: 1, for: id) == nil)
    let images = try FileManager.default.contentsOfDirectory(atPath: directory.path)
    #expect(images.isEmpty)
  }

  @Test func aStaleCaptureTicketNeverOverwritesNewerSnapshot() async throws {
    let directory = FileManager.default.temporaryDirectory.appending(path: "snapshots-\(UUID().uuidString)", directoryHint: .isDirectory)
    defer { try? FileManager.default.removeItem(at: directory) }
    let id = UUID()
    let store = TabSnapshotStore(directory: directory)
    let staleTicket = store.beginCapture(for: id)
    store.invalidateCapture(for: id)
    #expect(!store.isCurrentCapture(staleTicket, for: id))
    #expect(await store.save(solidImage(gray: 0.2), scale: 1, for: id, ticket: staleTicket) == nil)
    let freshTicket = store.beginCapture(for: id)
    #expect(store.isCurrentCapture(freshTicket, for: id))
    let savedName = try #require(await store.save(solidImage(gray: 0.9), scale: 1, for: id, ticket: freshTicket))
    #expect(await store.save(solidImage(gray: 0.1), scale: 1, for: id, ticket: staleTicket) == nil)
    #expect(FileManager.default.fileExists(atPath: directory.appending(path: savedName).path))
    let leftovers = try FileManager.default.contentsOfDirectory(atPath: directory.path).filter { $0.hasPrefix(".") }
    #expect(leftovers.isEmpty)
  }

  @Test func aCancelledSaveTaskNeverWritesOrCachesSnapshot() async throws {
    let directory = FileManager.default.temporaryDirectory.appending(path: "snapshots-\(UUID().uuidString)", directoryHint: .isDirectory)
    defer { try? FileManager.default.removeItem(at: directory) }
    let id = UUID()
    let store = TabSnapshotStore(directory: directory)
    let ticket = store.beginCapture(for: id)
    let task = Task { await store.save(solidImage(gray: 0.5), scale: 1, for: id, ticket: ticket) }
    task.cancel()
    #expect(await task.value == nil)
    let files = (try? FileManager.default.contentsOfDirectory(atPath: directory.path)) ?? []
    #expect(files.isEmpty)
  }

  @Test func ticketInvalidatedDuringEncodeNeverWritesToDisk() async throws {
    @MainActor final class Handle { var store: TabSnapshotStore? }
    let directory = FileManager.default.temporaryDirectory.appending(path: "snapshots-\(UUID().uuidString)", directoryHint: .isDirectory)
    defer { try? FileManager.default.removeItem(at: directory) }
    let id = UUID()
    let handle = Handle()
    let store = TabSnapshotStore(
      directory: directory,
      onAfterEncode: {
        await MainActor.run { handle.store?.invalidateCapture(for: id) }
      }
    )
    handle.store = store
    let ticket = store.beginCapture(for: id)
    #expect(await store.save(solidImage(gray: 0.3), scale: 1, for: id, ticket: ticket) == nil)
    let files = (try? FileManager.default.contentsOfDirectory(atPath: directory.path)) ?? []
    #expect(files.isEmpty)
  }

  @Test func ticketInvalidatedDuringEncodePreservesExistingDiskSnapshot() async throws {
    @MainActor final class Handle {
      var store: TabSnapshotStore?
      var armed = false
    }
    let directory = FileManager.default.temporaryDirectory.appending(path: "snapshots-\(UUID().uuidString)", directoryHint: .isDirectory)
    defer { try? FileManager.default.removeItem(at: directory) }
    let id = UUID()
    let handle = Handle()
    let store = TabSnapshotStore(
      directory: directory,
      onAfterEncode: {
        await MainActor.run {
          if handle.armed { handle.store?.invalidateCapture(for: id) }
        }
      }
    )
    handle.store = store
    let initialTicket = store.beginCapture(for: id)
    let name = try #require(await store.save(solidImage(gray: 0.9), scale: 1, for: id, ticket: initialTicket))
    handle.armed = true
    let staleTicket = store.beginCapture(for: id)
    #expect(await store.save(solidImage(gray: 0.1), scale: 1, for: id, ticket: staleTicket) == nil)

    let reloaded = TabSnapshotStore(directory: directory)
    let diskImage = try #require(await reloaded.image(named: name))
    #expect(centerGray(of: diskImage) > 0.75)
    let cachedImage = try #require(await store.image(named: name))
    #expect(centerGray(of: cachedImage) > 0.75)
    let leftovers = try FileManager.default.contentsOfDirectory(atPath: directory.path).filter { $0.hasPrefix(".") }
    #expect(leftovers.isEmpty)
  }
}
