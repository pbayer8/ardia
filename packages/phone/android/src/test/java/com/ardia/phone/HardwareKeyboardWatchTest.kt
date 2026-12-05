package com.ardia.phone

import android.content.ComponentCallbacks
import android.content.ContextWrapper
import android.content.res.Configuration
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class HardwareKeyboardWatchTest {
    private val app = RuntimeEnvironment.getApplication()

    private fun config(keyboard: Int, hidden: Int) = Configuration().apply {
        this.keyboard = keyboard
        this.hardKeyboardHidden = hidden
    }

    @Test
    fun shownRequiresAnAttachedVisibleQwertyKeyboard() {
        assertTrue(HardwareKeyboardWatch.isShown(config(Configuration.KEYBOARD_QWERTY, Configuration.HARDKEYBOARDHIDDEN_NO)))
        assertFalse(HardwareKeyboardWatch.isShown(config(Configuration.KEYBOARD_QWERTY, Configuration.HARDKEYBOARDHIDDEN_YES)))
        assertFalse(HardwareKeyboardWatch.isShown(config(Configuration.KEYBOARD_NOKEYS, Configuration.HARDKEYBOARDHIDDEN_NO)))
        assertFalse(HardwareKeyboardWatch.isShown(config(Configuration.KEYBOARD_12KEY, Configuration.HARDKEYBOARDHIDDEN_NO)))
        assertFalse(HardwareKeyboardWatch.isShown(null))
    }

    @Test
    fun startEmitsCurrentStateAndConfigurationChangesTrackConnectAndDisconnect() {
        app.resources.configuration.keyboard = Configuration.KEYBOARD_NOKEYS
        app.resources.configuration.hardKeyboardHidden = Configuration.HARDKEYBOARDHIDDEN_YES
        val sent = ArrayList<Map<String, Boolean>>()
        val watch = HardwareKeyboardWatch({ app }) { sent += it }

        watch.start()
        assertEquals(listOf(mapOf("shown" to false)), sent)

        app.onConfigurationChanged(config(Configuration.KEYBOARD_QWERTY, Configuration.HARDKEYBOARDHIDDEN_NO))
        app.onConfigurationChanged(config(Configuration.KEYBOARD_QWERTY, Configuration.HARDKEYBOARDHIDDEN_YES))
        app.onConfigurationChanged(config(Configuration.KEYBOARD_QWERTY, Configuration.HARDKEYBOARDHIDDEN_NO))
        assertEquals(
            listOf(
                mapOf("shown" to false),
                mapOf("shown" to true),
                mapOf("shown" to false),
                mapOf("shown" to true),
            ),
            sent,
        )

        watch.destroy()
    }

    @Test
    fun restartingReplacesThePreviousCallbackSoChangesEmitOnce() {
        app.resources.configuration.keyboard = Configuration.KEYBOARD_NOKEYS
        app.resources.configuration.hardKeyboardHidden = Configuration.HARDKEYBOARDHIDDEN_YES
        val sent = ArrayList<Map<String, Boolean>>()
        val watch = HardwareKeyboardWatch({ app }) { sent += it }

        watch.start()
        watch.start()
        sent.clear()

        app.onConfigurationChanged(config(Configuration.KEYBOARD_QWERTY, Configuration.HARDKEYBOARDHIDDEN_NO))
        assertEquals(listOf(mapOf("shown" to true)), sent)

        watch.destroy()
    }

    @Test
    fun stopUnregistersUntilStartedAgainAndDestroyBlocksFurtherWatches() {
        app.resources.configuration.keyboard = Configuration.KEYBOARD_NOKEYS
        app.resources.configuration.hardKeyboardHidden = Configuration.HARDKEYBOARDHIDDEN_YES
        val sent = ArrayList<Map<String, Boolean>>()
        val watch = HardwareKeyboardWatch({ app }) { sent += it }

        watch.start()
        watch.stop()
        sent.clear()

        app.onConfigurationChanged(config(Configuration.KEYBOARD_QWERTY, Configuration.HARDKEYBOARDHIDDEN_NO))
        assertEquals(emptyList<Map<String, Boolean>>(), sent)

        app.resources.configuration.keyboard = Configuration.KEYBOARD_QWERTY
        app.resources.configuration.hardKeyboardHidden = Configuration.HARDKEYBOARDHIDDEN_NO
        watch.start()
        assertEquals(listOf(mapOf("shown" to true)), sent)

        watch.destroy()
        sent.clear()
        app.onConfigurationChanged(config(Configuration.KEYBOARD_NOKEYS, Configuration.HARDKEYBOARDHIDDEN_YES))
        watch.start()
        app.onConfigurationChanged(config(Configuration.KEYBOARD_QWERTY, Configuration.HARDKEYBOARDHIDDEN_NO))
        assertEquals(emptyList<Map<String, Boolean>>(), sent)
    }

    @Test
    fun aStaleCallbackReferenceCannotEmitAfterStopAndNullContextOrThrowingEmitterNeverCrashes() {
        var captured: ComponentCallbacks? = null
        val trackingContext = object : ContextWrapper(app) {
            override fun registerComponentCallbacks(callback: ComponentCallbacks?) {
                captured = callback
                super.registerComponentCallbacks(callback)
            }
        }
        val sent = ArrayList<Map<String, Boolean>>()
        val watch = HardwareKeyboardWatch({ trackingContext }) { sent += it }

        watch.start()
        watch.stop()
        sent.clear()
        captured!!.onConfigurationChanged(config(Configuration.KEYBOARD_QWERTY, Configuration.HARDKEYBOARDHIDDEN_NO))
        assertEquals(emptyList<Map<String, Boolean>>(), sent)

        val missingContextWatch = HardwareKeyboardWatch({ null }) { sent += it }
        missingContextWatch.start()
        missingContextWatch.stop()
        missingContextWatch.destroy()
        assertEquals(emptyList<Map<String, Boolean>>(), sent)

        val throwingWatch = HardwareKeyboardWatch({ app }) { error("runtime closed") }
        throwingWatch.start()
        app.onConfigurationChanged(config(Configuration.KEYBOARD_QWERTY, Configuration.HARDKEYBOARDHIDDEN_NO))
        throwingWatch.destroy()
    }

    @Test
    fun systemModuleDeclaresHardwareKeyboardEventAndReader() {
        val definition = SystemModule().definition()
        val events = definition.eventsDefinition?.names?.toSet().orEmpty()
        assertTrue(HARDWARE_KEYBOARD_CHANGE in events)
        assertTrue("hardwareKeyboardShown" in definition.syncFunctions)
    }
}
