import ArdiaDesign
import CoreGraphics
import Testing

struct DisplayCornerTests {
  @Test func proModelsWith62PtCorners() {
    #expect(DisplayCorner.lookup(model: "iPhone17,1", screenPoints: nil) == 62)
    #expect(DisplayCorner.lookup(model: "iPhone17,2", screenPoints: nil) == 62)
    #expect(DisplayCorner.lookup(model: "iPhone18,1", screenPoints: nil) == 62)
    #expect(DisplayCorner.lookup(model: "iPhone18,2", screenPoints: nil) == 62)
    #expect(DisplayCorner.lookup(model: "iPhone19,1", screenPoints: nil) == 62)
  }

  @Test func dynamicIsland55PtModels() {
    #expect(DisplayCorner.lookup(model: "iPhone15,2", screenPoints: nil) == 55)
    #expect(DisplayCorner.lookup(model: "iPhone16,1", screenPoints: nil) == 55)
    #expect(DisplayCorner.lookup(model: "iPhone17,3", screenPoints: nil) == 55)
    #expect(DisplayCorner.lookup(model: "iPhone17,4", screenPoints: nil) == 55)
  }

  @Test func earlierRoundedAndSquareModels() {
    #expect(DisplayCorner.lookup(model: "iPhone13,4", screenPoints: nil) == 53.33)
    #expect(DisplayCorner.lookup(model: "iPhone14,8", screenPoints: nil) == 53.33)
    #expect(DisplayCorner.lookup(model: "iPhone13,2", screenPoints: nil) == 47.33)
    #expect(DisplayCorner.lookup(model: "iPhone14,5", screenPoints: nil) == 47.33)
    #expect(DisplayCorner.lookup(model: "iPhone17,5", screenPoints: nil) == 47.33)
    #expect(DisplayCorner.lookup(model: "iPhone13,1", screenPoints: nil) == 44)
    #expect(DisplayCorner.lookup(model: "iPhone14,4", screenPoints: nil) == 44)
    #expect(DisplayCorner.lookup(model: "iPhone11,8", screenPoints: nil) == 41.5)
    #expect(DisplayCorner.lookup(model: "iPhone12,1", screenPoints: nil) == 41.5)
    #expect(DisplayCorner.lookup(model: "iPhone10,3", screenPoints: nil) == 39)
    #expect(DisplayCorner.lookup(model: "iPhone12,3", screenPoints: nil) == 39)
    #expect(DisplayCorner.lookup(model: "iPhone12,8", screenPoints: CGSize(width: 402, height: 874)) == nil)
    #expect(DisplayCorner.lookup(model: "iPhone14,6", screenPoints: CGSize(width: 402, height: 874)) == nil)
  }

  @Test func screenSizeFallbackHandlesPortraitLandscapeAndUnknown() {
    #expect(DisplayCorner.lookup(model: "iPhone99,1", screenPoints: CGSize(width: 402, height: 874)) == 62)
    #expect(DisplayCorner.lookup(model: "iPhone99,1", screenPoints: CGSize(width: 874, height: 402)) == 62)
    #expect(DisplayCorner.lookup(model: nil, screenPoints: CGSize(width: 440, height: 956)) == 62)
    #expect(DisplayCorner.lookup(model: nil, screenPoints: CGSize(width: 393, height: 852)) == 55)
    #expect(DisplayCorner.lookup(model: nil, screenPoints: CGSize(width: 428, height: 926)) == 53.33)
    #expect(DisplayCorner.lookup(model: nil, screenPoints: CGSize(width: 390, height: 844)) == 47.33)
    #expect(DisplayCorner.lookup(model: nil, screenPoints: CGSize(width: 375, height: 812)) == 39)
    #expect(DisplayCorner.lookup(model: "iPhone99,1", screenPoints: CGSize(width: 320, height: 568)) == nil)
    #expect(DisplayCorner.lookup(model: nil, screenPoints: .zero) == nil)
  }

  @Test func hardwareModelReturnsNonEmptyMachineIdentifier() {
    let model = DisplayCorner.hardwareModel()
    #expect(model != nil && !(model?.isEmpty ?? true))
  }
}
