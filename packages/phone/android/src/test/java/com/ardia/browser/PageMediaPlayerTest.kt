package com.ardia.browser

import android.os.Looper
import androidx.media3.common.Player
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [31])
class PageMediaPlayerTest {
    private val checked = PageMediaSessionHub.checked
    private val players = ArrayList<PageMediaPlayer>()

    @After
    fun reset() {
        for (player in players) player.release()
        PageMediaSessionHub.checked = checked
        PageMediaSessionHub.publish(null, 15)
    }

    private fun item(playing: Boolean = false, eligible: Boolean = true) = PageMediaSessionItem(
        "page", false, playing, true, "Track", "", null, 120_000, 4_000, 1f, 0.0, 1.0, false, false,
        playback = 1, frame = "frame123", resumeUntil = if (eligible) 600_000 else null,
    )

    private fun player(): PageMediaPlayer {
        PageMediaSessionHub.publish(item(), 15)
        return PageMediaPlayer(Looper.getMainLooper()).also { players += it }
    }

    @Test
    fun aPendingPlayKeepsTheRealMedia3PlayerPausedUntilConfirmation() {
        val player = player()
        var completed: ((Boolean) -> Unit)? = null
        PageMediaSessionHub.checked = { _, name, done ->
            if (name == "systemPlay") completed = done
            true
        }
        assertTrue(player.isCommandAvailable(Player.COMMAND_PLAY_PAUSE))
        player.play()
        assertFalse(player.playWhenReady)
        assertFalse(player.isPlaying)
        PageMediaSessionHub.publish(item(eligible = false), 15)
        assertFalse(player.playWhenReady)
        PageMediaSessionHub.publish(item(playing = true, eligible = false), 15)
        completed!!(true)
        shadowOf(Looper.getMainLooper()).idle()
        assertTrue(player.playWhenReady)
        assertTrue(player.isPlaying)
    }

    @Test
    fun aRefusedPlayRemovesTheCommandAndReleaseFinishesThePendingOperation() {
        val player = player()
        var finish: ((Boolean) -> Unit)? = null
        val commands = ArrayList<String>()
        PageMediaSessionHub.checked = { _, name, done ->
            commands += name
            if (name == "systemPlay") finish = done
            if (name == "cancelSystem") finish?.invoke(false)
            true
        }
        player.play()
        PageMediaSessionHub.publish(item(eligible = false), 15)
        finish!!(false)
        shadowOf(Looper.getMainLooper()).idle()
        assertFalse(player.isCommandAvailable(Player.COMMAND_PLAY_PAUSE))
        assertFalse(player.playWhenReady)
        player.release()
        players.remove(player)
        assertEquals(listOf("systemPlay", "cancelSystem"), commands)
    }

    @Test
    fun commandsOnlyInvalidationReachesControllersAndStopCannotMintAPause() {
        val player = player()
        assertTrue(player.isCommandAvailable(Player.COMMAND_PLAY_PAUSE))
        var changed = false
        player.addListener(object : Player.Listener {
            override fun onAvailableCommandsChanged(availableCommands: Player.Commands) {
                changed = true
            }
        })
        PageMediaSessionHub.publish(item(eligible = false), 15)
        shadowOf(Looper.getMainLooper()).idle()
        assertTrue(changed)
        val commands = ArrayList<String>()
        PageMediaSessionHub.checked = { _, name, completed -> commands += name; completed(false); true }
        player.stop()
        assertEquals(listOf("cancelSystem"), commands)
        assertFalse(player.playWhenReady)
    }
}
