import Foundation

public enum KeyRead {
  case key(Data, KeyTag)
  case missing
  case cancelled
  case refused
}
