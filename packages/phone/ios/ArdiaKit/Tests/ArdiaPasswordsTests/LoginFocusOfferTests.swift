import Foundation
import Testing
@testable import ArdiaPasswords

@Suite struct LoginFocusOfferTests {
  @Test func focusReportParsesOnlyExactFocusAndBlurPayloads() {
    #expect(LoginFocusReport.parse(["kind": "focus"]) == .focus)
    #expect(LoginFocusReport.parse(["kind": "blur"]) == .blur)
    #expect(LoginFocusReport.parse(["kind": "focus", "extra": true]) == nil)
    #expect(LoginFocusReport.parse(["kind": "blur", "origin": "https://shop.example"]) == nil)
    #expect(LoginFocusReport.parse(["kind": "submit"]) == nil)
    #expect(LoginFocusReport.parse(["kind": "gone"]) == nil)
    #expect(LoginFocusReport.parse(["kind": ""]) == nil)
    #expect(LoginFocusReport.parse(["kind": 1]) == nil)
    #expect(LoginFocusReport.parse([:]) == nil)
    #expect(LoginFocusReport.parse("focus") == nil)
    #expect(LoginFocusReport.parse(nil) == nil)
    for bad in HostileCorpus.strings {
      #expect(LoginFocusReport.parse(["kind": bad]) == nil)
      #expect(LoginFocusReport.parse(bad) == nil)
    }
  }

  @Test func focusBudgetCapsReportsPerWindowAndRecovers() {
    var budget = LoginFocusBudget(document: 3)
    for index in 0..<LoginFocusBudget.most {
      let allowed = budget.charge(at: Double(index) * 0.1)
      #expect(allowed)
    }
    let blocked = budget.charge(at: 5.0)
    #expect(!blocked)
    let recoveredFirst = budget.charge(at: 10.0)
    #expect(recoveredFirst)
    let recoveredSecond = budget.charge(at: 10.1)
    #expect(recoveredSecond)
    let blockedAgain = budget.charge(at: 10.15)
    #expect(!blockedAgain)
    let afterClockReset = budget.charge(at: 2.0)
    #expect(afterClockReset)
  }

  @Test func offerPresentationBuildsSingleOrCappedMenu() {
    func row(_ id: String, user: String, profile: String) -> PickerRow {
      PickerRow(pick: LoginPick(activation: "act", id: id, origin: "https://shop.example", username: user), profile: profile)
    }
    #expect(LoginOfferPresentation.make(from: []) == nil)
    let one = row("1", user: "ada@shop.example", profile: "Personal")
    #expect(LoginOfferPresentation.make(from: [one]) == .single(one))

    let sameProfile = [row("1", user: "ada", profile: "Personal"), row("2", user: "bo", profile: "Personal")]
    #expect(LoginOfferPresentation.make(from: sameProfile) == .menu(rows: sameProfile, total: 2, showsProfile: false, hasMore: false))

    let multiProfile = [row("1", user: "ada", profile: "Personal"), row("2", user: "ada", profile: "Work")]
    #expect(LoginOfferPresentation.make(from: multiProfile) == .menu(rows: multiProfile, total: 2, showsProfile: true, hasMore: false))

    let many = (0..<10).map { row("\($0)", user: "user\($0)", profile: "Personal") }
    #expect(LoginOfferPresentation.make(from: many) == .menu(rows: Array(many.prefix(LoginOfferPresentation.maxMenuRows)), total: 10, showsProfile: false, hasMore: true))
  }
}
