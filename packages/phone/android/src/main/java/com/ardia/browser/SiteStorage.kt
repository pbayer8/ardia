package com.ardia.browser

import android.annotation.SuppressLint
import android.webkit.WebStorage
import androidx.webkit.WebStorageCompat
import androidx.webkit.WebViewFeature
import kotlin.coroutines.resume
import kotlinx.coroutines.suspendCancellableCoroutine

internal object SiteStorage {
    val confirmsDeletion: Boolean
        get() = WebViewFeature.isFeatureSupported(WebViewFeature.DELETE_BROWSING_DATA)

    @SuppressLint("RequiresFeature")
    suspend fun delete(withCache: Boolean) {
        val storage = WebStorage.getInstance()
        if (!withCache || !confirmsDeletion) {
            storage.deleteAllData()
            return
        }
        suspendCancellableCoroutine { continuation ->
            WebStorageCompat.deleteBrowsingData(storage) { continuation.resume(Unit) }
        }
    }
}
