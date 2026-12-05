import CryptoKit
import Foundation
import Testing
@testable import ArdiaPasswords

@Suite struct AutoFillCountsTests {
  static func counts() -> (AutoFillCounts, URL) {
    let directory = FileManager.default.temporaryDirectory.appending(path: "autofill-counts-\(UUID().uuidString)")
    return (AutoFillCounts(directory: directory), directory)
  }

  @Test func withSharingOffTheExtensionWritesNothing() {
    let (counts, directory) = Self.counts()
    defer { try? FileManager.default.removeItem(at: directory) }
    counts.setWindow(1)
    counts.setWindow(nil)
    counts.add(.fillsList, window: counts.window())
    #expect(((try? FileManager.default.contentsOfDirectory(atPath: directory.path)) ?? ["missing"]).isEmpty)
  }

  @Test func aCountKeepsTheWindowReadWhenItsEventHappened() {
    let (counts, directory) = Self.counts()
    defer { try? FileManager.default.removeItem(at: directory) }
    counts.setWindow(5)
    let atEvent = counts.window()
    counts.setWindow(6)
    counts.add(.authCancelled, window: atEvent)
    #expect(counts.take(window: 6) == [:])
    counts.add(.fillsList, window: counts.window())
    #expect(counts.take(window: 6) == [.fillsList: 1])
  }
}
