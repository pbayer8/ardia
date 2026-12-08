import CoreGraphics

public struct PageFit: Equatable, Sendable {
  public struct Viewport: Equatable, Sendable {
    public var document: Int
    public var width: CGFloat

    public init(document: Int, width: CGFloat) {
      self.document = document
      self.width = width
    }
  }

  public static let tolerance: CGFloat = 1

  public var bottomInset: CGFloat = 0
  public private(set) var isFitted = false
  private var viewport: Viewport?
  private var released = false
  private var settled = false
  private var overflowHeight: CGFloat = 0

  public init() {}

  public var viewportBottomInset: CGFloat {
    isFitted ? max(bottomInset, 0) : 0
  }

  public mutating func enter(_ viewport: Viewport) {
    guard viewport != self.viewport else { return }
    self.viewport = viewport
    isFitted = false
    released = false
    settled = false
    overflowHeight = 0
  }

  public mutating func measure(contentHeight: CGFloat, fullHeight: CGFloat, fittedHeight: CGFloat) {
    guard contentHeight > 0, fullHeight > 0 else { return }
    if isFitted {
      guard contentHeight > (settled ? max(overflowHeight, fittedHeight) : fittedHeight) + Self.tolerance else { return }
      isFitted = false
      released = true
      settled = false
      overflowHeight = contentHeight
    } else if contentHeight <= fullHeight + Self.tolerance {
      isFitted = true
      settled = released
    }
  }
}
