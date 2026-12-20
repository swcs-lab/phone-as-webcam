package id.web.studyworkchillsleep.phoneaswebcam

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class OrientationTrackerTest {

    private val g = 9.81f

    @Test
    fun gravityMapsAllFourPhysicalQuadrants() {
        assertEquals(0f, OrientationMath.gravityAngleDegrees(0f, g, 0f)!!, 0.01f)
        // Device rotated 90 deg counter-clockwise (top edge to the left).
        assertEquals(90f, OrientationMath.gravityAngleDegrees(g, 0f, 0f)!!, 0.01f)
        assertEquals(180f, OrientationMath.gravityAngleDegrees(0f, -g, 0f)!!, 0.01f)
        // Device rotated 90 deg clockwise (top edge to the right).
        assertEquals(270f, OrientationMath.gravityAngleDegrees(-g, 0f, 0f)!!, 0.01f)
    }

    @Test
    fun gravityAngleIsRelativeToNaturalOrientationAxes() {
        // On a landscape-natural tablet the sensor axes are still natural axes:
        // held upright in natural orientation the vector is (0, +g, 0) -> 0.
        assertEquals(0, OrientationMath.quantizeDegrees(OrientationMath.gravityAngleDegrees(0f, g, 0f)!!))
        // Rotated 90 deg away from its landscape-natural pose -> 90.
        assertEquals(90, OrientationMath.quantizeDegrees(OrientationMath.gravityAngleDegrees(g, 0f, 0f)!!))
    }

    @Test
    fun gravityReturnsNullWhenNearlyFlatOrInvalid() {
        // Flat on a desk, screen up/down.
        assertNull(OrientationMath.gravityAngleDegrees(0f, 0f, g))
        assertNull(OrientationMath.gravityAngleDegrees(0f, 0f, -g))
        // 30 deg from horizontal is still "nearly flat".
        assertNull(OrientationMath.gravityAngleDegrees(0f, g * 0.5f, g * 0.866f))
        // 60 deg from horizontal is a usable upright-ish reading.
        assertNotNull(OrientationMath.gravityAngleDegrees(0f, g * 0.866f, g * 0.5f))
        // Threshold edge: |z|/g = 0.70 usable vs 0.75 flat.
        assertNotNull(OrientationMath.gravityAngleDegrees(0f, g * 0.714f, g * 0.70f))
        assertNull(OrientationMath.gravityAngleDegrees(0f, g * 0.661f, g * 0.75f))
        // Invalid values.
        assertNull(OrientationMath.gravityAngleDegrees(0f, 0f, 0f))
        assertNull(OrientationMath.gravityAngleDegrees(Float.NaN, g, 0f))
        assertNull(OrientationMath.gravityAngleDegrees(g, Float.POSITIVE_INFINITY, 0f))
        assertNull(OrientationMath.gravityAngleDegrees(g, Float.NEGATIVE_INFINITY, 0f))
    }

    @Test
    fun shortestAngleDeltaWrapsAcrossZero() {
        assertEquals(0f, OrientationMath.shortestAngleDelta(0f, 0f), 0.01f)
        assertEquals(-50f, OrientationMath.shortestAngleDelta(0f, 310f), 0.01f)
        assertEquals(100f, OrientationMath.shortestAngleDelta(270f, 10f), 0.01f)
        assertEquals(180f, OrientationMath.shortestAngleDelta(0f, 180f), 0.01f)
        assertEquals(180f, OrientationMath.shortestAngleDelta(180f, 0f), 0.01f)
        assertEquals(10f, OrientationMath.shortestAngleDelta(350f, 0f), 0.01f)
    }

    @Test
    fun quantizationRespectsQuadrantBoundaries() {
        assertEquals(0, OrientationMath.quantizeDegrees(0f))
        assertEquals(0, OrientationMath.quantizeDegrees(44.9f))
        assertEquals(90, OrientationMath.quantizeDegrees(45f))
        assertEquals(90, OrientationMath.quantizeDegrees(134.9f))
        assertEquals(180, OrientationMath.quantizeDegrees(135f))
        assertEquals(180, OrientationMath.quantizeDegrees(224.9f))
        assertEquals(270, OrientationMath.quantizeDegrees(225f))
        assertEquals(270, OrientationMath.quantizeDegrees(314.9f))
        assertEquals(0, OrientationMath.quantizeDegrees(315f))
        assertEquals(0, OrientationMath.quantizeDegrees(359.9f))
        // Wrapping and negative values normalize into 0..360.
        assertEquals(0, OrientationMath.quantizeDegrees(-10f))
        assertEquals(270, OrientationMath.quantizeDegrees(-90f))
        assertEquals(90, OrientationMath.quantizeDegrees(460f))
    }

    @Test
    fun naturalOrientationOffsetIsApplied() {
        // If the input angle is referenced elsewhere, subtract natural offset.
        assertEquals(0, OrientationMath.displayRotationDegrees(90f, naturalOrientationDegrees = 90))
        assertEquals(90, OrientationMath.displayRotationDegrees(180f, naturalOrientationDegrees = 90))
        assertEquals(90, OrientationMath.displayRotationDegrees(0f, naturalOrientationDegrees = 270))
        assertEquals(270, OrientationMath.displayRotationDegrees(270f, naturalOrientationDegrees = 0))
    }

    @Test
    fun frontAndBackCamerasShareRotationDomain() {
        val angles = listOf(0f, 30f, 45f, 60f, 90f, 135f, 180f, 225f, 270f, 315f, 359f)
        for (angle in angles) {
            val back = OrientationMath.displayRotationDegrees(angle, 0, CameraFacing.BACK)
            val front = OrientationMath.displayRotationDegrees(angle, 0, CameraFacing.FRONT)
            assertEquals("angle=$angle", back, front)
        }
        assertEquals(90, OrientationMath.displayRotationDegrees(100f, 0, CameraFacing.FRONT))
        assertEquals(270, OrientationMath.displayRotationDegrees(260f, 0, CameraFacing.FRONT))
    }

    @Test
    fun glExtraRotationMatchesExistingDisplayMapping() {
        assertEquals(0, OrientationMath.extraGlRotationDegrees(0))
        assertEquals(270, OrientationMath.extraGlRotationDegrees(90))
        assertEquals(180, OrientationMath.extraGlRotationDegrees(180))
        assertEquals(90, OrientationMath.extraGlRotationDegrees(270))
        // Non-canonical inputs are normalized to the quadrant domain.
        assertEquals(270, OrientationMath.extraGlRotationDegrees(-270))
    }

    @Test
    fun initialOrientationRequiresDwell() {
        val tracker = OrientationTracker()
        assertNull(tracker.onGravity(0f, g, 0f, 1000L))
        assertFalse(tracker.hasStableOrientation)
        assertNull(tracker.onGravity(0f, g, 0f, 1250L))
        assertFalse(tracker.hasStableOrientation)
        val commit = tracker.onGravity(0f, g, 0f, 1400L)
        assertNotNull(commit)
        assertEquals(null, commit!!.previousDegrees)
        assertEquals(0, commit.rotationDegrees)
        assertEquals(OrientationMath.SOURCE_SENSOR, commit.source)
        assertEquals(0f, commit.settledAngleDegrees, 0.01f)
        assertTrue(tracker.hasStableOrientation)
        assertEquals(0, tracker.rotationDegrees)
        // No repeat commit while stable.
        assertNull(tracker.onGravity(0f, g, 0f, 2000L))
        assertNull(tracker.onGravity(5f, g, 0f, 2500L))
    }

    @Test
    fun flatReadingHoldsLastStableOrientation() {
        val tracker = OrientationTracker()
        tracker.onAngle(0f, 0L)
        val initial = tracker.onAngle(0f, 400L)
        assertNotNull(initial)
        // Device lies flat for a long time: no commit, stable orientation held.
        assertNull(tracker.onGravity(0f, 0f, g, 500L))
        assertNull(tracker.onGravity(0f, 0f, -g, 5000L))
        assertEquals(0, tracker.rotationDegrees)
        // Still held even after rising from flat in another quadrant until dwell.
        assertNull(tracker.onGravity(g, 0f, 0f, 6000L))
        assertEquals(0, tracker.rotationDegrees)
        val commit = tracker.onGravity(g, 0f, 0f, 6400L)
        assertNotNull(commit)
        assertEquals(0, commit!!.previousDegrees)
        assertEquals(90, commit.rotationDegrees)
    }

    @Test
    fun hysteresisBlocksNoiseNearBoundary() {
        val tracker = OrientationTracker(hysteresisDegrees = 12f, dwellMs = 400L)
        tracker.onAngle(0f, 0L)
        tracker.onAngle(0f, 400L)
        // 50 deg is past 45 but inside the 45+12 deg deadband.
        assertNull(tracker.onAngle(50f, 500L))
        assertNull(tracker.onAngle(50f, 1000L))
        assertNull(tracker.onAngle(52f, 2000L))
        assertEquals(0, tracker.rotationDegrees)
        // Beyond 57 deg: pending starts, commit after dwell.
        assertNull(tracker.onAngle(60f, 3000L))
        assertEquals(0, tracker.rotationDegrees)
        assertNull(tracker.onAngle(62f, 3300L))
        val commit = tracker.onAngle(62f, 3400L)
        assertNotNull(commit)
        assertEquals(0, commit!!.previousDegrees)
        assertEquals(90, commit.rotationDegrees)
        assertEquals(62f, commit.settledAngleDegrees, 0.01f)
        assertEquals(90, tracker.rotationDegrees)
    }

    @Test
    fun hysteresisBoundaryExactAndWraparound() {
        val tracker = OrientationTracker(hysteresisDegrees = 12f, dwellMs = 400L)
        tracker.onAngle(0f, 0L)
        tracker.onAngle(0f, 400L)
        // 56.9 deg is still inside the deadband; 57.0 is the exact edge and starts dwell.
        assertNull(tracker.onAngle(56.9f, 500L))
        assertNull(tracker.onAngle(56.9f, 1000L))
        assertEquals(0, tracker.rotationDegrees)
        assertNull(tracker.onAngle(57.0f, 1100L))
        val commit = tracker.onAngle(57.0f, 1500L)
        assertNotNull(commit)
        assertEquals(90, commit!!.rotationDegrees)

        // Wraparound 0 -> 270 direction: 304 is 56 deg away (blocked), 300 is 60 deg (allowed).
        val wrap = OrientationTracker(hysteresisDegrees = 12f, dwellMs = 400L)
        wrap.onAngle(0f, 0L)
        wrap.onAngle(0f, 400L)
        assertNull(wrap.onAngle(304f, 500L))
        assertNull(wrap.onAngle(304f, 1000L))
        assertEquals(0, wrap.rotationDegrees)
        assertNull(wrap.onAngle(300f, 1100L))
        val wrapCommit = wrap.onAngle(300f, 1500L)
        assertNotNull(wrapCommit)
        assertEquals(0, wrapCommit!!.previousDegrees)
        assertEquals(270, wrapCommit.rotationDegrees)
    }

    @Test
    fun flatNanAndDeadbandResetPendingDwell() {
        val tracker = OrientationTracker(hysteresisDegrees = 12f, dwellMs = 400L)
        tracker.onAngle(0f, 0L)
        tracker.onAngle(0f, 400L)
        // Flat reading cancels pending 90 deg.
        assertNull(tracker.onAngle(90f, 500L))
        assertNull(tracker.onGravity(0f, 0f, g, 700L))
        assertNull(tracker.onAngle(90f, 800L))
        assertNull(tracker.onAngle(90f, 1199L))
        val commit = tracker.onAngle(90f, 1200L)
        assertNotNull(commit)
        assertEquals(90, commit!!.rotationDegrees)

        // NaN reading also cancels pending.
        assertNull(tracker.onAngle(180f, 2000L))
        assertNull(tracker.onAngle(Float.NaN, 2100L))
        assertNull(tracker.onAngle(180f, 2200L))
        assertNull(tracker.onAngle(180f, 2599L))
        assertEquals(90, tracker.rotationDegrees)
        val second = tracker.onAngle(180f, 2600L)
        assertNotNull(second)
        assertEquals(180, second!!.rotationDegrees)

        // Dipping back into the 90/180 deadband (130 deg is 50 from 180) cancels pending.
        assertNull(tracker.onAngle(60f, 3000L))
        assertNull(tracker.onAngle(130f, 3200L))
        assertNull(tracker.onAngle(60f, 3300L))
        assertNull(tracker.onAngle(60f, 3699L))
        assertEquals(180, tracker.rotationDegrees)
        val third = tracker.onAngle(60f, 3700L)
        assertNotNull(third)
        assertEquals(90, third!!.rotationDegrees)
    }

    @Test
    fun flappingAcrossBoundaryDoesNotCommitRepeatedly() {
        val tracker = OrientationTracker(hysteresisDegrees = 12f, dwellMs = 400L)
        tracker.onAngle(0f, 0L)
        tracker.onAngle(0f, 400L)
        var now = 500L
        // Alternating readings each held < dwell; 50 is in the deadband, 60 is
        // a valid candidate but never remains pending for 400 ms.
        repeat(20) {
            assertNull(tracker.onAngle(60f, now))
            now += 200
            assertNull(tracker.onAngle(50f, now))
            now += 200
        }
        assertEquals(0, tracker.rotationDegrees)
        // One sustained settle commits once, then stays quiet.
        var commit: OrientationCommit? = null
        repeat(10) {
            val c = tracker.onAngle(60f, now)
            if (c != null) {
                assertNull("must commit at most once", commit)
                commit = c
            }
            now += 100
        }
        assertNotNull(commit)
        assertEquals(90, commit!!.rotationDegrees)
        assertEquals(90, tracker.rotationDegrees)
    }

    @Test
    fun dwellResetsWhenCandidateChanges() {
        val tracker = OrientationTracker(dwellMs = 400L)
        tracker.onAngle(0f, 0L)
        tracker.onAngle(0f, 400L)
        assertNull(tracker.onAngle(60f, 1000L))
        // Candidate flips to 180: pending 90 is cancelled and timer restarts.
        assertNull(tracker.onAngle(180f, 1300L))
        assertNull(tracker.onAngle(180f, 1699L))
        val commit = tracker.onAngle(180f, 1700L)
        assertNotNull(commit)
        assertEquals(0, commit!!.previousDegrees)
        assertEquals(180, commit.rotationDegrees)
    }

    @Test
    fun oneEightyDegreeTurnRequiresSameDwell() {
        val tracker = OrientationTracker(dwellMs = 400L)
        tracker.onAngle(0f, 0L)
        tracker.onAngle(0f, 400L)
        assertNull(tracker.onAngle(180f, 1000L))
        assertNull(tracker.onAngle(180f, 1399L))
        val commit = tracker.onAngle(180f, 1400L)
        assertNotNull(commit)
        assertEquals(0, commit!!.previousDegrees)
        assertEquals(180, commit.rotationDegrees)
        // Turning back also requires dwell.
        assertNull(tracker.onAngle(0f, 2000L))
        assertNull(tracker.onAngle(0f, 2399L))
        val back = tracker.onAngle(0f, 2400L)
        assertNotNull(back)
        assertEquals(180, back!!.previousDegrees)
        assertEquals(0, back.rotationDegrees)
    }

    @Test
    fun resetClearsStableOrientation() {
        val tracker = OrientationTracker(dwellMs = 400L)
        tracker.onAngle(90f, 0L)
        assertNotNull(tracker.onAngle(90f, 400L))
        assertTrue(tracker.hasStableOrientation)
        tracker.reset()
        assertFalse(tracker.hasStableOrientation)
        assertNull(tracker.rotationDegrees)
        assertNull(tracker.onGravity(0f, g, 0f, 500L))
        val commit = tracker.onGravity(0f, g, 0f, 900L)
        assertNotNull(commit)
        assertEquals(null, commit!!.previousDegrees)
        assertEquals(0, commit.rotationDegrees)
    }

    @Test
    fun trackerHonorsNaturalOrientationAndFacing() {
        val back = OrientationTracker(dwellMs = 400L, naturalOrientationDegrees = 90, facing = CameraFacing.BACK)
        assertNull(back.onAngle(90f, 0L))
        val backCommit = back.onAngle(90f, 400L)
        assertNotNull(backCommit)
        assertEquals(0, backCommit!!.rotationDegrees)

        val front = OrientationTracker(dwellMs = 400L, naturalOrientationDegrees = 90, facing = CameraFacing.FRONT)
        assertNull(front.onAngle(90f, 0L))
        val frontCommit = front.onAngle(90f, 400L)
        assertNotNull(frontCommit)
        assertEquals(backCommit.rotationDegrees, frontCommit!!.rotationDegrees)
    }
}
