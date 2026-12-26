package dev.screencast.app

import android.content.Context
import android.hardware.display.DisplayManager
import android.media.MediaCodecInfo
import android.media.MediaCodecList
import android.media.MediaFormat
import android.os.Build
import android.view.Display
import dev.screencast.core.Quality
import kotlin.math.roundToInt

/** What this device can send or show, as reported by Android. */
object DeviceLimits {
    /** The choices offered in the app. */
    val RESOLUTIONS = listOf(1920, 1280, 854)
    val FRAME_RATES = listOf(60, 30)

    fun sending(): List<Quality> = supportedByHardware(encoder = true)

    fun receiving(context: Context): List<Quality> {
        val display = context.getSystemService(DisplayManager::class.java).getDisplay(Display.DEFAULT_DISPLAY)
        val mode = display.mode
        // Phones slow their screen down when nothing moves, so look at the fastest it can go.
        val refreshRate = display.supportedModes
            .filter { it.physicalWidth == mode.physicalWidth && it.physicalHeight == mode.physicalHeight }
            .maxOfOrNull { it.refreshRate } ?: mode.refreshRate
        val screen = Quality(maxOf(mode.physicalWidth, mode.physicalHeight), refreshRate.roundToInt())
        return supportedByHardware(encoder = false)
            .map { Quality(minOf(it.longSide, screen.longSide), minOf(it.fps, screen.fps)) }
            .distinct()
            .ifEmpty { listOf(screen) }
    }

    /** Empty if there's no hardware H.264, as nothing is known about how fast software would be. */
    private fun supportedByHardware(encoder: Boolean): List<Quality> {
        val codecs = MediaCodecList(MediaCodecList.REGULAR_CODECS).codecInfos
            .filter { it.isEncoder == encoder && MediaFormat.MIMETYPE_VIDEO_AVC in it.supportedTypes && !it.isSoftware() }
            .mapNotNull { it.getCapabilitiesForType(MediaFormat.MIMETYPE_VIDEO_AVC).videoCapabilities }
        return RESOLUTIONS.flatMap { longSide -> FRAME_RATES.map { Quality(longSide, it) } }.filter { quality ->
            val width = quality.longSide / 16 * 16
            val height = quality.longSide * 9 / 16 / 8 * 8
            codecs.any { it.areSizeAndRateSupported(width, height, quality.fps.toDouble()) }
        }
    }

    private fun MediaCodecInfo.isSoftware() =
        if (Build.VERSION.SDK_INT >= 29) isSoftwareOnly
        else name.startsWith("OMX.google.") || name.startsWith("c2.android.")
}
