import ArdiaBrowser
import ArdiaDesign
import QuartzCore
import UIKit
import WebKit

extension PageView {
  private static let pagePullIdentifier = "pagePull"

  static func isScrollActive(_ webView: WKWebView) -> Bool {
    PageEditingState.isScrollActive(webView)
  }

  static func isChildScrollActive(_ webView: WKWebView) -> Bool {
    PageEditingState.isChildScrollActive(webView)
  }

  static func isEditing(_ webView: WKWebView) -> Bool {
    PageEditingState.shared.isEditing(webView)
  }

  var restingSafeArea: UIEdgeInsets {
    guard let window else { return .zero }
    var origin = CGPoint.zero
    var view: UIView = self
    while let parent = view.superview {
      origin.x += view.center.x - view.bounds.width * view.layer.anchorPoint.x - parent.bounds.origin.x
      origin.y += view.center.y - view.bounds.height * view.layer.anchorPoint.y - parent.bounds.origin.y
      if parent === window { break }
      view = parent
    }
    let safe = window.safeAreaInsets
    return UIEdgeInsets(
      top: max(safe.top - origin.y, 0),
      left: max(safe.left - origin.x, 0),
      bottom: max(origin.y + bounds.height - window.bounds.height + safe.bottom, 0),
      right: max(origin.x + bounds.width - window.bounds.width + safe.right, 0)
    )
  }

  private var pagePullAncestor: UIView? {
    guard let window else { return nil }
    var view: UIView? = superview
    while let current = view {
      if current.accessibilityIdentifier == Self.pagePullIdentifier { return current }
      if current === window { break }
      view = current.superview
    }
    return nil
  }

  var isPagePullTransformed: Bool {
    guard let pullView = pagePullAncestor else { return false }
    return !CATransform3DIsIdentity(pullView.layer.transform)
  }

  var webViewFrame: CGRect { bounds }

  func keepOffsetWithinContent() {
    guard let scrollView = hostedWebView?.scrollView, !scrollView.isDragging, !scrollView.isDecelerating, !scrollView.isZooming else { return }
    let insets = scrollView.adjustedContentInset
    let farthest = max(scrollView.contentSize.width - scrollView.bounds.width + insets.right, -insets.left)
    if scrollView.contentOffset.x > farthest + 0.5 { scrollView.contentOffset.x = farthest }
  }

  func syncPinTransformObserver() {
    guard pinsSafeArea, window != nil, let pullView = pagePullAncestor else {
      pinTransformObservation?.invalidate()
      pinTransformObservation = nil
      observedPagePull = nil
      return
    }
    if observedPagePull === pullView, pinTransformObservation != nil { return }
    pinTransformObservation?.invalidate()
    observedPagePull = pullView
    pinTransformObservation = pullView.layer.observe(\.transform, options: []) { [weak self] _, _ in
      MainActor.assumeIsolated { self?.applyObscuredInsets() }
    }
  }

  func releasePinnedInsets(from webView: WKWebView?) {
    pinWatchTask?.cancel()
    pinWatchTask = nil
    let wasPinned = isActivelyPinned
    isActivelyPinned = false
    guard let webView else { return }
    let keepsSides = webView.obscuredContentInsets.left != 0 || webView.obscuredContentInsets.right != 0
    guard wasPinned || keepsSides else { return }
    let restingObscured = UIEdgeInsets(
      top: (obscuresSafeTop ? safeAreaInsets.top : obscuredInsets.top) + topClearance,
      left: 0,
      bottom: max(obscuredInsets.bottom, webView.minimumViewportInset.bottom) + MainActor.assumeIsolated { passwordOfferBottomInset },
      right: 0
    )
    if webView.obscuredContentInsets != restingObscured { webView.obscuredContentInsets = restingObscured }
    let scrollView = webView.scrollView
    let restingInset = UIEdgeInsets(top: topClearance, left: 0, bottom: 0, right: 0)
    if scrollView.contentInsetAdjustmentBehavior != .always || scrollView.contentInset != restingInset {
      let preserved = scrollView.contentOffset
      scrollView.contentInsetAdjustmentBehavior = .always
      scrollView.contentInset = restingInset
      scrollView.verticalScrollIndicatorInsets.top = topClearance
      if !Self.isScrollActive(webView), !Self.isEditing(webView), scrollView.refreshControl?.isRefreshing != true, scrollView.contentOffset != preserved {
        scrollView.contentOffset = preserved
      }
    }
  }

  func updatePinWatch(active: Bool) {
    if active {
      guard pinWatchTask == nil else { return }
      pinWatchTask = Task { @MainActor [weak self] in
        while let self, !Task.isCancelled {
          try? await Task.sleep(for: .milliseconds(50))
          guard !Task.isCancelled else { return }
          if !self.pinsSafeArea || self.window == nil || !self.isPagePullTransformed || self.hostedWebView.map(Self.isEditing) == true {
            self.pinWatchTask = nil
            self.applyObscuredInsets()
            return
          }
        }
      }
    } else {
      pinWatchTask?.cancel()
      pinWatchTask = nil
    }
  }

  func placeHostedWebView() {
    guard let hostedWebView, hostedWebView.superview === self else { return }
    place(hostedWebView, in: webViewFrame)
    applyFittedViewport()
  }

  func contentSizeChanged() {
    keepOffsetWithinContent()
    applyFittedViewport()
  }

  func setFittedBottomInset(_ inset: CGFloat) {
    guard pageFit.bottomInset != inset else { return }
    pageFit.bottomInset = inset
    applyFittedViewport()
  }

  func applyFittedViewport() {
    if refreshPageFit() { applyObscuredInsets(refreshFit: false) }
  }

  @discardableResult
  private func refreshPageFit() -> Bool {
    guard let hostedWebView, hostedWebView.superview === self else { return false }
    let scrollView = hostedWebView.scrollView
    pageFit.enter(PageFit.Viewport(document: page?.navigationGeneration ?? 0, width: hostedWebView.bounds.width))
    let height = hostedWebView.bounds.height
    let zoomed = scrollView.zoomScale > scrollView.minimumZoomScale + 0.01
    if pageFit.bottomInset > 0, !zoomed {
      pageFit.measure(contentHeight: scrollView.contentSize.height, fullHeight: height, fittedHeight: height - pageFit.bottomInset)
    }
    let inset = UIEdgeInsets(top: 0, left: 0, bottom: zoomed ? 0 : pageFit.viewportBottomInset, right: 0)
    guard hostedWebView.minimumViewportInset != inset || hostedWebView.maximumViewportInset != inset else { return false }
    hostedWebView.setMinimumViewportInset(inset, maximumViewportInset: inset)
    return true
  }

  func applyObscuredInsets(refreshFit: Bool = true) {
    guard let hostedWebView, hostedWebView.superview === self else { return }
    if refreshFit { refreshPageFit() }
    let scrollView = hostedWebView.scrollView
    let isInteracting = Self.isScrollActive(hostedWebView)
    let isEditing = Self.isEditing(hostedWebView)
    let isRefreshing = scrollView.refreshControl?.isRefreshing == true
    let inWindow = window != nil
    let transformed = inWindow && isPagePullTransformed
    if let window, pinsSafeArea, !transformed, bounds.width <= window.bounds.width + 0.5, bounds.height <= window.bounds.height + 0.5 {
      heldSafeArea = restingSafeArea
    }
    let restsAtTop = scrollView.contentOffset.y <= -scrollView.adjustedContentInset.top + 0.5
    let preservedOffset = scrollView.contentOffset
    let measuredSafeArea = heldSafeArea.map { PageEdgeInsets(top: $0.top, left: $0.left, bottom: $0.bottom, right: $0.right) }
    let plan = PageInsetLayout.plan(
      pinsSafeArea: pinsSafeArea,
      inWindow: inWindow,
      isTransformed: transformed,
      wasPinned: isActivelyPinned,
      obscuresSafeTop: obscuresSafeTop,
      safeAreaTop: safeAreaInsets.top,
      obscuredTop: obscuredInsets.top,
      obscuredBottom: max(obscuredInsets.bottom, hostedWebView.minimumViewportInset.bottom) + MainActor.assumeIsolated { passwordOfferBottomInset },
      topClearance: topClearance,
      heldSafeArea: measuredSafeArea,
      isInteracting: isInteracting,
      isEditing: isEditing,
      isRefreshing: isRefreshing
    )
    isActivelyPinned = plan.activePin
    updatePinWatch(active: plan.activePin)
    place(hostedWebView, in: webViewFrame)
    let insets = UIEdgeInsets(top: plan.obscuredInsets.top, left: plan.obscuredInsets.left, bottom: plan.obscuredInsets.bottom, right: plan.obscuredInsets.right)
    if hostedWebView.obscuredContentInsets != insets { hostedWebView.obscuredContentInsets = insets }
    let adjustment: UIScrollView.ContentInsetAdjustmentBehavior = plan.activePin ? .never : .always
    let contentInset = UIEdgeInsets(top: plan.contentInset.top, left: plan.contentInset.left, bottom: plan.contentInset.bottom, right: plan.contentInset.right)
    if scrollView.contentInset != contentInset || scrollView.contentInsetAdjustmentBehavior != adjustment {
      scrollView.contentInsetAdjustmentBehavior = adjustment
      scrollView.contentInset = contentInset
      scrollView.verticalScrollIndicatorInsets.top = topClearance
      if plan.preservesOffset {
        if scrollView.contentOffset != preservedOffset { scrollView.contentOffset = preservedOffset }
      } else if plan.allowsTopAnchorSnap, restsAtTop {
        scrollView.contentOffset.y = -scrollView.adjustedContentInset.top
      }
    }
  }
}
