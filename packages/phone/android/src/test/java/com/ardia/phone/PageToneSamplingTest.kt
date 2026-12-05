package com.ardia.phone

import com.ardia.browser.PageTone
import kotlinx.coroutines.delay
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class PageToneSamplingTest {
    private val blue = PageTone(top = 0xFF1010D0.toInt(), bottom = 0xFF1010D0.toInt())

    @Test
    fun withinBudgetReturnsIncompleteOnEarlyUnsettledExit() = runTest {
        var discards = 0
        val applied = ArrayList<PageTone?>()
        val outcome = PageToneSampling.withinBudget(
            budgetMillis = 3_500L,
            settleMillis = 250L,
            isPaused = { false },
            isCurrent = { true },
            awaitSettled = {
                delay(3_000L)
                false
            },
            capture = {
                delay(10L)
                PageToneSampling.Attempt(tone = null)
            },
            discard = { discards += 1 },
            apply = { applied += it },
        )
        assertEquals(ToneSampleOutcome.Incomplete, outcome)
        assertEquals(1, discards)
        assertTrue(applied.isEmpty())
    }

    @Test
    fun anUnsettledSecondAttemptBeforeBudgetTriggersTouchReleaseRecovery() = runTest {
        var captures = 0
        var settleWaits = 0
        var touchWaits = 0
        var discards = 0
        val applied = ArrayList<PageTone?>()
        val outcome = PageToneSampling.run(
            budgetMillis = 3_500L,
            settleMillis = 250L,
            isPaused = { false },
            isCurrent = { true },
            awaitSettled = {
                settleWaits += 1
                delay(3_000L)
                false
            },
            capture = {
                captures += 1
                delay(10L)
                if (captures == 1) PageToneSampling.Attempt(tone = null) else PageToneSampling.Attempt(tone = blue)
            },
            awaitRetryAfterTouch = {
                touchWaits += 1
                delay(500L)
                true
            },
            discard = { discards += 1 },
            apply = { applied += it },
        )
        assertEquals(ToneSampleOutcome.Sampled, outcome)
        assertEquals(1, settleWaits)
        assertEquals(1, touchWaits)
        assertEquals(2, captures)
        assertTrue(discards >= 1)
        assertEquals(listOf<PageTone?>(blue), applied)
    }

    @Test
    fun invalidatedStaleCapturesDoNotCountAsCompletedOrOpenTheGate() = runTest {
        var captures = 0
        var touchWaits = 0
        val applied = ArrayList<PageTone?>()
        val outcome = PageToneSampling.run(
            budgetMillis = 3_500L,
            settleMillis = 250L,
            isPaused = { false },
            isCurrent = { true },
            awaitSettled = { true },
            capture = {
                captures += 1
                PageToneSampling.Attempt(tone = blue, stale = true)
            },
            awaitRetryAfterTouch = {
                touchWaits += 1
                false
            },
            discard = {},
            apply = { applied += it },
        )
        assertEquals(ToneSampleOutcome.Incomplete, outcome)
        assertEquals(2, captures)
        assertEquals(1, touchWaits)
        assertTrue(applied.isEmpty())
    }

    @Test
    fun nullCapturesWhileTouchedRetryAfterReleaseBeforeOpeningTheGate() = runTest {
        var captures = 0
        var touchWaits = 0
        val applied = ArrayList<PageTone?>()
        val outcome = PageToneSampling.run(
            budgetMillis = 3_500L,
            settleMillis = 250L,
            isPaused = { false },
            isCurrent = { true },
            awaitSettled = { true },
            capture = {
                captures += 1
                if (captures <= 2) PageToneSampling.Attempt(tone = null) else PageToneSampling.Attempt(tone = blue)
            },
            awaitRetryAfterTouch = {
                touchWaits += 1
                true
            },
            discard = {},
            apply = { applied += it },
        )
        assertEquals(ToneSampleOutcome.Sampled, outcome)
        assertEquals(3, captures)
        assertEquals(1, touchWaits)
        assertEquals(listOf<PageTone?>(blue), applied)
    }

    @Test
    fun aSettledEmptyPageWithNoTouchOpensTheToneGateOnce() = runTest {
        var captures = 0
        var touchWaits = 0
        val applied = ArrayList<PageTone?>()
        val outcome = PageToneSampling.run(
            budgetMillis = 3_500L,
            settleMillis = 250L,
            isPaused = { false },
            isCurrent = { true },
            awaitSettled = { true },
            capture = {
                captures += 1
                PageToneSampling.Attempt(tone = null)
            },
            awaitRetryAfterTouch = {
                touchWaits += 1
                false
            },
            discard = {},
            apply = { applied += it },
        )
        assertEquals(ToneSampleOutcome.Empty, outcome)
        assertEquals(2, captures)
        assertEquals(1, touchWaits)
        assertEquals(listOf<PageTone?>(null), applied)
    }

    @Test
    fun pausingDuringCaptureStopsWithoutTouchRecovery() = runTest {
        var paused = false
        var touchWaits = 0
        var discards = 0
        val applied = ArrayList<PageTone?>()
        val outcome = PageToneSampling.run(
            budgetMillis = 3_500L,
            settleMillis = 250L,
            isPaused = { paused },
            isCurrent = { true },
            awaitSettled = { true },
            capture = {
                paused = true
                PageToneSampling.Attempt(tone = blue, paused = true)
            },
            awaitRetryAfterTouch = {
                touchWaits += 1
                true
            },
            discard = { discards += 1 },
            apply = { applied += it },
        )
        assertEquals(ToneSampleOutcome.Paused, outcome)
        assertEquals(0, touchWaits)
        assertEquals(1, discards)
        assertTrue(applied.isEmpty())
    }

    @Test
    fun aViewOrDocumentChangeBeforeRetrySkipsTouchRecovery() = runTest {
        var current = true
        var touchWaits = 0
        val applied = ArrayList<PageTone?>()
        val outcome = PageToneSampling.run(
            budgetMillis = 3_500L,
            settleMillis = 250L,
            isPaused = { false },
            isCurrent = { current },
            awaitSettled = {
                current = false
                false
            },
            capture = { PageToneSampling.Attempt(tone = null) },
            awaitRetryAfterTouch = {
                touchWaits += 1
                true
            },
            discard = {},
            apply = { applied += it },
        )
        assertEquals(ToneSampleOutcome.Incomplete, outcome)
        assertEquals(0, touchWaits)
        assertTrue(applied.isEmpty())
    }

    @Test
    fun outerBudgetTimeoutTriggersTouchReleaseRecovery() = runTest {
        var captures = 0
        var touchWaits = 0
        var discards = 0
        val applied = ArrayList<PageTone?>()
        val outcome = PageToneSampling.run(
            budgetMillis = 3_500L,
            settleMillis = 250L,
            isPaused = { false },
            isCurrent = { true },
            awaitSettled = { true },
            capture = {
                captures += 1
                if (captures == 1) {
                    delay(4_000L)
                    PageToneSampling.Attempt(tone = null)
                } else {
                    PageToneSampling.Attempt(tone = blue)
                }
            },
            awaitRetryAfterTouch = {
                touchWaits += 1
                true
            },
            discard = { discards += 1 },
            apply = { applied += it },
        )
        assertEquals(ToneSampleOutcome.Sampled, outcome)
        assertEquals(2, captures)
        assertEquals(1, touchWaits)
        assertEquals(1, discards)
        assertEquals(listOf<PageTone?>(blue), applied)
    }
}
