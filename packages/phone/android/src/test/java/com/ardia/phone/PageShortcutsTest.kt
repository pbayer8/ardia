package com.ardia.phone

import android.graphics.Bitmap
import androidx.core.content.pm.ShortcutInfoCompat
import androidx.core.graphics.drawable.IconCompat
import com.ardia.browser.BrowserUrl
import com.ardia.browser.SharedHostileInputs
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.json.JSONObject
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class PageShortcutsTest {
    private val page = "https://shop.example/item?id=7"
    private val context = RuntimeEnvironment.getApplication()
    private val icon = IconCompat.createWithBitmap(Bitmap.createBitmap(8, 8, Bitmap.Config.ARGB_8888))

    private fun build(address: String, title: String, documentAddress: String? = page): ShortcutInfoCompat? =
        PageShortcuts.shortcut(context, address, title, documentAddress, icon)

    private fun assertCleanAtTheSink(id: String, shortcut: ShortcutInfoCompat, address: String) {
        for (label in listOf(shortcut.shortLabel.toString(), shortcut.longLabel.toString())) {
            assertFalse("$id $label", label.codePoints().anyMatch { Character.isISOControl(it) || Character.getType(it) == Character.FORMAT.toInt() || Character.getType(it) == Character.LINE_SEPARATOR.toInt() || Character.getType(it) == Character.PARAGRAPH_SEPARATOR.toInt() })
            assertFalse("$id $label", SharedHostileInputs.hasLoneSurrogate(label))
            assertEquals("$id $label", label.trim(), label)
            assertTrue("$id $label", label.isNotEmpty() && label.codePointCount(0, label.length) <= PageShortcuts.LABEL_LIMIT)
        }
        val opened = PhoneSystemLinks.link(shortcut.intent)
        assertEquals(id, mapOf("kind" to "open", "url" to address, "source" to "shortcut"), opened)
        assertEquals(id, context.packageName, shortcut.intent.`package`)
        assertEquals(id, "shop.example", BrowserUrl.rawHost(address))
        assertTrue(id, BrowserUrl.isWeb(address))
    }

    @Test
    fun everySharedHostileStringReachesTheLauncherCleanOrNotAtAll() {
        val strings = SharedHostileInputs.strings()
        assertTrue("the shared list loaded", strings.size > 50)
        for ((id, value) in strings) {
            assertCleanAtTheSink("title/$id", build(page, "Shop$value$value Item$value")!!, page)
            assertCleanAtTheSink("bare title/$id", build(page, value)!!, page)
            assertCleanAtTheSink("read title/$id", build(page, PageShortcuts.titleFrom(JSONObject.quote(value)).orEmpty())!!, page)
            val inPath = "https://shop.example/$value"
            build(inPath, "Shop")?.let { assertCleanAtTheSink("path/$id", it, inPath) }
            val inHost = "https://$value/"
            build(inHost, "Shop")?.let { assertCleanAtTheSink("host/$id", it, inHost) }
            val inScheme = "$value://shop.example/"
            build(inScheme, "Shop")?.let { assertCleanAtTheSink("scheme/$id", it, inScheme) }
        }
    }

    @Test
    fun aShortcutOpensOnlyAWebAddressOnTheDocumentsOwnHost() {
        assertCleanAtTheSink("same host", build(page, "Shop", "https://shop.example/other")!!, page)
        assertEquals("shop.example", build(page, "")!!.shortLabel.toString())
        assertNull(build("https:///", "Shop"))
        assertNull(build("https://other.example/", "Shop"))
        assertNull(build("javascript:alert(1)", "Shop"))
        assertNull(build("ardia://open?url=https://shop.example/", "Shop"))
        assertNull(build(page, "Shop", null))
        assertEquals("Shop", PageShortcuts.titleFrom("\"Shop\""))
        assertNull(PageShortcuts.titleFrom("null"))
        assertNull(PageShortcuts.titleFrom("{\"title\":\"Shop\"}"))
        assertNull(PageShortcuts.titleFrom("\"" + "x".repeat(5_000) + "\""))
    }
}
