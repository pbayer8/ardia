package com.ardia.phone

import android.content.Context
import com.ardia.logins.LoginSaveSettings
import com.ardia.logins.LoginStore
import com.ardia.logins.PageLogins
import com.ardia.sync.SyncController
import expo.modules.kotlin.exception.CodedException
import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.drop
import kotlinx.coroutines.launch

class LoginsModule : Module() {
    private val context: Context get() = appContext.reactContext?.applicationContext ?: throw CodedException("ERR_NO_CONTEXT", "The app context is gone", null)
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private var watching: Job? = null

    override fun definition() = ModuleDefinition {
        Name("ArdiaLogins")

        Events("onLoginsChange")

        AsyncFunction("state") { -> state(context) }

        AsyncFunction("setEnabled") { on: Boolean ->
            val app = context
            val store = LoginStore.shared(app)
            lab("switch asked ${if (on) "on" else "off"}: supported ${LoginStore.supported(app)}, screen lock ${LoginStore.deviceSecure(app)}, can prove ${LoginStore.canProve(app)}")
            if (!LoginStore.supported(app)) return@AsyncFunction state(app)
            if (on) {
                when (LoginStore.lock(app)) {
                    com.ardia.logins.Readiness.NOT_READY -> return@AsyncFunction state(app) + ("needsScreenLock" to true)
                    com.ardia.logins.Readiness.UNKNOWN -> return@AsyncFunction state(app) + ("lockUnavailable" to true)
                    com.ardia.logins.Readiness.READY -> Unit
                }
                if (!LoginStore.switchOn(app, true)) {
                    lab("the switch couldn't be saved on")
                    return@AsyncFunction state(app) + ("saveFailed" to true)
                }
                SyncController.active?.refreshLogins()
            } else {
                val saved = LoginStore.switchOn(app, false)
                if (!saved) lab("the switch couldn't be saved off; it reads off until a retry saves it")
                store.revoke()
                PageLogins.eligibilityChangedSoon()
            }
            state(app)
        }

        AsyncFunction("removeFromPhone") { ->
            val app = context
            val saved = LoginStore.switchOn(app, false)
            val ok = LoginStore.shared(app).revoke()
            PageLogins.eligibilityChangedSoon()
            lab("remove from phone asked: ${if (ok) "nothing left" else "still something on this phone"}; filling turned off${if (saved) "" else " (not saved yet)"}")
            state(app)
        }

        AsyncFunction("openProviderSettings") { -> Unit }

        AsyncFunction("setOffersToSave") { on: Boolean ->
            val app = context
            val saved = LoginSaveSettings.serially { LoginSaveSettings.shared(app).setOffers(on) }
            lab("offer to save asked ${if (on) "on" else "off"}${if (saved) "" else " (not saved)"}")
            LoginStore.changed()
            PageLogins.eligibilityChangedSoon()
            state(app)
        }

        AsyncFunction("clearNeverSaved") { ->
            val app = context
            val saved = LoginSaveSettings.serially { LoginSaveSettings.shared(app).clearNever() }
            if (!saved) lab("the never-saved sites couldn't be cleared")
            LoginStore.changed()
            state(app)
        }

        OnStartObserving("onLoginsChange") {
            watching?.cancel()
            watching = scope.launch {
                LoginStore.changes.drop(1).collect { runCatching { sendEvent("onLoginsChange", state(context)) } }
            }
        }

        OnStopObserving("onLoginsChange") {
            watching?.cancel()
            watching = null
        }

        OnActivityEntersForeground {
            PageLogins.foreground = true
            scope.launch {
                val app = context
                LoginStore.retryUnsavedOff(app)
                LoginStore.shared(app).reconcile()
                if (LoginStore.switchedOn(app)) SyncController.active?.refreshLogins()
            }
        }

        OnActivityEntersBackground {
            PageLogins.foreground = false
        }

        OnDestroy {
            scope.cancel()
        }
    }

    private fun lab(line: String) {
        if (PhoneLab.isOn) android.util.Log.i("PAGELAB", "PAGELAB logins $line")
    }

    private fun state(app: Context): Map<String, Any> {
        val store = LoginStore.shared(app)
        val supported = LoginStore.supported(app)
        val on = supported && LoginStore.switchedOn(app)
        LoginStore.retryUnsavedOff(app)
        val ready = store.reconcile() && on
        return buildMap {
            put("supported", supported)
            put("providerEnabled", on)
            put("count", if (ready) store.count else 0)
            val saves = LoginSaveSettings.shared(app)
            put("offersToSave", saves.offers())
            put("neverSaved", saves.never().size)
            if (on) {
                when (LoginStore.lock(app)) {
                    com.ardia.logins.Readiness.NOT_READY -> put("needsScreenLock", true)
                    com.ardia.logins.Readiness.UNKNOWN -> put("lockUnavailable", true)
                    com.ardia.logins.Readiness.READY -> Unit
                }
            }
            if (store.revokeFailed) put("leftOnPhone", true)
            if (LoginStore.offUnsaved(app)) put("offNotSaved", true)
        }
    }
}
