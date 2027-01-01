package dev.screencast.app

import kotlin.math.log10
import org.webrtc.RTCStatsReport

/** Turns WebRTC's running totals into a one-line summary of the last second. */
class StatsReader {
    private var lastVideo = emptyMap<String, Any>()
    private var lastAudio = emptyMap<String, Any>()

    /** Frames decoded in the last second. */
    var fps = 0
        private set

    /** What changed in the picture or sound since the last time. */
    private class Change(val now: Map<String, Any>, private val before: Map<String, Any>) {
        fun total(name: String) = now.number(name)
        fun of(name: String) = total(name) - before.number(name)
        fun averageMs(time: String, count: String) = of(count).let { if (it > 0) of(time) / it * 1000 else 0.0 }
        private fun Map<String, Any>.number(name: String) = (get(name) as? Number)?.toDouble() ?: 0.0
    }

    /** The level of the sound arriving, or "off" when none is being sent. */
    private fun level(audio: Change): String {
        if (audio.of("bytesReceived") <= 0) return "off"
        val level = audio.total("audioLevel")
        return if (level > 0) "%.0f dB".format(20 * log10(level)) else "silent"
    }

    fun read(report: RTCStatsReport): String? {
        val all = report.statsMap.values
        fun incoming(kind: String) = all.firstOrNull { it.type == "inbound-rtp" && it.members["kind"] == kind }?.members
        val audio = Change(incoming("audio").orEmpty(), lastAudio).also { lastAudio = it.now }
        val video = incoming("video")?.let { Change(it, lastVideo) }?.also { lastVideo = it.now }
        val link = all.firstOrNull { it.type == "candidate-pair" && it.members["nominated"] == true }?.members.orEmpty()
        val network = ((link["currentRoundTripTime"] as? Number)?.toDouble() ?: 0.0) * 1000 / 2

        if (video == null) {
            if (audio.now.isEmpty()) return null
            return "sound %s  %.0f kbps  network %.0f ms  buffer %.0f ms  gaps %.1f%%".format(
                level(audio), audio.of("bytesReceived") * 8 / 1000, network,
                audio.averageMs("jitterBufferDelay", "jitterBufferEmittedCount"),
                audio.of("totalSamplesReceived").let { if (it > 0) audio.of("concealedSamples") / it * 100 else 0.0 },
            )
        }
        fps = video.of("framesDecoded").toInt()
        val codec = report.statsMap[video.now["codecId"]]?.members?.get("mimeType")?.toString()?.removePrefix("video/")
        return "%dx%d %s (%s)  %.0f fps  %.1f Mbps  network %.0f ms  buffer %.0f ms  decode %.0f ms  dropped %.0f  freezes %.0f  sound %s"
            .format(
                video.total("frameWidth").toInt(), video.total("frameHeight").toInt(), codec, video.now["decoderImplementation"],
                video.of("framesDecoded"), video.of("bytesReceived") * 8 / 1_000_000,
                network, video.averageMs("jitterBufferDelay", "jitterBufferEmittedCount"),
                video.averageMs("totalDecodeTime", "framesDecoded"),
                video.total("framesDropped"), video.total("freezeCount"), level(audio),
            )
    }
}
