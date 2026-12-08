import ArdiaDesign
import Metal
import QuartzCore
import UIKit
import WebKit

@MainActor
final class GlassFrames: NSObject {
  static let shared = GlassFrames()

  private let surfaces = NSHashTable<LiquidGlassSurface>.weakObjects()
  private let captures = NSMapTable<AnyObject, GlassCapture>.weakToStrongObjects()
  private let cooldowns = NSMapTable<AnyObject, GlassCooldownBox>.weakToStrongObjects()
  private var link: CADisplayLink?
  private var slowTimer: Timer?
  private var stats = GlassFrameStats()
  private var lastTimestamp: CFTimeInterval = 0
  private var flight = GlassFlight()
  private var stillsWaiting = false
  private var framing = false
  private var framedStills: [LiquidGlassSurface] = []
  private(set) var isAway = false
  private let rest = GlassRest()
  var dozing: Bool { rest.isResting }
  private var lastFrameMs = 1000.0 / 60
  private var checkingPaths = false

  var inFlight: Int { flight.inFlight }

  override init() {
    super.init()
    isAway = UIApplication.shared.applicationState == .background
    let center = NotificationCenter.default
    center.addObserver(self, selector: #selector(leaveForeground), name: UIApplication.didEnterBackgroundNotification, object: nil)
    center.addObserver(self, selector: #selector(returnToForeground), name: UIApplication.willEnterForegroundNotification, object: nil)
    center.addObserver(self, selector: #selector(releaseCaptures), name: UIApplication.didReceiveMemoryWarningNotification, object: nil)
    center.addObserver(self, selector: #selector(keyboardMoves), name: UIResponder.keyboardWillChangeFrameNotification, object: nil)
  }

  @objc private func keyboardMoves() {
    wake("keyboard")
  }

  func attach(_ surface: LiquidGlassSurface) {
    surfaces.add(surface)
    GlassMetal.shared.prepare()
    if let window = surface.window { GlassTouchWatch.install(on: window) }
    schedule()
  }

  func detach(_ surface: LiquidGlassSurface) {
    surfaces.remove(surface)
    captures.removeObject(forKey: surface)
    cooldowns.removeObject(forKey: surface)
    schedule()
  }

  func metalChanged() {
    for surface in surfaces.allObjects { surface.metalChanged() }
    schedule()
  }

  func sourcesChanged() {
    for surface in surfaces.allObjects { surface.needsPath() }
    schedule()
  }

  func pathChecked(changed: Bool) {
    if changed {
      schedule()
    } else if !checkingPaths {
      reconcile()
    }
  }

  func stir(_ why: String) {
    if dozing { wake(why) }
  }

  func touched() {
    let now = CACurrentMediaTime()
    let enumerator = captures.objectEnumerator()
    while let capture = enumerator?.nextObject() as? GlassCapture { capture.page.nudge(now: now) }
    wake("touch")
  }

  private func passDue(_ owner: AnyObject, now: CFTimeInterval) -> Bool {
    guard let box = cooldowns.object(forKey: owner) else { return true }
    return box.cooldown.passDue(now: now)
  }

  func isOverBudget(_ owner: AnyObject?) -> Bool {
    guard let owner, let box = cooldowns.object(forKey: owner) else { return false }
    return box.cooldown.isCooling(now: CACurrentMediaTime())
  }

  @objc private func leaveForeground() {
    isAway = true
    schedule()
    if PhoneTestBuild.isOn {
      let kept = (captures.objectEnumerator()?.allObjects ?? []).compactMap { ($0 as? GlassCapture)?.texture }
      NSLog("PAGELAB look glass suspended in the background: %d surfaces, %d captures kept, current textures %d KB", surfaces.count, kept.count, kept.reduce(0) { $0 + $1.width * $1.height * 4 } / 1024)
    }
  }

  @objc private func returnToForeground() {
    guard isAway else { return }
    isAway = false
    if PhoneTestBuild.isOn { NSLog("PAGELAB look glass resumed in the foreground: %d surfaces", surfaces.count) }
    cooldowns.removeAllObjects()
    for surface in surfaces.allObjects { surface.needsPath() }
    schedule()
    for surface in surfaces.allObjects where surface.window != nil && surface.stillPending { surface.drawPendingStill() }
  }

  private let warmedOwners = NSHashTable<AnyObject>.weakObjects()

  func submitStill(_ surface: LiquidGlassSurface) {
    guard !isAway else {
      surface.stillPending = true
      return
    }
    guard let pipeline = GlassMetal.shared.pipeline, let commands = GlassMetal.shared.queue else { return }
    guard flight.reserve() else {
      surface.stillPending = true
      stillsWaiting = true
      return
    }
    surface.stillPending = false
    let jobs = surface.plan(with: nil, space: nil)
    guard !jobs.isEmpty else {
      flight.finish()
      return
    }
    GlassRenderer.shared.run(blurs: [], draws: jobs, pipeline: pipeline, commands: commands) { GlassFrames.shared.finished() }
  }

  func drawsInThisFrame(_ surface: LiquidGlassSurface) -> Bool {
    guard framing else { return false }
    if !framedStills.contains(where: { $0 === surface }) { framedStills.append(surface) }
    return true
  }

  private func finished() {
    flight.finish()
    stillsWaiting = false
    for surface in surfaces.allObjects where surface.window != nil && (surface.stillPending || surface.needsRetry) && !surface.wantsFrames {
      surface.drawPendingStill()
    }
  }

  @objc func releaseCaptures() {
    let enumerator = captures.objectEnumerator()
    while let capture = enumerator?.nextObject() as? GlassCapture { capture.release() }
    captures.removeAllObjects()
    GlassMetal.shared.flushTextures()
    for surface in surfaces.allObjects { surface.invalidate() }
  }

  func schedule() {
    wake("schedule")
    reconcile()
  }

  private func reconcile() {
    let attached = isAway ? [] : surfaces.allObjects.filter { $0.window != nil }
    var framed: [LiquidGlassSurface] = []
    var wantsSlow = false
    for surface in attached {
      if surface.wantsFrames {
        framed.append(surface)
      } else if !surface.classic {
        wantsSlow = true
      }
    }
    if framed.isEmpty {
      stopDozing()
      link?.invalidate()
      link = nil
      if !isAway, captures.count > 0 { trimCaptures(keeping: []) }
    } else if dozing {
      if Set(framed.map(ObjectIdentifier.init)) != rest.surfaces { wake("surfaces") }
    } else if link == nil {
      let made = CADisplayLink(target: self, selector: #selector(frame(_:)))
      made.preferredFrameRateRange = CAFrameRateRange(minimum: 60, maximum: 120, preferred: 120)
      made.add(to: .main, forMode: .common)
      link = made
      lastTimestamp = 0
    }
    if wantsSlow, slowTimer == nil {
      let timer = Timer(timeInterval: LiquidGlassRules.pageCheckInterval, repeats: true) { _ in
        MainActor.assumeIsolated { GlassFrames.shared.checkPaths() }
      }
      RunLoop.main.add(timer, forMode: .common)
      slowTimer = timer
    } else if !wantsSlow, let timer = slowTimer {
      timer.invalidate()
      slowTimer = nil
    }
  }

  private func trimCaptures(keeping owners: [AnyObject]) {
    let keys = captures.keyEnumerator().allObjects as [AnyObject]
    for key in keys where !owners.contains(where: { $0 === key }) {
      captures.object(forKey: key)?.release()
      captures.removeObject(forKey: key)
    }
    if owners.isEmpty { GlassMetal.shared.flushTextures() }
  }

  private func checkPaths() {
    guard !isAway else { return reconcile() }
    checkingPaths = true
    for surface in surfaces.allObjects where surface.window != nil && surface.wantsPathChecks { surface.needsPath() }
    checkingPaths = false
    reconcile()
  }

  private func wake(_ why: String) {
    guard rest.stop(why) else { return }
    lastTimestamp = 0
    reconcile()
  }

  private func stopDozing() {
    if rest.stop(nil) { lastTimestamp = 0 }
  }

  private func startDozing(_ live: [LiquidGlassSurface]) {
    guard !dozing else { return }
    link?.invalidate()
    link = nil
    var pages: [WKWebView] = []
    let enumerator = captures.objectEnumerator()
    while let capture = enumerator?.nextObject() as? GlassCapture {
      if let web = capture.page.watched { pages.append(web) }
    }
    rest.start(live, pages: pages, tick: { GlassFrames.shared.dozeTick() }, wake: { GlassFrames.shared.wake($0) })
  }

  private func dozeTick() {
    guard dozing else { return }
    tick(now: CACurrentMediaTime(), frameMs: lastFrameMs, fromLink: false)
  }

  private static func combine(_ rect: CGRect, into hasher: inout Hasher) {
    hasher.combine(rect.minX)
    hasher.combine(rect.minY)
    hasher.combine(rect.width)
    hasher.combine(rect.height)
  }

  private static func combine(_ web: WKWebView, into hasher: inout Hasher) {
    let scroll = web.scrollView
    hasher.combine(scroll.contentOffset.x)
    hasher.combine(scroll.contentOffset.y)
    hasher.combine(scroll.zoomScale)
    hasher.combine(scroll.contentSize.width)
    hasher.combine(scroll.contentSize.height)
    hasher.combine(web.bounds.width)
    hasher.combine(web.bounds.height)
  }

  @objc private func frame(_ link: CADisplayLink) {
    let frameMs = max(link.targetTimestamp - link.timestamp, 1.0 / 120) * 1000
    lastFrameMs = frameMs
    tick(now: link.timestamp, frameMs: frameMs, fromLink: true)
  }

  private func tick(now: CFTimeInterval, frameMs: Double, fromLink: Bool) {
    let started = CACurrentMediaTime()
    if PhoneTestBuild.isOn, fromLink, lastTimestamp > 0 {
      stats.note(interval: now - lastTimestamp, target: frameMs / 1000)
    }
    if fromLink { lastTimestamp = now }
    let live = isAway ? [] : surfaces.allObjects.filter { $0.window != nil && $0.wantsFrames }
    guard !live.isEmpty else {
      reconcile()
      return
    }
    guard let pipeline = GlassMetal.shared.pipeline, let commands = GlassMetal.shared.queue else { return }
    guard flight.reserve() else {
      if PhoneTestBuild.isOn { stats.dropped += 1 }
      return
    }
    framing = true
    var blurs: [GlassBlurJob] = []
    var draws: [GlassDrawJob] = []
    var groups: [ObjectIdentifier: (owner: AnyObject, space: UIView, members: [LiquidGlassSurface])] = [:]
    var still: [LiquidGlassSurface] = []
    for surface in live {
      surface.followPresentation()
      if LiquidGlassRules.acceptsCapture(surface.choice.path), let owner = surface.captureOwner, let space = GlassBackdrop.space(for: surface) {
        groups[ObjectIdentifier(owner), default: (owner, space, [])].members.append(surface)
      } else {
        still.append(surface)
      }
    }
    for entry in groups.values {
      let capture = captures.object(forKey: entry.owner) ?? GlassCapture(warmed: warmedOwners.contains(entry.owner))
      captures.setObject(capture, forKey: entry.owner)
      if capture.page.onMainWork == nil {
        capture.page.onMainWork = { [weak capture] ms, privately, consentWindow in capture?.noteMainThread(ms: ms, now: CACurrentMediaTime(), captured: false, privately: privately, consentWindow: consentWindow) }
      }
      if passDue(entry.owner, now: CACurrentMediaTime()) {
        collect(capture, entry.space, entry.members, owner: entry.owner, blurs: &blurs, now: now, frameMs: frameMs)
      } else if PhoneTestBuild.isOn {
        stats.slowedPasses += 1
      }
      for surface in entry.members {
        draws += surface.plan(with: LiquidGlassRules.acceptsCapture(surface.choice.path) ? capture : nil, space: entry.space)
      }
    }
    for surface in still { draws += surface.plan(with: nil, space: nil) }
    let consent = UsageConsent.state()
    let consentWindow = consent.sharing ? consent.generation : nil
    for surface in live { surface.noteLensShown(now: now, consentWindow: consentWindow) }
    if PhoneTestBuild.isOn {
      for surface in live where surface.choice.path == .live {
        if surface.showsLens {
          stats.lensFrames += 1
        } else {
          stats.clearFrames += 1
          stats.clearReasons[surface.clearReason, default: 0] += 1
        }
      }
    }
    framing = false
    let stills = framedStills
    framedStills.removeAll()
    for surface in stills where surface.window != nil { draws += surface.plan(with: nil, space: nil) }
    let drawing = !blurs.isEmpty || !draws.isEmpty
    if drawing {
      GlassRenderer.shared.run(blurs: blurs, draws: draws, pipeline: pipeline, commands: commands) { GlassFrames.shared.finished() }
    } else {
      flight.finish()
    }
    trimCaptures(keeping: groups.values.map(\.owner))
    if PhoneTestBuild.isOn, fromLink {
      stats.noteTick(ms: (CACurrentMediaTime() - started) * 1000)
      if let line = stats.report(now: now, surfaces: live.count) { NSLog("%@", line) }
    }
    let clear = live.contains { $0.choice.path == .live && !$0.showsLens }
    let busy = drawing || clear || flight.inFlight > 0 || stillsWaiting || live.contains { $0.needsRetry || $0.stillPending } || groups.values.contains { entry in
      guard let capture = captures.object(forKey: entry.owner) else { return true }
      return capture.hasWork || capture.waits(now: now) || capture.motion.holds(now: now) || capture.tone.isSettling || capture.page.watched?.isLoading == true
    }
    var scene = 0
    var mark = 0
    for surface in live {
      var hasher = Hasher()
      hasher.combine(ObjectIdentifier(surface))
      hasher.combine(surface.showsLens)
      if let space = GlassBackdrop.space(for: surface), let region = surface.region(in: space) { GlassFrames.combine(region, into: &hasher) }
      scene &+= hasher.finalize()
    }
    var surveyChanged = false
    for entry in groups.values {
      guard let capture = captures.object(forKey: entry.owner) else { continue }
      if capture.takeSurveyChange() { surveyChanged = true }
      var seen = Hasher()
      seen.combine(ObjectIdentifier(entry.owner))
      seen.combine(capture.signatureValue)
      if let web = capture.page.watched { GlassFrames.combine(web, into: &seen) }
      scene &+= seen.finalize()
      var held = Hasher()
      held.combine(ObjectIdentifier(entry.owner))
      held.combine(capture.generation)
      held.combine(capture.page.generation)
      mark &+= held.finalize()
    }
    let (quiet, sceneMoved) = rest.frame(scene: scene, mark: mark, busy: busy, now: now)
    if dozing {
      let missed = !quiet && (sceneMoved || surveyChanged)
      if missed, !rest.privately, !live.contains(where: \.privately) { PendingCounts.add(PendingCounts.glassDozeMisses, sampledWindow: rest.consentWindow) }
      if !quiet { wake(missed ? "changed" : "busy") }
    } else if quiet, fromLink, !GlassLaunch.staysAwake {
      startDozing(live)
    }
    reconcile()
  }

  private func collect(_ capture: GlassCapture, _ space: UIView, _ members: [LiquidGlassSurface], owner: AnyObject, blurs: inout [GlassBlurJob], now: CFTimeInterval, frameMs: Double) {
    let started = CACurrentMediaTime()
    let workPrivately = members.contains(where: \.privately)
    let consent = UsageConsent.state()
    let workWindow = consent.sharing ? consent.generation : nil
    var capturedNow = false
    var landingMs = 0.0
    var landingCounted = true
    var marks: [String] = []
    var pageLoading = false
    func mark(_ name: String) { if PhoneTestBuild.isOn { marks.append("\(name)=\(String(format: "%.1f", (CACurrentMediaTime() - started) * 1000))") } }
    defer {
      let spent = GlassLaunch.slowPasses && capturedNow ? max((CACurrentMediaTime() - started) * 1000, 40) : (CACurrentMediaTime() - started) * 1000
      if PhoneTestBuild.isOn, spent > frameMs { NSLog("PAGELAB look glass slow pass %@ %.1f ms: %@", members.map(\.label).joined(separator: ","), spent, marks.joined(separator: " ")) }
      capture.noteMainThread(ms: spent, now: now, captured: capturedNow, privately: workPrivately, consentWindow: workWindow, uncountedMs: landingCounted ? 0 : landingMs, duringPageLoad: pageLoading)
      if capturedNow { warmedOwners.add(owner) }
      if PhoneTestBuild.isOn { stats.mainMs.append(spent) }
      if capture.overBudget(now: now, frameMs: frameMs), !isOverBudget(owner) {
        let publiclyOverBudget = capture.overBudgetPublicly(now: now, frameMs: frameMs, consentWindow: workWindow)
        let box = cooldowns.object(forKey: owner) ?? GlassCooldownBox()
        box.cooldown.trip(now: CACurrentMediaTime())
        cooldowns.setObject(box, forKey: owner)
        capture.forgetSamples()
        if publiclyOverBudget, !members.contains(where: \.privately) { PendingCounts.add(PendingCounts.glassCapturesOverBudget, sampledWindow: workWindow) }
        NSLog("PAGELAB look glass capture over budget: %@ keeps its lens and captures every %.2f s for %.0f s (trip %d, last %.1f ms)", members.map(\.label).joined(separator: ","), LiquidGlassRules.coolingPassInterval(trips: box.cooldown.trips), LiquidGlassRules.budgetCooldown(trips: box.cooldown.trips), box.cooldown.trips, spent)
        members.forEach { $0.needsPath() }
      }
    }
    var wanted = CGRect.null
    var blur: GlassCapture.Blur?
    for surface in members {
      guard let region = surface.region(in: space) else { continue }
      wanted = wanted.union(region.insetBy(dx: -surface.marginPoints, dy: -surface.marginPoints))
      let asked = surface.captureBlur
      if blur.map({ asked.points > $0.points }) ?? true { blur = asked }
    }
    guard let blur else { return }
    let pixelsPerPoint = blur.pixelsPerPoint
    let strip = wanted.intersection(space.bounds)
    guard !strip.isNull, !strip.isEmpty else { return }
    let method = GlassLaunch.capture
    let sourceWhole = members[0].backdropMode == .source
    let pieces: [GlassLayerPiece]
    let web: WKWebView?
    if sourceWhole {
      web = method == .auto ? GlassSources.page(in: space) : nil
      if capture.presence.note(present: web != nil), members.contains(where: \.overlay) {
        capture.drop()
        for surface in members where surface.overlay { surface.dropLensNow() }
      }
      if method == .auto, web == nil, GlassSources.holdsPage(in: space) || members.contains(where: \.waitsForPage) {
        capture.drop()
        return
      }
      let reach = GlassLaunch.pageShot == .pdf ? GlassFlowRules.captureReach(speed: hypot(capture.page.velocity.x, capture.page.velocity.y)) : GlassFlowRules.scrollReach
      wanted = web == nil ? space.bounds : strip.insetBy(dx: 0, dy: -reach)
      pieces = GlassBackdrop.pieces(of: space, covering: wanted, web: web)
    } else if let root = members[0].backdropRoot {
      wanted = strip
      let found = method == .auto ? GlassSources.page(in: root) : nil
      web = found.flatMap { candidate in members.contains { $0.isDescendant(of: candidate) } ? nil : candidate }
      pieces = GlassBackdrop.pieces(under: members[0], root: root, covering: wanted, web: web)
    } else {
      return
    }
    mark("pieces\(pieces.count)")
    pageLoading = web?.isLoading == true
    capture.strikes = LiquidGlassRules.captureStrikes
    let pageIndex = pieces.firstIndex { $0.page != nil }
    let page = pageIndex.map { pieces[$0] }
    let near = strip.insetBy(dx: 0, dy: -GlassFlowRules.scrollReach)
    let pageFrame = page.map { $0.bounds.applying($0.transform) } ?? .null
    let shiftable = sourceWhole && GlassLaunch.pageMode == .shift && pageFrame.contains(strip) && GlassFlowRules.shiftable(pageIndex: pageIndex, overlapsAbove: pieces.map { $0.bounds.applying($0.transform).intersects(near) })
    if PhoneTestBuild.isOn, sourceWhole, web != nil, !shiftable {
      let reason = GlassLaunch.pageMode != .shift ? "mode" : !pageFrame.contains(strip) ? "frame" : page == nil ? "nopage" : "overlap"
      stats.unshifted[reason, default: 0] += 1
    }
    let toneMembers = members.filter { $0.tellsTone && GlassToneSend.tells(source: $0.source) }
    if let web, page != nil, capture.page.observe(web, now: now) {
      capture.drop()
      for surface in members where surface.overlay { surface.dropLensNow() }
      if capture.page.arrived { capture.motion.arrive(now: now) }
      capture.tone = GlassToneGate()
      if !toneMembers.isEmpty { NotificationCenter.default.post(name: GlassTone.changed, object: web) }
    }
    capture.motion.observe(pieces.map { $0.bounds.applying($0.transform) }, in: space.bounds, now: now)
    capture.page.heldUntil = capture.motion.heldUntil
    let held = capture.motion.holds(now: now)
    if held != capture.wasHeld {
      capture.wasHeld = held
      if PhoneTestBuild.isOn { NSLog("PAGELAB time glass hold %@ %.0f", held ? "on" : "off", Date().timeIntervalSince1970 * 1000) }
    }
    if held {
      if PhoneTestBuild.isOn { stats.heldFrames += 1 }
      return
    }
    let landingStarted = CACurrentMediaTime()
    if let landed = capture.land(blurs: &blurs, now: now) {
      landingMs = (CACurrentMediaTime() - landingStarted) * 1000
      landingCounted = !capture.landedPrivately && capture.landedWindow == workWindow
      finish(landed, capture: capture, members: members, pieces: pieces.count, sourceWhole: sourceWhole, page: web != nil)
    }
    if capture.dropsPageCapture(shiftable: shiftable) {
      capture.drop()
      if PhoneTestBuild.isOn { NSLog("PAGELAB look glass %@ page capture dropped: the page no longer shifts under it", members.map(\.label).joined(separator: ",")) }
    }
    capture.survey(pieces, rect: shiftable ? strip : wanted, shiftable: shiftable)
    capture.restyle(blur)
    mark("survey")
    if let web, let page {
      let under = strip.applying(page.transform.inverted())
      capture.page.request(web, around: under, pixelsPerPoint: pixelsPerPoint, now: now, privately: workPrivately, consentWindow: workWindow)
      let toneStrip = GlassFrames.toneStrip(of: toneMembers, in: space)
      if toneStrip.isNull { capture.tone.cancelPending() }
      if !toneStrip.isNull, let luminance = capture.page.luminance(under: toneStrip.applying(page.transform.inverted()), of: web), capture.tone.observe(luminance: luminance, now: now), let dark = capture.tone.dark {
        NotificationCenter.default.post(name: GlassTone.changed, object: web, userInfo: [GlassTone.darkKey: dark])
        if PhoneTestBuild.isOn {
          stats.toneFlips += 1
          NSLog("PAGELAB glass tone %@ (under the bar %.2f)", dark ? "dark" : "light", luminance)
        }
      }
    } else {
      capture.tone.cancelPending()
    }
    mark("request")
    var need: CGRect?
    var pageOnly: (steps: GlassSteps, drawn: CGRect)?
    if shiftable, let web, let page {
      guard let placed = capture.page.placed(web) else { return }
      let drawing = GlassSteps.page(placed.image, in: placed.rect, across: web.bounds, transform: page.transform)
      wanted = wanted.intersection(drawing.drawn)
      guard !wanted.isNull, !wanted.isEmpty else { return }
      pageOnly = drawing
      need = GlassFlowRules.captureNeed(footprint: strip, velocity: capture.page.velocity)
    } else {
      wanted = sourceWhole && web != nil ? near : wanted
    }
    guard capture.wants(wanted, need: need, now: now, gap: sourceWhole && web == nil ? LiquidGlassRules.backdropRefresh : 0) else { return }
    if !shiftable, let web, let page, !capture.page.covers(wanted.applying(page.transform.inverted()), of: web) { return }
    if let pageOnly {
      let outcome: GlassCapture.Outcome
      if GlassLaunch.offMain {
        outcome = capture.start(rect: wanted, blur: blur, now: now, steps: pageOnly.steps, follow: web, privately: workPrivately, consentWindow: workWindow)
      } else {
        outcome = capture.capture(rect: wanted, blur: blur, blurs: &blurs, now: now) { context in
          pageOnly.steps.draw(in: context)
          return true
        }
        if outcome == .captured { capture.follow(web) }
      }
      mark("page")
      if outcome != .waiting { capturedNow = true }
      if outcome == .captured || outcome == .failed { finish(outcome, capture: capture, members: members, pieces: 1, sourceWhole: sourceWhole, page: true) }
      return
    }
    let pieceMethod: GlassLaunch.Capture = method == .auto ? (sourceWhole && web == nil ? capture.wholeMethod : .layer) : method
    if GlassLaunch.offMain, pieceMethod == .layer, !pieces.isEmpty {
      let made = GlassSteps.make(pieces, page: capture.page, pixelsPerPoint: pixelsPerPoint)
      if made == nil, PhoneTestBuild.isOn { NSLog("PAGELAB look glass copy refused for %@: %@", members.map(\.label).joined(separator: ","), GlassLayerCopy.refused) }
      if let steps = made {
        mark("copy\(steps.layers)")
        if GlassLaunch.copyProbe { GlassCopyProbe.arm(capture, pieces: pieces, rect: wanted, pixelsPerPoint: pixelsPerPoint) }
        let outcome = capture.start(rect: wanted, blur: blur, now: now, steps: steps, follow: shiftable ? web : nil, privately: workPrivately, consentWindow: workWindow)
        if outcome == .started { capturedNow = true }
        if outcome == .failed { finish(.failed, capture: capture, members: members, pieces: pieces.count, sourceWhole: sourceWhole, page: web != nil) }
        return
      }
    }
    let outcome = capture.capture(rect: wanted, blur: blur, blurs: &blurs, now: now) { context in
      guard method != .none, !pieces.isEmpty else { return false }
      var drew = true
      for piece in pieces {
        let pieceStarted = CACurrentMediaTime()
        if !GlassBackdrop.draw(piece, method: pieceMethod, page: capture.page, in: context) { drew = false }
        let pieceMs = (CACurrentMediaTime() - pieceStarted) * 1000
        if PhoneTestBuild.isOn, pieceMs > 2 { marks.append("\(piece.page != nil ? "page" : piece.view.map { String(describing: type(of: $0)) } ?? "fill")=\(String(format: "%.1f", pieceMs))") }
      }
      return drew
    }
    mark("capture")
    if outcome == .captured || outcome == .failed { capturedNow = true }
    if outcome == .captured { capture.follow(shiftable ? web : nil) }
    finish(outcome, capture: capture, members: members, pieces: pieces.count, sourceWhole: sourceWhole, page: web != nil)
  }

  static func toneStrip(of members: [LiquidGlassSurface], in space: UIView) -> CGRect {
    members.filter { !$0.overlay }.compactMap { member in member.region(in: space).map { $0.insetBy(dx: -member.marginPoints, dy: -member.marginPoints) } }.reduce(CGRect.null) { $0.union($1) }.intersection(space.bounds)
  }

  private func finish(_ outcome: GlassCapture.Outcome, capture: GlassCapture, members: [LiquidGlassSurface], pieces: Int, sourceWhole: Bool, page: Bool) {
    switch outcome {
    case .captured:
      if PhoneTestBuild.isOn {
        let timing = capture.lastTiming
        stats.noteCapture(ms: timing.offMain ? nil : timing.ms, pieces: pieces)
        if timing.offMain { stats.offMainMs.append(timing.ms) }
        stats.snapshotMs += capture.page.takeLatencies()
        let counts = capture.page.takeCounts()
        stats.kept += counts.kept
        stats.rejected += counts.rejected
        stats.uncovered += counts.uncovered
        stats.moving += counts.moving
      }
    case .failed:
      if GlassLaunch.capture == .auto, sourceWhole, !page, capture.wholeMethod == .layer {
        capture.wholeMethod = .hierarchy
        if PhoneTestBuild.isOn { NSLog("PAGELAB look glass %@ backdrop is blank to the layer tree; drawing its view hierarchy instead", members.map(\.label).joined(separator: ",")) }
      }
      if PhoneTestBuild.isOn {
        stats.failed += 1
        if capture.failures == 1 { NSLog("PAGELAB look glass capture failed: %@ shows clear glass and tries again", members.map(\.label).joined(separator: ",")) }
      }
    case .started, .waiting:
      break
    }
  }
}
