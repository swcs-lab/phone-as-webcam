package id.web.studyworkchillsleep.phoneaswebcam

/**
 * Pure geometry helpers for the QR scanner preview.
 *
 * Camera2's SurfaceTexture transform presents the stream upright in the
 * device's natural orientation. For a sensor rotation of 90/270 degrees that
 * logical image has swapped axes (portrait on a portrait-natural phone); for
 * 0/180 it keeps the sensor's width/height (landscape-natural tablets). The
 * current display rotation then determines the upright aspect on screen.
 */
object QrScannerGeometry {
    fun normalizeSensorOrientation(degrees: Int): Int {
        val normalized = ((degrees % 360) + 360) % 360
        return when (normalized) {
            0, 90, 180, 270 -> normalized
            else -> 0
        }
    }

    /** Logical image `(width, height)` in device natural orientation. */
    fun logicalSize(
        previewWidth: Int,
        previewHeight: Int,
        sensorOrientation: Int,
    ): Pair<Int, Int> {
        if (previewWidth <= 0 || previewHeight <= 0) return 1 to 1
        val orientation = normalizeSensorOrientation(sensorOrientation)
        return if (orientation == 90 || orientation == 270) {
            previewHeight to previewWidth
        } else {
            previewWidth to previewHeight
        }
    }

    /**
     * Upright preview aspect `(width, height)` for a sensor-sized
     * [previewWidth] x [previewHeight] stream, [sensorOrientation] degrees from
     * natural orientation, and [displayRotation] (0/1/2/3 as in Surface.ROTATION_*).
     */
    fun previewAspect(
        previewWidth: Int,
        previewHeight: Int,
        sensorOrientation: Int,
        displayRotation: Int,
    ): Pair<Int, Int> {
        val (logicalWidth, logicalHeight) = logicalSize(previewWidth, previewHeight, sensorOrientation)
        return if (displayRotation == 1 || displayRotation == 3) {
            logicalHeight to logicalWidth
        } else {
            logicalWidth to logicalHeight
        }
    }

    /**
     * Largest size with the requested aspect that fits inside [viewWidth] x
     * [viewHeight], rounding to the nearest pixel.
     */
    fun fitSize(viewWidth: Int, viewHeight: Int, aspectWidth: Int, aspectHeight: Int): Pair<Int, Int> {
        if (viewWidth <= 0 || viewHeight <= 0 || aspectWidth <= 0 || aspectHeight <= 0) {
            return viewWidth.coerceAtLeast(0) to viewHeight.coerceAtLeast(0)
        }
        return if (viewWidth.toLong() * aspectHeight <= viewHeight.toLong() * aspectWidth) {
            val fittedHeight = ((viewWidth.toLong() * aspectHeight + aspectWidth / 2) / aspectWidth)
                .toInt()
                .coerceIn(1, viewHeight)
            viewWidth to fittedHeight
        } else {
            val fittedWidth = ((viewHeight.toLong() * aspectWidth + aspectHeight / 2) / aspectHeight)
                .toInt()
                .coerceIn(1, viewWidth)
            fittedWidth to viewHeight
        }
    }
}
