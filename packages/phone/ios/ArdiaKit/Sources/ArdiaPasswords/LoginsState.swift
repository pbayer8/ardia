import Foundation

public struct LoginsState: Codable, Sendable, Equatable {
  public var activation: String
  public var connection: String
  public var serial: Int
  public var content: String
  public var digest: String
  public var indexKey: Data

  public init(activation: String, connection: String, serial: Int, content: String, digest: String, indexKey: Data) {
    self.activation = activation
    self.connection = connection
    self.serial = serial
    self.content = content
    self.digest = digest
    self.indexKey = indexKey
  }

  public var isWellFormed: Bool {
    UUID(uuidString: activation) != nil && LoginRecords.isConnection(connection) && LoginRecords.isRecordId(content)
      && LoginRecords.isRecordId(digest) && indexKey.count == 32
  }
}
