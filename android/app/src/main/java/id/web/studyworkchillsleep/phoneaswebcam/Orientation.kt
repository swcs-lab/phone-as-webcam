package id.web.studyworkchillsleep.phoneaswebcam

import kotlin.math.abs
import kotlin.math.atan2
import kotlin.math.hypot
import kotlin.math.sqrt

/** Camera facing for orientation-mapping tests/documentation. */
enum class CameraFacing { BACK, FRONT }

/**
 * Emitted when [OrientationTracker] commits a new stable orientation.
 * [settledAngleDegrees] is the relative physical angle (counter-clockwise
 * from natural orientation, 0..360) that triggered the commit.
 */
data class OrientationCommit(
    val previousDegrees: Int?,
    val rotationDegrees: Int,
    val settledAngleDegrees: Float,
    val source: String = OrientationMath.SOURCE_SENSOR
)

/**
 * Pure orientation math and stability logic (no Android framework types), unit
 * tested on the JVM.
 *
 * Sensor/gravity axes follow the device's natural orientation: when the device
 * is upright in its natural orientation the vector is (0, +g, 0), regardless of
 * whether natural orientation is portrait or landscape. The angle returned by
 * [gravityAngleDegrees] is therefore already relative to natural orientation.
 *
 * The resulting 0/90/180/270 value is in the same "display rotation" domain
 * that [VideoPipeline] already used: the GL pass rotates the natural-oriented
 * SurfaceTexture image by (360 - rotation) % 360 and cover-scales it.
 */
object OrientationMath {
    const val SOURCE_SENSOR = "sensor"
    const val SOURCE_FALLBACK = "fallback"

    /** |z| / |g| above this means the screen is nearly horizontal (flat). */
    const val FLAT_Z_RATIO = 0.72f

    fun normalizeDegrees(degrees: Float): Float {
        var d = degrees % 360f
        if (d < 0f) d += 360f
        return if (d >= 360f) 0f else d
    }

    /** Signed shortest delta in (-180, 180] from [fromDegrees] to [toDegrees]. */
    fun shortestAngleDelta(fromDegrees: Float, toDegrees: Float): Float {
        var d = (toDegrees - fromDegrees) % 360f
        if (d > 180f) d -= 360f
        if (d <= -180f) d += 360f
        return d
    }

    /** Nearest quadrant in 0/90/180/270 for a relative physical angle. */
    fun quantizeDegrees(angleDegrees: Float): Int {
        val q = (((normalizeDegrees(angleDegrees) + 45f) / 90f).toInt()) % 4
        return q * 90
    }

    fun normalizeQuadrant(degrees: Int): Int {
        val q = ((degrees % 360) + 360) % 360
        return (((q + 45) / 90) % 4) * 90
    }

    /**
     * Physical rotation angle from a gravity/accelerometer vector in degrees
     * counter-clockwise from natural orientation, or null when the reading is
     * invalid or the device is nearly flat (screen roughly horizontal).
     *
     * Accelerometer sign convention: at rest a device held upright in natural
     * orientation reports (0, +g, 0); rotating it 90 deg counter-clockwise
     * (top edge to the left) puts +g on the X axis, giving 90. That matches
     * Surface.ROTATION_90 for the same physical pose.
     */
    fun gravityAngleDegrees(x: Float, y: Float, z: Float): Float? {
        if (!x.isFinite() || !y.isFinite() || !z.isFinite()) return null
        val mag = sqrt(x.toDouble() * x + y.toDouble() * y + z.toDouble() * z).toFloat()
        if (!mag.isFinite() || mag < 1e-3f) return null
        if (abs(z) / mag > FLAT_Z_RATIO) return null
        if (hypot(x, y) < 1e-3f) return null
        val angle = Math.toDegrees(atan2(x.toDouble(), y.toDouble())).toFloat()
        return normalizeDegrees(angle)
    }

    /**
     * Map a physical angle to the 0/90/180/270 display-rotation domain.
     *
     * [naturalOrientationDegrees] is an optional offset if the input angle is
     * referenced to something other than natural orientation; gravity readings
     * are already natural-relative, so callers pass 0. [facing] does not alter
     * the result: Camera2's SurfaceTexture transform already carries the
     * sensor orientation and the front/back image transform, so both cameras
     * use the same physical display rotation (verified for all four quadrants).
     */
    fun displayRotationDegrees(
        angleDegrees: Float,
        naturalOrientationDegrees: Int = 0,
        facing: CameraFacing = CameraFacing.BACK
    ): Int {
        val relative = normalizeDegrees(
            angleDegrees - normalizeDegrees(naturalOrientationDegrees.toFloat())
        )
        return when (facing) {
            CameraFacing.BACK, CameraFacing.FRONT -> quantizeDegrees(relative)
        }
    }

    /** Rotation applied by the GL matrix, unchanged from the display fallback. */
    fun extraGlRotationDegrees(displayRotationDegrees: Int): Int =
        (360 - normalizeQuadrant(displayRotationDegrees)) % 360
}

/**
 * Quadrant stability filter: hysteresis plus dwell, plus flat/unknown hold.
 *
 * - Flat/invalid readings return null and reset any pending candidate, leaving
 *   the last stable orientation untouched.
 * - A new quadrant (including the opposite one) must remain selected beyond
 *   45 + [hysteresisDegrees] from the current stable center and for at least
 *   [dwellMs] before it is committed.
 * - The first stable orientation also requires [dwellMs], so noisy startup
 *   samples do not commit immediately; until then callers use display fallback.
 */
class OrientationTracker(
    val hysteresisDegrees: Float = 12f,
    val dwellMs: Long = 400L,
    val naturalOrientationDegrees: Int = 0,
    val facing: CameraFacing = CameraFacing.BACK
) {
    private var stableRotation: Int? = null
    private var pendingRotation: Int? = null
    private var pendingSinceMs: Long = 0L

    val rotationDegrees: Int? get() = stableRotation
    val hasStableOrientation: Boolean get() = stableRotation != null

    fun reset() {
        stableRotation = null
        pendingRotation = null
        pendingSinceMs = 0L
    }

    fun onGravity(x: Float, y: Float, z: Float, nowMs: Long): OrientationCommit? {
        val angle = OrientationMath.gravityAngleDegrees(x, y, z)
        if (angle == null) {
            resetPending()
            return null
        }
        return onAngle(angle, nowMs)
    }

    fun onAngle(angleDegrees: Float, nowMs: Long): OrientationCommit? {
        if (!angleDegrees.isFinite()) {
            resetPending()
            return null
        }
        val relative = OrientationMath.normalizeDegrees(
            angleDegrees - OrientationMath.normalizeDegrees(naturalOrientationDegrees.toFloat())
        )
        val candidate = OrientationMath.displayRotationDegrees(relative, 0, facing)
        val current = stableRotation
        if (current != null && candidate == current) {
            resetPending()
            return null
        }
        if (current != null) {
            val delta = OrientationMath.shortestAngleDelta(current.toFloat(), relative)
            if (abs(delta) < 45f + hysteresisDegrees) {
                resetPending()
                return null
            }
        }
        if (pendingRotation != candidate) {
            pendingRotation = candidate
            pendingSinceMs = nowMs
            return null
        }
        if (nowMs - pendingSinceMs >= dwellMs) {
            stableRotation = candidate
            pendingRotation = null
            return OrientationCommit(
                previousDegrees = current,
                rotationDegrees = candidate,
                settledAngleDegrees = relative,
                source = OrientationMath.SOURCE_SENSOR
            )
        }
        return null
    }

    private fun resetPending() {
        pendingRotation = null
        pendingSinceMs = 0L
    }
}
