import CryptoKit
import Foundation

public enum VaultSecrets {
  public static func wipe(_ data: inout Data) {
    data.withUnsafeMutableBytes { bytes in
      guard let base = bytes.baseAddress else { return }
      memset_s(base, bytes.count, 0, bytes.count)
    }
    data = Data()
  }
}
