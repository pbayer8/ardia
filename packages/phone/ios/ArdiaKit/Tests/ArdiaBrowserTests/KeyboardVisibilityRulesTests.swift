import ArdiaBrowser
import CoreGraphics
import Testing

struct KeyboardVisibilityRulesTests {
  @Test func `keyboard frame overlapping window counts as visible and offscreen frame does not`() {
    let window = CGRect(x: 0, y: 0, width: 466, height: 678)
    #expect(KeyboardVisibilityRules.isVisible(endFrameInWindow: CGRect(x: 0, y: 340, width: 466, height: 338), windowBounds: window))
    #expect(!KeyboardVisibilityRules.isVisible(endFrameInWindow: CGRect(x: 0, y: 678, width: 466, height: 338), windowBounds: window))
    #expect(!KeyboardVisibilityRules.isVisible(endFrameInWindow: .zero, windowBounds: window))
    #expect(!KeyboardVisibilityRules.isVisible(endFrameInWindow: .null, windowBounds: window))
  }

  @Test func `bottom overlap measures distance from view bottom to keyboard top`() {
    let view = CGRect(x: 0, y: 0, width: 393, height: 852)
    #expect(KeyboardVisibilityRules.bottomOverlap(endFrameInView: CGRect(x: 0, y: 516, width: 393, height: 336), viewBounds: view) == 336)
    #expect(KeyboardVisibilityRules.bottomOverlap(endFrameInView: CGRect(x: 0, y: 852, width: 393, height: 336), viewBounds: view) == 0)
    #expect(KeyboardVisibilityRules.bottomOverlap(endFrameInView: .null, viewBounds: view) == 0)
  }

  @Test func `offer pill pins above keyboard and hides when viewport is too cramped`() {
    let view = CGRect(x: 0, y: 0, width: 393, height: 852)
    let aboveKeyboard = KeyboardVisibilityRules.offerPillFrame(
      fittingSize: CGSize(width: 180, height: 40),
      viewBounds: view,
      keyboardOverlap: 336,
      safeBottom: 34,
      obscuredBottom: 88,
      safeTop: 59
    )
    #expect(aboveKeyboard == CGRect(x: 106, y: 466, width: 180, height: 40))

    let hardwareKeyboard = KeyboardVisibilityRules.offerPillFrame(
      fittingSize: CGSize(width: 80, height: 32),
      viewBounds: view,
      keyboardOverlap: 0,
      safeBottom: 34,
      obscuredBottom: 88,
      safeTop: 59
    )
    #expect(hardwareKeyboard == CGRect(x: 140, y: 714, width: 112, height: 40))

    let wide = KeyboardVisibilityRules.offerPillFrame(
      fittingSize: CGSize(width: 500, height: 64),
      viewBounds: view,
      keyboardOverlap: 336,
      safeBottom: 34,
      obscuredBottom: 0,
      safeTop: 59
    )
    #expect(wide == CGRect(x: 16, y: 454, width: 361, height: 52))

    let shortViewport = KeyboardVisibilityRules.offerPillFrame(
      fittingSize: CGSize(width: 180, height: 40),
      viewBounds: CGRect(x: 0, y: 0, width: 393, height: 200),
      keyboardOverlap: 180,
      safeBottom: 0,
      obscuredBottom: 0,
      safeTop: 59
    )
    #expect(shortViewport == nil)

    let narrowViewport = KeyboardVisibilityRules.offerPillFrame(
      fittingSize: CGSize(width: 180, height: 40),
      viewBounds: CGRect(x: 0, y: 0, width: 120, height: 852),
      keyboardOverlap: 336,
      safeBottom: 0,
      obscuredBottom: 0,
      safeTop: 59
    )
    #expect(narrowViewport == nil)
  }

  @Test func `save banner centers below safe top with max width cap`() {
    let phone = KeyboardVisibilityRules.saveBannerFrame(fittingHeight: 94.2, viewBounds: CGRect(x: 0, y: 0, width: 393, height: 852), safeTop: 59)
    #expect(phone == CGRect(x: 12, y: 67, width: 369, height: 95))

    let wide = KeyboardVisibilityRules.saveBannerFrame(fittingHeight: 90, viewBounds: CGRect(x: 0, y: 0, width: 820, height: 1180), safeTop: 24)
    #expect(wide == CGRect(x: 212, y: 32, width: 396, height: 90))
  }
}
