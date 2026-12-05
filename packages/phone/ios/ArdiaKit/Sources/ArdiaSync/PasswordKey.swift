import ArdiaSyncCore
import CryptoKit
import Foundation

public enum PasswordKey {
  public static func derive(entropy: Data) -> Data? {
    guard entropy.count == 32 else { return nil }
    let key = HKDF<SHA256>.deriveKey(inputKeyMaterial: SymmetricKey(data: entropy), salt: Data(LegacyName.syncSalt.utf8), info: Data("password-key".utf8), outputByteCount: 32)
    return key.withUnsafeBytes { Data($0) }
  }
}
