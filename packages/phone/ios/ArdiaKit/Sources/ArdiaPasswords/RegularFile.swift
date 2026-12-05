import Foundation

public enum RegularFile {
  public static func read(_ url: URL, limit: Int) -> Data? {
    let descriptor = open(url.path, O_RDONLY | O_NOFOLLOW | O_CLOEXEC | O_NONBLOCK)
    guard descriptor >= 0 else { return nil }
    defer { close(descriptor) }
    var status = stat()
    guard fstat(descriptor, &status) == 0, status.st_mode & S_IFMT == S_IFREG, status.st_size >= 0, status.st_size <= limit else { return nil }
    let capacity = Int(status.st_size) + 1
    var data = Data(count: capacity)
    var filled = 0
    let complete = data.withUnsafeMutableBytes { raw -> Bool in
      guard let base = raw.baseAddress else { return false }
      while filled < capacity {
        let count = Darwin.read(descriptor, base + filled, capacity - filled)
        if count == 0 { return true }
        if count < 0 {
          if errno == EINTR { continue }
          return false
        }
        filled += count
      }
      return false
    }
    guard complete, filled < capacity else { return nil }
    return data.prefix(filled)
  }
}
