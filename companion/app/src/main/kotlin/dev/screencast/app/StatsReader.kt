package dev.screencast.app

import kotlin.math.log10
import org.webrtc.RTCStatsReport

/** Turns WebRTC's running totals into a one-line summary of the last second. */
class StatsReader {
    private var last = emptyMap<String, Double>()

    private var lastSoundBytes = 0.0

    /** Frames decoded in the last second. */
    var fps = 0
        private set

    /** The level of the sound arriving, or "off" when none is being sent. */
    private fun sound(audio: Map<String, Any>?): String {
        val bytes = (audio?.get("bytesReceived") as? Number)?.toDouble() ?: 0.0
        val arriving = bytes > lastSoundBytes
        lastSoundBytes = bytes
        if (!arriving) return "off"
        val level = (audio?.get("audioLevel") as? Number)?.toDouble() ?: 0.0
        return if (level > 0) "%.0f dB".format(20 * log10(level)) else "silent"
    }

    fun read(report: RTCStatsReport): String? {
        val all = report.statsMap.values
        val video = all.firstOrNull { it.type == "inbound-rtp" && it.members["kind"] == "video" }?.members ?: return null
        val link = all.firstOrNull { it.type == "candidate-pair" && it.members["nominated"] == true }?.members.orEmpty()
        val codec = report.statsMap[video["codecId"]]?.members?.get("mimeType")?.toString()?.removePrefix("video/")

        fun total(name: String) = (video[name] as? Number)?.toDouble() ?: 0.0
        fun change(name: String) = total(name) - (last[name] ?: 0.0)
        fun averageMs(time: String, count: String) =
            change(count).let { if (it > 0) change(time) / it * 1000 else 0.0 }

        fps = change("framesDecoded").toInt()
        val roundTrip = ((link["currentRoundTripTime"] as? Number)?.toDouble() ?: 0.0) * 1000
        val buffer = averageMs("jitterBufferDelay", "jitterBufferEmittedCount")
        val decode = averageMs("totalDecodeTime", "framesDecoded")
        val line = "%dx%d %s (%s)  %.0f fps  %.1f Mbps  network %.0f ms  buffer %.0f ms  decode %.0f ms  dropped %.0f  freezes %.0f"
            .format(
                total("frameWidth").toInt(), total("frameHeight").toInt(), codec, video["decoderImplementation"],
                change("framesDecoded"), change("bytesReceived") * 8 / 1_000_000,
                roundTrip / 2, buffer, decode, total("framesDropped"), total("freezeCount"),
            )
        last = video.mapNotNull { (key, value) -> (value as? Number)?.let { key to it.toDouble() } }.toMap()
        val audio = all.firstOrNull { it.type == "inbound-rtp" && it.members["kind"] == "audio" }?.members
        return "$line  sound ${sound(audio)}"
    }
}
