import ArdiaDesign
import CoreGraphics
import Testing

struct GlassChangeTests {
  @Test func `a still page's picture is asked for less often while it keeps coming back the same`() {
    #expect(GlassFlowRules.documentRefresh(unchanged: 0) == 2)
    #expect(GlassFlowRules.documentRefresh(unchanged: 1) == 8)
    #expect(GlassFlowRules.documentRefresh(unchanged: 2) == 16, "capped, so a change that nothing announces still shows within 16 s")
    #expect(GlassFlowRules.documentRefresh(unchanged: 40) == 16)
    #expect(GlassFlowRules.documentRefresh(unchanged: -1) == 2)
    let needed = CGRect(x: 0, y: 736, width: 402, height: 96)
    let placed = CGRect(x: 0, y: -1200, width: 402, height: 4000)
    let document = CGRect(x: 0, y: -5000, width: 402, height: 20000)
    #expect(!GlassFlowRules.documentWanted(hasImage: true, still: true, age: 3, needed: needed, placed: placed, document: document, velocity: 0, refresh: GlassFlowRules.documentRefresh(unchanged: 1)))
    #expect(GlassFlowRules.documentWanted(hasImage: true, still: true, age: 3, needed: needed, placed: placed, document: document, velocity: 0, refresh: GlassFlowRules.documentRefresh(unchanged: 0)))
    #expect(GlassFlowRules.documentWanted(hasImage: true, still: true, age: 1, needed: needed, placed: placed.offsetBy(dx: 0, dy: 3000), document: document, velocity: 0, refresh: 16), "a picture that no longer covers the glass is asked for at once")
  }

  @Test func `a slow document render spaces out idle refreshes so heavy pages stay smooth`() {
    #expect(GlassFlowRules.documentRefresh(unchanged: 0, lastDuration: 0.02) == 2)
    #expect(GlassFlowRules.documentRefresh(unchanged: 0, lastDuration: 0.3) == 6)
    #expect(GlassFlowRules.documentRefresh(unchanged: 0, lastDuration: 1.5) == 16)
    #expect(GlassFlowRules.documentRefresh(unchanged: 1, lastDuration: 0.3) == 8)

    var pacing = GlassDocumentPacing()
    let areaA = CGRect(x: 0, y: 0, width: 466, height: 6000)
    let areaB = CGRect(x: 0, y: 3000, width: 466, height: 6000)
    #expect(pacing.allows(now: 10, needsCoverage: true, area: areaA))
    pacing.record(duration: 0.3, unchanged: 0, area: areaA, now: 10)
    #expect(!pacing.allows(now: 12, needsCoverage: false, area: areaA))
    #expect(!pacing.allows(now: 12, needsCoverage: true, area: areaA))
    #expect(pacing.allows(now: 12, needsCoverage: true, area: areaB))
    #expect(pacing.allows(now: 16, needsCoverage: false, area: areaA))
    pacing.nudge(now: 11, unchanged: 0)
    #expect(!pacing.allows(now: 11.4, needsCoverage: false, area: areaA))
    #expect(pacing.allows(now: 16, needsCoverage: false, area: areaA))
    pacing.refreshSoon(now: 11)
    #expect(!pacing.allows(now: 11.4, needsCoverage: false, area: areaA))
    #expect(pacing.allows(now: 11.6, needsCoverage: false, area: areaA))
    pacing.reset()
    #expect(pacing.allows(now: 11.4, needsCoverage: false, area: areaA))

    pacing.record(duration: 0.05, unchanged: 3, area: areaA, now: 100)
    #expect(!pacing.allows(now: 103.3, needsCoverage: false, area: areaA))
    pacing.contentChanged(takenAt: 100)
    #expect(pacing.allows(now: 103.3, needsCoverage: false, area: areaA))

    pacing.reset()
    pacing.record(duration: 0.5, unchanged: 3, area: areaA, now: 100)
    pacing.contentChanged(takenAt: 100)
    #expect(!pacing.allows(now: 103.3, needsCoverage: false, area: areaA))
    #expect(pacing.allows(now: 110, needsCoverage: false, area: areaA))

    pacing.reset()
    pacing.record(duration: 0.05, unchanged: 0, area: areaA, now: 98)
    pacing.nudge(now: 100.1, unchanged: 0)
    pacing.recordInvalidated(duration: 0.3, area: areaA, now: 100.3)
    #expect(pacing.lastDuration == 0.3)
    #expect(!pacing.allows(now: 100.5, needsCoverage: false, area: areaA))
    #expect(pacing.allows(now: 100.7, needsCoverage: false, area: areaA))
  }

  @Test func `the glass dozes after half a second of frames with nothing to draw and wakes on the first change`() {
    var doze = GlassDoze()
    var now = 0.0
    func frame(_ signature: Int, busy: Bool = false, step: Double = 1.0 / 60) -> Bool {
      now += step
      return doze.frame(signature: signature, busy: busy, now: now)
    }
    for _ in 0..<(GlassDoze.quietFrames) { #expect(!frame(7)) }
    #expect(frame(7), "the first frame is a reference, then thirty the same, half a second at 60 Hz")
    #expect(!frame(8), "something moved")
    for _ in 0..<(GlassDoze.quietFrames - 1) { _ = frame(8) }
    #expect(frame(8))
    #expect(!frame(8, busy: true), "work in flight keeps it awake")
    doze.wake()
    #expect(!frame(8), "after a wake it counts again from nothing")
    #expect(doze.quiet == 0)
    for _ in 0..<(GlassDoze.quietFrames) { _ = frame(8, step: 1.0 / 120) }
    #expect(!frame(8, step: 1.0 / 120), "thirty frames at 120 Hz are a quarter second, not enough")
    for _ in 0..<(GlassDoze.quietFrames) { _ = frame(8, step: 1.0 / 120) }
    #expect(frame(8, step: 1.0 / 120), "half a second of still frames is, at either rate")
  }

  @Test func `a tone that hasn't settled yet keeps the glass awake`() {
    var gate = GlassToneGate()
    let first = gate.observe(luminance: 0.9, now: 0)
    #expect(first)
    #expect(!gate.isSettling)
    let early = gate.observe(luminance: 0.1, now: 0.1)
    #expect(!early)
    #expect(gate.isSettling, "dark under the bar, not yet for 300 ms")
    let settled = gate.observe(luminance: 0.1, now: 0.45)
    #expect(settled)
    #expect(!gate.isSettling)
    _ = gate.observe(luminance: 0.9, now: 1)
    #expect(gate.isSettling)
    gate.cancelPending()
    #expect(!gate.isSettling, "a bar that leaves mid-change stops the wait")
  }

  @Test func `a zoom change throws away the page picture and the capture made from it`() {
    var watch = GlassZoomWatch()
    let seen = [1, 1, 2.5, 2.5, 2.4].map { watch.observe($0) }
    #expect(seen == [false, false, true, false, true], "the first look is not a change; every step of a pinch is")
  }

  @Test func `a same-document route is a new page for the glass, so the old route's picture is never used`() {
    var gate = GlassSnapshotGate()
    gate.observe(GlassPageKey(page: 1, committed: 3, route: 0))
    let asked = gate.begin(now: 0)
    let routed = gate.observe(GlassPageKey(page: 1, committed: 3, route: 1))
    #expect(routed, "pushState or a hash route, with no commit")
    #expect(!gate.accepts(token: asked, key: GlassPageKey(page: 1, committed: 3, route: 0)), "a picture asked for on the old route is refused")
    let again = gate.observe(GlassPageKey(page: 1, committed: 3, route: 1))
    #expect(!again)
  }

  @Test func `a masked view is never an opaque floor, however solid its fill`() {
    #expect(GlassStacking.coversOpaquely(isPage: false, alpha: 1, fillAlpha: 1, masked: false))
    #expect(!GlassStacking.coversOpaquely(isPage: false, alpha: 1, fillAlpha: 1, masked: true), "a mask can show only part of it")
    #expect(!GlassStacking.coversOpaquely(isPage: true, alpha: 1, fillAlpha: 1, masked: false))
    #expect(!GlassStacking.coversOpaquely(isPage: false, alpha: 0.9, fillAlpha: 1, masked: false))
  }

  @Test func `a container that doesn't clip reaches as far as its children`() {
    let container = CGRect(x: 0, y: 0, width: 400, height: 100)
    let page = CGRect(x: 0, y: 100, width: 400, height: 200)
    #expect(GlassStacking.reach(bounds: container, clips: false, children: [page]) == CGRect(x: 0, y: 0, width: 400, height: 300))
    #expect(GlassStacking.reach(bounds: container, clips: true, children: [page]) == container, "a clipping container ends at its bounds")
    #expect(GlassStacking.reach(bounds: .zero, clips: false, children: [page]) == page, "a zero-size container still holds its children")
    #expect(GlassStacking.reach(bounds: .zero, clips: false, children: []).isNull)
  }

  @Test func `a page-following capture is dropped once when shifting stops, and the copy that replaces it can land`() {
    var follow = GlassPageFollow()
    follow.installed(following: true)
    let firstStill = follow.dropsCapture(shiftable: false)
    #expect(firstStill, "the page's frame no longer allows shifting: its capture goes")
    let whileCopying = (0..<10).map { _ in follow.dropsCapture(shiftable: false) }
    #expect(!whileCopying.contains(true), "the copy started for the still strip is never cancelled while it renders")
    follow.installed(following: false)
    let afterLanding = follow.dropsCapture(shiftable: false)
    #expect(!afterLanding, "a copy that doesn't follow the page stays")
    follow.installed(following: true)
    let shifting = follow.dropsCapture(shiftable: true)
    #expect(!shifting, "a page-following capture stays while shifting is allowed")
    follow.dropped()
    let afterDrop = follow.dropsCapture(shiftable: false)
    #expect(!afterDrop, "a capture already dropped for a new document isn't dropped again")
  }
}
