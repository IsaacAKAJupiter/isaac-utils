package dev.screencast.core

import kotlin.math.roundToInt
import kotlinx.serialization.Serializable

/** The most a cast may use: pixels along the long side, and frames per second. */
@Serializable
data class Quality(val longSide: Int, val fps: Int) {
    /** The usual short name, such as 1080p. */
    val resolution: String get() = "${(longSide * 9 / 16.0).roundToInt()}p"

    private fun lowerOf(other: Quality) = Quality(minOf(longSide, other.longSide), minOf(fps, other.fps))

    /**
     * The best quality within this one that every device can handle. Each list holds what one device supports;
     * an empty list means it doesn't know. When a device has to choose, smooth movement beats sharpness.
     */
    fun within(vararg devices: List<Quality>): Quality {
        val options = devices.filter { it.isNotEmpty() }.fold(listOf(this)) { options, supported ->
            options.flatMap { option -> supported.map(option::lowerOf) }.distinct()
        }
        val best = options.maxWith(compareBy({ it.fps }, { it.longSide }))
        return Quality(best.longSide.coerceAtLeast(320), best.fps.coerceAtLeast(10))
    }

    /** One step down, giving up sharpness before smoothness. Null at the bottom. */
    fun stepDown(): Quality? = when {
        longSide > 1280 -> copy(longSide = 1280)
        longSide > 854 -> copy(longSide = 854)
        fps > 30 -> copy(fps = 30)
        else -> null
    }
}

/** Decides when the receiver has been showing clearly fewer frames than the sender makes, for too long. */
class SmoothnessWatch {
    private var settling = SETTLE_SECONDS
    private var badSeconds = 0

    /** Call whenever the quality changes, as that causes a short hiccup of its own. */
    @Synchronized
    fun restart() {
        settling = SETTLE_SECONDS
        badSeconds = 0
    }

    /** Call once a second. Returns true when it's time to step down. */
    @Synchronized
    fun isStruggling(made: Int, shown: Int): Boolean {
        if (settling > 0) {
            settling--
            return false
        }
        // With little movement the counts are too small to compare. Nothing shown at all means the connection
        // dropped out, which lower quality doesn't fix.
        badSeconds = if (made >= 20 && shown > 0 && shown < made * 0.75) badSeconds + 1 else 0
        return badSeconds >= BAD_SECONDS
    }

    private companion object {
        const val SETTLE_SECONDS = 5
        const val BAD_SECONDS = 5
    }
}
