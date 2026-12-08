import CoreGraphics
import Testing
@testable import PhoneMotion

private func state(keyboard: CGFloat = 0, anticipated: CGFloat? = nil, landed: Bool, shown: Bool = true, closing: Bool = false, reduceMotion: Bool) -> StageLiftState {
  StageLiftState(keyboardHeight: keyboard, safeBottom: 34, anticipated: anticipated, hasLanded: landed, isShown: shown, isClosing: closing, reduceMotion: reduceMotion)
}

@Test func reduceMotionOpensAtItsRestingLiftSoLandingOnlyFades() {
  let before = state(landed: false, reduceMotion: true).lift
  let after = state(landed: true, reduceMotion: true).lift
  #expect(before == 34)
  #expect(after == 34)
}

@Test func reduceMotionClosesInPlaceWithoutDroppingToTheBottomEdge() {
  #expect(state(landed: true, closing: true, reduceMotion: true).lift == 34)
}

@Test func withMotionTheStageRisesFromTheBottomEdgeToItsRestingLift() {
  #expect(state(landed: false, reduceMotion: false).lift == 0)
  #expect(state(landed: true, reduceMotion: false).lift == 34)
  #expect(state(landed: true, closing: true, reduceMotion: false).lift == 0)
}

@Test func aShownKeyboardAlwaysOwnsTheLift() {
  for reduceMotion in [false, true] {
    #expect(state(keyboard: 300, landed: false, reduceMotion: reduceMotion).lift == 300)
    #expect(state(keyboard: 300, landed: true, closing: true, reduceMotion: reduceMotion).lift == 300)
  }
}

@Test func anAnticipatedKeyboardLiftsTheStageBeforeItLands() {
  #expect(state(anticipated: 320, landed: false, reduceMotion: false).lift == 320)
  #expect(state(anticipated: 320, landed: false, closing: true, reduceMotion: false).lift == 0)
}

@Test func reduceMotionHoldsTheLiftWhenSearchClosesWithTheKeyboardUpSoTheKeyboardLeavingCannotSlideIt() {
  let closingOverKeyboard = state(keyboard: 300, landed: true, reduceMotion: true)
  #expect(closingOverKeyboard.holdsLiftOnClose)
  #expect(closingOverKeyboard.lift == 300)
  #expect(!state(keyboard: 300, landed: true, reduceMotion: false).holdsLiftOnClose)
}

@Test func anAnticipatedLiftIsHeldOnCloseWithOrWithoutReduceMotion() {
  #expect(state(anticipated: 320, landed: false, reduceMotion: false).holdsLiftOnClose)
  #expect(state(anticipated: 320, landed: false, reduceMotion: true).holdsLiftOnClose)
}

@Test func reduceMotionKeepsAnExpiredKeyboardAnticipationInPlaceInsteadOfSpringingDown() {
  let anticipating = state(anticipated: 320, landed: false, reduceMotion: true)
  #expect(!anticipating.settlesAnticipation)
  #expect(anticipating.keepsAnticipation(whenKeyboardMovesTo: 0))
  #expect(!anticipating.keepsAnticipation(whenKeyboardMovesTo: 300))
  #expect(anticipating.lift == 320)
}

@Test func withMotionAnExpiredKeyboardAnticipationSettlesToTheSafeArea() {
  let anticipating = state(anticipated: 320, landed: false, reduceMotion: false)
  #expect(anticipating.settlesAnticipation)
  #expect(!anticipating.keepsAnticipation(whenKeyboardMovesTo: 0))
}

@Test func reduceMotionKeepsHeldLiftThroughKeyboardFramesWhileClosing() {
  #expect(!state(keyboard: 300, landed: true, closing: true, reduceMotion: true).releasesHeldLiftOnKeyboardMatch)
  #expect(state(keyboard: 300, landed: true, closing: false, reduceMotion: true).releasesHeldLiftOnKeyboardMatch)
  #expect(state(keyboard: 300, landed: true, closing: true, reduceMotion: false).releasesHeldLiftOnKeyboardMatch)
}
