import CoreGraphics
import Foundation

public enum KeyboardVisibilityRules {
  public static let offerGap: CGFloat = 10
  public static let offerHorizontalMargin: CGFloat = 16
  public static let offerTopMargin: CGFloat = 8
  public static let offerMinWidth: CGFloat = 112
  public static let offerMinHeight: CGFloat = 40
  public static let offerMaxHeight: CGFloat = 52
  public static let offerClearance: CGFloat = offerGap + offerMaxHeight
  public static let saveBannerHorizontalMargin: CGFloat = 12
  public static let saveBannerMaxWidth: CGFloat = 396
  public static let saveBannerTopGap: CGFloat = 8

  public static func isVisible(endFrameInWindow: CGRect, windowBounds: CGRect) -> Bool {
    guard !endFrameInWindow.isNull, !endFrameInWindow.isEmpty, !windowBounds.isEmpty else { return false }
    let overlap = endFrameInWindow.intersection(windowBounds)
    return !overlap.isNull && overlap.height > 1
  }

  public static func bottomOverlap(endFrameInView: CGRect, viewBounds: CGRect) -> CGFloat {
    guard !endFrameInView.isNull, !endFrameInView.isEmpty, !viewBounds.isEmpty else { return 0 }
    let overlap = endFrameInView.intersection(viewBounds)
    guard !overlap.isNull, overlap.height > 1 else { return 0 }
    return max(0, viewBounds.maxY - overlap.minY)
  }

  public static func offerPillFrame(
    fittingSize: CGSize,
    viewBounds: CGRect,
    keyboardOverlap: CGFloat,
    safeBottom: CGFloat,
    obscuredBottom: CGFloat,
    safeTop: CGFloat
  ) -> CGRect? {
    let availableWidth = max(0, viewBounds.width - offerHorizontalMargin * 2)
    guard availableWidth >= offerMinWidth else { return nil }
    let width = min(max(ceil(fittingSize.width), offerMinWidth), availableWidth)
    let height = min(max(ceil(fittingSize.height), offerMinHeight), offerMaxHeight)
    let bottomAnchor = keyboardOverlap > 0 ? keyboardOverlap : max(safeBottom, obscuredBottom)
    let y = viewBounds.height - bottomAnchor - offerGap - height
    guard y >= safeTop + offerTopMargin else { return nil }
    let x = floor((viewBounds.width - width) / 2)
    return CGRect(x: x, y: y, width: width, height: height)
  }

  public static func saveBannerFrame(fittingHeight: CGFloat, viewBounds: CGRect, safeTop: CGFloat) -> CGRect {
    let width = min(max(0, viewBounds.width - saveBannerHorizontalMargin * 2), saveBannerMaxWidth)
    let x = floor((viewBounds.width - width) / 2)
    let y = safeTop + saveBannerTopGap
    return CGRect(x: x, y: y, width: width, height: ceil(fittingHeight))
  }
}

#if canImport(UIKit)
import UIKit
import WebKit

@MainActor
public final class PageEditingState {
  public static let shared = PageEditingState()

  public private(set) var isKeyboardVisible = false
  public private(set) var keyboardScreenFrame: CGRect = .null

  private init() {
    let center = NotificationCenter.default
    center.addObserver(self, selector: #selector(keyboardWillChange(_:)), name: UIResponder.keyboardWillShowNotification, object: nil)
    center.addObserver(self, selector: #selector(keyboardWillChange(_:)), name: UIResponder.keyboardDidShowNotification, object: nil)
    center.addObserver(self, selector: #selector(keyboardWillChange(_:)), name: UIResponder.keyboardWillChangeFrameNotification, object: nil)
    center.addObserver(self, selector: #selector(keyboardWillHide(_:)), name: UIResponder.keyboardWillHideNotification, object: nil)
    center.addObserver(self, selector: #selector(keyboardWillHide(_:)), name: UIResponder.keyboardDidHideNotification, object: nil)
  }

  @objc private func keyboardWillChange(_ note: Notification) {
    updateKeyboardVisibility(from: note)
  }

  public func updateKeyboardVisibility(from note: Notification) {
    guard let screenFrame = (note.userInfo?[UIResponder.keyboardFrameEndUserInfoKey] as? NSValue)?.cgRectValue else {
      isKeyboardVisible = true
      return
    }
    keyboardScreenFrame = screenFrame
    if let window = Self.activeWindow {
      let inWindow = window.convert(screenFrame, from: nil)
      isKeyboardVisible = KeyboardVisibilityRules.isVisible(endFrameInWindow: inWindow, windowBounds: window.bounds)
    } else {
      isKeyboardVisible = screenFrame.height > 1
    }
    if !isKeyboardVisible { keyboardScreenFrame = .null }
  }

  @objc private func keyboardWillHide(_ note: Notification) {
    isKeyboardVisible = false
    keyboardScreenFrame = .null
  }

  public func noteKeyboardHidden() {
    isKeyboardVisible = false
    keyboardScreenFrame = .null
  }

  private static var activeWindow: UIWindow? {
    for scene in UIApplication.shared.connectedScenes {
      guard let windowScene = scene as? UIWindowScene else { continue }
      if let keyWindow = windowScene.windows.first(where: \.isKeyWindow) { return keyWindow }
      if let first = windowScene.windows.first { return first }
    }
    return nil
  }

  public func isEditing(_ webView: WKWebView) -> Bool {
    guard isKeyboardVisible else { return false }
    return Self.containsFirstResponder(webView)
  }

  public static func isScrollActive(_ webView: WKWebView) -> Bool {
    hasActiveScrollView(in: webView)
  }

  public static func isChildScrollActive(_ webView: WKWebView) -> Bool {
    hasActiveScrollView(in: webView, skipping: webView.scrollView)
  }

  public static func scrollOffsetSignature(of webView: WKWebView) -> Int {
    var hasher = Hasher()
    hashScrollOffsets(in: webView, into: &hasher)
    return hasher.finalize()
  }

  private static func hashScrollOffsets(in view: UIView, into hasher: inout Hasher) {
    if let scroller = view as? UIScrollView {
      hasher.combine(ObjectIdentifier(scroller))
      hasher.combine(scroller.contentOffset.x)
      hasher.combine(scroller.contentOffset.y)
    }
    for subview in view.subviews {
      hashScrollOffsets(in: subview, into: &hasher)
    }
  }

  private static func hasActiveScrollView(in view: UIView, skipping ignored: UIScrollView? = nil) -> Bool {
    if let scroller = view as? UIScrollView, scroller !== ignored,
       scroller.isTracking || scroller.isDragging || scroller.isDecelerating || scroller.isZooming {
      return true
    }
    for subview in view.subviews {
      if hasActiveScrollView(in: subview, skipping: ignored) { return true }
    }
    return false
  }

  public static func containsFirstResponder(_ view: UIView) -> Bool {
    if view.isFirstResponder { return true }
    for subview in view.subviews {
      if containsFirstResponder(subview) { return true }
    }
    return false
  }
}
#endif
