package dev.screencast.core

private const val SOUND_BITRATE = 160_000

/** WebRTC treats Opus as a mono voice call unless the receiver's answer asks for stereo and a music bitrate. */
fun askForStereo(sdp: String): String {
    val opus = Regex("a=rtpmap:(\\d+) opus/", RegexOption.IGNORE_CASE).find(sdp)?.groupValues?.get(1) ?: return sdp
    return sdp.replace(Regex("a=fmtp:$opus [^\r\n]*")) { "${it.value};stereo=1;maxaveragebitrate=$SOUND_BITRATE" }
}
