package dev.screencast.core

data class VideoSize(val width: Int, val height: Int) {
    /**
     * Scales down so the long side is at most [maxLongSide], keeping the shape.
     * Sides are multiples of 16 because hardware encoders need that.
     */
    fun fitWithin(maxLongSide: Int): VideoSize {
        val scale = minOf(1.0, maxLongSide.toDouble() / maxOf(width, height))
        fun side(value: Int) = ((value * scale).toInt() / 16 * 16).coerceAtLeast(16)
        return VideoSize(side(width), side(height))
    }
}
