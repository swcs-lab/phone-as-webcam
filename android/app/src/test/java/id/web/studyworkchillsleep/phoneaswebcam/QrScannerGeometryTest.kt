package id.web.studyworkchillsleep.phoneaswebcam

import org.junit.Assert.assertEquals
import org.junit.Test

class QrScannerGeometryTest {
    @Test
    fun portraitNaturalPhoneUsesPortraitLogicalAspectInPortrait() {
        for (rotation in intArrayOf(0, 2)) {
            assertEquals(720 to 1280, QrScannerGeometry.previewAspect(1280, 720, 90, rotation))
        }
    }

    @Test
    fun portraitNaturalPhoneUsesLandscapeLogicalAspectInLandscape() {
        for (rotation in intArrayOf(1, 3)) {
            assertEquals(1280 to 720, QrScannerGeometry.previewAspect(1280, 720, 90, rotation))
        }
    }

    @Test
    fun sensor270MatchesSensor90AxisSwap() {
        assertEquals(720 to 1280, QrScannerGeometry.previewAspect(1280, 720, 270, 0))
        assertEquals(1280 to 720, QrScannerGeometry.previewAspect(1280, 720, 270, 1))
    }

    @Test
    fun landscapeNaturalTabletUsesLandscapeLogicalAspectInNaturalRotation() {
        for (sensor in intArrayOf(0, 180)) {
            for (rotation in intArrayOf(0, 2)) {
                assertEquals(1280 to 720, QrScannerGeometry.previewAspect(1280, 720, sensor, rotation))
            }
            for (rotation in intArrayOf(1, 3)) {
                assertEquals(720 to 1280, QrScannerGeometry.previewAspect(1280, 720, sensor, rotation))
            }
        }
    }

    @Test
    fun logicalSizeNormalizesSensorOrientation() {
        assertEquals(1280 to 720, QrScannerGeometry.logicalSize(1280, 720, 0))
        assertEquals(720 to 1280, QrScannerGeometry.logicalSize(1280, 720, 90))
        assertEquals(1280 to 720, QrScannerGeometry.logicalSize(1280, 720, 180))
        assertEquals(720 to 1280, QrScannerGeometry.logicalSize(1280, 720, 270))
        assertEquals(720 to 1280, QrScannerGeometry.logicalSize(1280, 720, -90))
        assertEquals(1280 to 720, QrScannerGeometry.logicalSize(1280, 720, 45))
    }

    @Test
    fun invalidPreviewSizeFallsBackToSquare() {
        assertEquals(1 to 1, QrScannerGeometry.previewAspect(0, 720, 90, 0))
        assertEquals(1 to 1, QrScannerGeometry.previewAspect(1280, -1, 90, 1))
    }

    @Test
    fun fitSizeFitsPortraitPreviewInTallContainerByWidth() {
        // 1080x2400 container with a 720x1280 (9:16) preview fits by width.
        assertEquals(1080 to 1920, QrScannerGeometry.fitSize(1080, 2400, 720, 1280))
    }

    @Test
    fun fitSizePillarboxesWideContainerForPortraitPreview() {
        // 2400x2400 container with a 720x1280 preview is narrower than the
        // container, leaving side bars.
        assertEquals(1350 to 2400, QrScannerGeometry.fitSize(2400, 2400, 720, 1280))
    }

    @Test
    fun fitSizeLetterboxesTallContainerForLandscapePreview() {
        // 1080x2400 container with a 1280x720 (16:9) preview is shorter than
        // the container, leaving top/bottom bars.
        assertEquals(1080 to 608, QrScannerGeometry.fitSize(1080, 2400, 1280, 720))
    }

    @Test
    fun fitSizeScalesUpExactAspectToContainer() {
        assertEquals(1920 to 1080, QrScannerGeometry.fitSize(1920, 1080, 1280, 720))
    }

    @Test
    fun fitSizeHandlesFourByThreeAndRounding() {
        assertEquals(1080 to 810, QrScannerGeometry.fitSize(1080, 1920, 960, 720))
        assertEquals(1000 to 667, QrScannerGeometry.fitSize(1000, 1000, 3, 2))
        assertEquals(1 to 1, QrScannerGeometry.fitSize(1, 1, 1280, 720))
    }

    @Test
    fun fitSizeHandlesInvalidInputsWithoutZero() {
        assertEquals(0 to 0, QrScannerGeometry.fitSize(0, 0, 1280, 720))
        assertEquals(100 to 200, QrScannerGeometry.fitSize(100, 200, 0, 0))
    }
}
