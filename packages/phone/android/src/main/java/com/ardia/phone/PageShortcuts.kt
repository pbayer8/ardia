package com.ardia.phone

import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.RectF
import android.net.Uri
import android.webkit.WebView
import androidx.core.content.pm.ShortcutInfoCompat
import androidx.core.content.pm.ShortcutManagerCompat
import androidx.core.graphics.drawable.IconCompat
import com.ardia.appmodel.SystemLink
import com.ardia.browser.BrowserUrl
import com.ardia.browser.Page
import com.ardia.design.FaviconPixels
import com.ardia.design.FaviconTone
import com.ardia.design.HttpFaviconFetcher
import java.util.UUID
import kotlin.coroutines.resume
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONArray

internal object PageShortcuts {
    const val LABEL_LIMIT = 80
    private const val ADAPTIVE_SIDE = 216
    private const val GLYPH_SIDE = 96
    private const val SHARP_GLYPH_SIDE = 48
    private const val FETCH_DEADLINE_MILLIS = 2_000L
    private const val DOCUMENT_DEADLINE_MILLIS = 2_000L
    private const val READ_TITLE = "(function (title) { var kept = ''; if (typeof title === 'string') for (var at = 0; at < title.length && at < 512; at++) kept += title[at]; return kept; })(document.title)"
    private const val LONGEST_ANSWER = 4_096
    private const val LIGHT_GLYPH_BACKDROP = 0xFF202124.toInt()
    private val fetcher = HttpFaviconFetcher(timeoutMillis = FETCH_DEADLINE_MILLIS)
    private val fetches = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    fun label(title: String, address: String): String {
        val words = StringBuilder()
        title.codePoints().forEach { point ->
            val blank = Character.isWhitespace(point) || Character.isSpaceChar(point) || Character.isISOControl(point) ||
                Character.getType(point).let { it == Character.FORMAT.toInt() || it == Character.SURROGATE.toInt() || it == Character.UNASSIGNED.toInt() || it == Character.PRIVATE_USE.toInt() }
            if (!blank) words.appendCodePoint(point) else if (words.isNotEmpty() && words.last() != ' ') words.append(' ')
        }
        val oneLine = words.toString().trim()
        val shown = oneLine.ifEmpty { BrowserUrl.rawHost(address) ?: address }
        if (shown.codePointCount(0, shown.length) <= LABEL_LIMIT) return shown
        return shown.substring(0, shown.offsetByCodePoints(0, LABEL_LIMIT - 1)).trimEnd() + "…"
    }

    fun destination(address: String, documentAddress: String?): String? {
        if (!BrowserUrl.isWeb(address) || documentAddress == null || address.any { it !in '!'..'~' }) return null
        val host = BrowserUrl.rawHost(address) ?: return null
        return address.takeIf { host == BrowserUrl.rawHost(documentAddress) }
    }

    fun shortcut(context: Context, address: String, documentTitle: String, documentAddress: String?, icon: IconCompat): ShortcutInfoCompat? {
        val target = destination(address, documentAddress) ?: return null
        val shown = label(documentTitle, target)
        return ShortcutInfoCompat.Builder(context, "page-${UUID.randomUUID()}")
            .setShortLabel(shown)
            .setLongLabel(shown)
            .setIcon(icon)
            .setIntent(
                Intent(Intent.ACTION_VIEW, Uri.parse(SystemLink.Open(target).uri))
                    .setPackage(context.packageName)
                    .putExtra(PhoneSystemLinks.SOURCE_EXTRA, "shortcut"),
            )
            .build()
    }

    suspend fun pin(context: Context, page: Page, address: String): Boolean {
        if (page.isPrivate || !ShortcutManagerCompat.isRequestPinShortcutSupported(context)) return false
        val (title, documentAddress) = withContext(Dispatchers.Main) {
            val web = PageDrawnWatch.webViewIn(page.view.value) ?: return@withContext null
            val shown = web.url ?: return@withContext null
            val title = withTimeoutOrNull(DOCUMENT_DEADLINE_MILLIS) { documentTitle(web) }
            if (PageDrawnWatch.webViewIn(page.view.value) !== web || web.url != shown) return@withContext null
            title.orEmpty() to shown
        } ?: return false
        if (destination(address, documentAddress) == null) return false
        val state = page.state.value
        val glyph = state.favicon?.takeIf { it.width >= SHARP_GLYPH_SIDE } ?: state.faviconUrl?.let { fetched(it) } ?: state.favicon
        val icon = glyph?.let(::adaptive) ?: IconCompat.createWithResource(context, context.applicationInfo.icon)
        val shortcut = shortcut(context, address, title, documentAddress, icon) ?: return false
        return runCatching { ShortcutManagerCompat.requestPinShortcut(context, shortcut, null) }.getOrDefault(false)
    }

    private suspend fun documentTitle(web: WebView): String? = suspendCancellableCoroutine { continuation ->
        web.evaluateJavascript(READ_TITLE) { answer ->
            if (!continuation.isActive) return@evaluateJavascript
            continuation.resume(titleFrom(answer))
        }
    }

    fun titleFrom(answer: String?): String? {
        if (answer == null || answer.length > LONGEST_ANSWER || !answer.startsWith("\"")) return null
        return runCatching { JSONArray("[$answer]").getString(0) }.getOrNull()
    }

    private suspend fun fetched(iconUrl: String): Bitmap? {
        if (!BrowserUrl.isWeb(iconUrl)) return null
        val fetch = fetches.async { fetcher.fetch(iconUrl)?.let { FaviconPixels.decode(it, GLYPH_SIDE) } }
        return withTimeoutOrNull(FETCH_DEADLINE_MILLIS) { fetch.await() }
    }

    private fun adaptive(glyph: Bitmap): IconCompat? {
        val tone = FaviconTone.measure(glyph)
        if (tone == FaviconTone.Blank) return null
        val tile = Bitmap.createBitmap(ADAPTIVE_SIDE, ADAPTIVE_SIDE, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(tile)
        canvas.drawColor(if (tone == FaviconTone.LightOnClear) LIGHT_GLYPH_BACKDROP else Color.WHITE)
        val scale = GLYPH_SIDE.toFloat() / maxOf(glyph.width, glyph.height)
        val width = glyph.width * scale
        val height = glyph.height * scale
        val left = (ADAPTIVE_SIDE - width) / 2
        val top = (ADAPTIVE_SIDE - height) / 2
        canvas.drawBitmap(glyph, null, RectF(left, top, left + width, top + height), Paint(Paint.FILTER_BITMAP_FLAG))
        return IconCompat.createWithAdaptiveBitmap(tile)
    }
}
