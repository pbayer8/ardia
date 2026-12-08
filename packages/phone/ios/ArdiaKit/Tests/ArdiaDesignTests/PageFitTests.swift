import ArdiaDesign
import CoreGraphics
import Testing

struct PageFitTests {
  private let page = PageFit.Viewport(document: 1, width: 390)

  private func makeFit(inset: CGFloat = 75) -> PageFit {
    var fit = PageFit()
    fit.bottomInset = inset
    fit.enter(page)
    return fit
  }

  @Test func `a page no taller than the web view fits, so its fixed footer is laid out above the bar`() {
    var fit = makeFit()
    fit.measure(contentHeight: 844, fullHeight: 844, fittedHeight: 769)
    #expect(fit.isFitted)
    #expect(fit.viewportBottomInset == 75)
    fit.measure(contentHeight: 769, fullHeight: 844, fittedHeight: 769)
    #expect(fit.isFitted)
  }

  @Test func `a page that scrolls keeps the full viewport so the bar can collapse over it`() {
    var fit = makeFit()
    fit.measure(contentHeight: 2400, fullHeight: 844, fittedHeight: 769)
    #expect(!fit.isFitted)
    #expect(fit.viewportBottomInset == 0)
  }

  @Test func `content added under a fitted page that makes it scroll releases the room`() {
    var fit = makeFit()
    fit.measure(contentHeight: 844, fullHeight: 844, fittedHeight: 769)
    fit.measure(contentHeight: 809, fullHeight: 844, fittedHeight: 769)
    #expect(!fit.isFitted)
    fit.measure(contentHeight: 884, fullHeight: 844, fittedHeight: 769)
    #expect(!fit.isFitted)
  }

  @Test func `a responsive page that grows when its viewport shrinks settles fitted instead of flipping forever`() {
    var fit = makeFit()
    fit.measure(contentHeight: 844, fullHeight: 844, fittedHeight: 769)
    #expect(fit.isFitted)
    fit.measure(contentHeight: 871, fullHeight: 844, fittedHeight: 769)
    #expect(!fit.isFitted)
    fit.measure(contentHeight: 844, fullHeight: 844, fittedHeight: 769)
    #expect(fit.isFitted)
    for _ in 0..<4 {
      fit.measure(contentHeight: 871, fullHeight: 844, fittedHeight: 769)
      #expect(fit.isFitted)
      fit.measure(contentHeight: 844, fullHeight: 844, fittedHeight: 769)
      #expect(fit.isFitted)
    }
  }

  @Test func `a settled page still releases the room when its content grows past the height that settled it`() {
    var fit = makeFit()
    fit.measure(contentHeight: 844, fullHeight: 844, fittedHeight: 769)
    fit.measure(contentHeight: 871, fullHeight: 844, fittedHeight: 769)
    fit.measure(contentHeight: 844, fullHeight: 844, fittedHeight: 769)
    fit.measure(contentHeight: 871, fullHeight: 844, fittedHeight: 769)
    #expect(fit.isFitted)
    fit.measure(contentHeight: 1071, fullHeight: 844, fittedHeight: 769)
    #expect(!fit.isFitted)
    fit.measure(contentHeight: 1146, fullHeight: 844, fittedHeight: 769)
    #expect(!fit.isFitted)
  }

  @Test func `a new document or a new width measures again from scratch`() {
    var fit = makeFit()
    fit.measure(contentHeight: 844, fullHeight: 844, fittedHeight: 769)
    fit.measure(contentHeight: 871, fullHeight: 844, fittedHeight: 769)
    fit.measure(contentHeight: 844, fullHeight: 844, fittedHeight: 769)
    fit.enter(PageFit.Viewport(document: 2, width: 390))
    #expect(!fit.isFitted)
    fit.measure(contentHeight: 2400, fullHeight: 844, fittedHeight: 769)
    #expect(!fit.isFitted)
    fit.enter(PageFit.Viewport(document: 2, width: 844))
    fit.measure(contentHeight: 390, fullHeight: 390, fittedHeight: 315)
    #expect(fit.isFitted)
  }

  @Test func `an empty or unlaid-out page is not fitted and no room is reserved without a bar`() {
    var fit = makeFit()
    fit.measure(contentHeight: 0, fullHeight: 844, fittedHeight: 769)
    #expect(!fit.isFitted)
    fit.measure(contentHeight: 800, fullHeight: 0, fittedHeight: 0)
    #expect(!fit.isFitted)
    var bare = makeFit(inset: 0)
    bare.measure(contentHeight: 844, fullHeight: 844, fittedHeight: 844)
    #expect(bare.viewportBottomInset == 0)
  }
}
