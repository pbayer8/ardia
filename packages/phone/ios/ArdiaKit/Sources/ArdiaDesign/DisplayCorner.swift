import CoreGraphics
import Darwin
import Foundation
#if canImport(UIKit)
import UIKit
#endif

public enum DisplayCorner {
  private enum ModelLookup {
    case matched(CGFloat?)
    case unknown
  }

  private final class Cache: @unchecked Sendable {
    private let lock = NSLock()
    private var value: CGFloat?

    func load() -> CGFloat? {
      lock.lock()
      defer { lock.unlock() }
      return value
    }

    func store(_ radius: CGFloat) {
      lock.lock()
      value = radius
      lock.unlock()
    }
  }

  private static let cache = Cache()

  private static let modelRadii: [String: CGFloat?] = [
    "iPhone10,1": nil,
    "iPhone10,2": nil,
    "iPhone10,3": 39,
    "iPhone10,4": nil,
    "iPhone10,5": nil,
    "iPhone10,6": 39,
    "iPhone11,2": 39,
    "iPhone11,4": 39,
    "iPhone11,6": 39,
    "iPhone11,8": 41.5,
    "iPhone12,1": 41.5,
    "iPhone12,3": 39,
    "iPhone12,5": 39,
    "iPhone12,8": nil,
    "iPhone13,1": 44,
    "iPhone13,2": 47.33,
    "iPhone13,3": 47.33,
    "iPhone13,4": 53.33,
    "iPhone14,2": 47.33,
    "iPhone14,3": 53.33,
    "iPhone14,4": 44,
    "iPhone14,5": 47.33,
    "iPhone14,6": nil,
    "iPhone14,7": 47.33,
    "iPhone14,8": 53.33,
    "iPhone15,2": 55,
    "iPhone15,3": 55,
    "iPhone15,4": 55,
    "iPhone15,5": 55,
    "iPhone16,1": 55,
    "iPhone16,2": 55,
    "iPhone17,1": 62,
    "iPhone17,2": 62,
    "iPhone17,3": 55,
    "iPhone17,4": 55,
    "iPhone17,5": 47.33,
    "iPhone18,1": 62,
    "iPhone18,2": 62,
    "iPhone18,3": 62,
    "iPhone18,4": 62,
    "iPhone19,1": 62,
    "iPhone19,2": 62,
    "iPhone19,3": 62,
    "iPhone19,4": 62,
  ]

  public static func hardwareModel() -> String? {
    var system = utsname()
    guard uname(&system) == 0 else { return nil }
    let machine = withUnsafeBytes(of: system.machine) { String(decoding: $0.prefix { $0 != 0 }, as: UTF8.self) }
    return machine.isEmpty ? nil : machine
  }

  public static func lookup(model: String?, screenPoints: CGSize?) -> CGFloat? {
    if let model {
      switch modelRadius(for: model) {
      case .matched(let radius): return radius
      case .unknown: break
      }
    }
    if let screenPoints {
      return screenRadius(for: screenPoints)
    }
    return nil
  }

  private static func modelRadius(for model: String) -> ModelLookup {
    if let entry = modelRadii[model] {
      return .matched(entry)
    }
    return .unknown
  }

  private static func screenRadius(for size: CGSize) -> CGFloat? {
    guard size.width > 0, size.height > 0 else { return nil }
    let short = Int(min(size.width, size.height).rounded())
    let long = Int(max(size.width, size.height).rounded())
    switch (short, long) {
    case (402, 874), (440, 956), (420, 912): return 62
    case (393, 852), (430, 932): return 55
    case (428, 926): return 53.33
    case (390, 844): return 47.33
    case (414, 896): return 41.5
    case (375, 812): return 39
    default: return nil
    }
  }

  #if canImport(UIKit)
  @MainActor
  public static func measure(in window: UIWindow) -> CGFloat? {
    guard window.bounds.width > 0, window.bounds.height > 0 else { return nil }
    let probe = UIView(frame: window.bounds)
    probe.alpha = 0
    probe.isUserInteractionEnabled = false
    probe.cornerConfiguration = .corners(radius: .containerConcentric())
    window.addSubview(probe)
    probe.layoutIfNeeded()
    let radius = probe.effectiveRadius(corner: .bottomLeft)
    probe.removeFromSuperview()
    return radius.isFinite && radius > 0 ? radius : nil
  }

  @MainActor
  @discardableResult
  public static func warm(in window: UIWindow? = nil) -> CGFloat? {
    guard let target = window ?? activeWindow() else { return cache.load() }
    if let measured = measure(in: target) {
      cache.store(measured)
      return measured
    }
    return cache.load()
  }

  @MainActor
  private static func activeWindow() -> UIWindow? {
    let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
    let foreground = scenes.first { $0.activationState == .foregroundActive } ?? scenes.first
    return foreground?.windows.first(where: \.isKeyWindow) ?? foreground?.windows.first
  }

  public static func current() -> CGFloat? {
    if let cached = cache.load() { return cached }
    if Thread.isMainThread {
      return MainActor.assumeIsolated {
        let window = activeWindow()
        if let window, let measured = measure(in: window) {
          cache.store(measured)
          return measured
        }
        return lookup(model: hardwareModel(), screenPoints: window?.bounds.size)
      }
    }
    return lookup(model: hardwareModel(), screenPoints: nil)
  }

  public static func currentOrDefault(_ fallback: CGFloat = TabsLayout.displayCornerRadius) -> CGFloat {
    current() ?? fallback
  }
  #endif
}
