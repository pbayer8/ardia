import ArdiaPasswords
import ArdiaSync
import ExpoModulesCore
import Foundation
import UIKit

public final class LoginsModule: Module {
  public func definition() -> ModuleDefinition {
    Name("ArdiaLogins")
    Events("onLoginsChange")

    OnStartObserving {
      onMain { [weak self] in
        PhoneLogins.shared.listener = { state in self?.sendEvent("onLoginsChange", state.payload) }
      }
    }

    OnStopObserving {
      onMain { PhoneLogins.shared.listener = nil }
    }

    AsyncFunction("state") { (promise: Promise) in
      PageViewModule.main(promise) { await PhoneLogins.shared.currentState().payload }
    }

    AsyncFunction("removeFromPhone") { (promise: Promise) in
      PageViewModule.main(promise) { await PhoneLogins.shared.removeFromPhone().payload }
    }

    AsyncFunction("setEnabled") { (enabled: Bool, promise: Promise) in
      PageViewModule.main(promise) { await PhoneLogins.shared.setEnabled(enabled).payload }
    }

    AsyncFunction("setOffersToSave") { (on: Bool, promise: Promise) in
      PageViewModule.main(promise) { await PhoneLogins.shared.setOffersToSave(on).payload }
    }

    AsyncFunction("clearNeverSaved") { (promise: Promise) in
      PageViewModule.main(promise) { await PhoneLogins.shared.clearNeverSaved().payload }
    }

    AsyncFunction("fill") { (pageID: String, promise: Promise) in
      PageViewModule.main(promise) { await PageView.host(of: pageID)?.fillPassword() ?? false }
    }
  }
}
