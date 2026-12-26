package dev.screencast.app

import android.content.Context
import android.media.projection.MediaProjection
import android.util.Log
import dev.screencast.core.Address
import dev.screencast.core.Device
import dev.screencast.core.Message
import dev.screencast.core.Quality
import dev.screencast.core.SignalingConnection
import dev.screencast.core.SmoothnessWatch
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.drop
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import org.webrtc.MediaConstraints
import org.webrtc.MediaStreamTrack.MediaType
import org.webrtc.PeerConnection
import org.webrtc.PeerConnection.PeerConnectionState
import org.webrtc.RtpParameters
import org.webrtc.RtpTransceiver
import org.webrtc.SessionDescription
import org.webrtc.VideoSource

private const val MIN_BITRATE = 500_000
private const val START_BITRATE = 6_000_000
private const val MAX_BITRATE = 15_000_000
private const val CONNECT_TIMEOUT_MS = 15_000L

/** Shared by picture and sound so the receiver keeps them in sync. */
private val STREAM = listOf("cast")

/** Turns off the clean-up meant for voice calls, which ruins music. */
private fun musicConstraints() = MediaConstraints().apply {
    listOf("googEchoCancellation", "googAutoGainControl", "googNoiseSuppression", "googHighpassFilter").forEach {
        mandatory.add(MediaConstraints.KeyValuePair(it, "false"))
    }
}

/**
 * Connects to a receiver and sends [source] until the cast ends.
 * Calls [askPin] if the two aren't paired yet.
 * Calls [onQuality] once connected, and again whenever the quality changes.
 * Returns why it ended, or throws if it never connected.
 */
suspend fun send(
    context: Context,
    address: Address,
    source: VideoSource,
    projection: MediaProjection,
    sound: StateFlow<Boolean>,
    wanted: StateFlow<Quality>,
    paused: MutableStateFlow<Boolean>,
    askPin: suspend (receiverName: String, lastWasWrong: Boolean) -> String,
    onQuality: (receiverName: String, quality: Quality, reducedBy: String?) -> Unit,
): String = withContext(Dispatchers.IO) {
    val supported = DeviceLimits.sending()
    val signaling = SignalingConnection.connect(address, Device(deviceName(context), supported, PairingStore(context)))
    signaling.use {
        if (signaling.needsPairing) {
            signaling.requestPairing()
            var wrong = false
            while (!signaling.tryPin(askPin(signaling.peerName, wrong))) wrong = true
        } else {
            signaling.prove()
        }
        val ended = CompletableDeferred<String>()
        val connected = CompletableDeferred<Unit>()
        val factory = Rtc.factory(context)
        val peer = factory.createPeerConnection(Rtc.config(), PeerObserver(
            onCandidate = { runCatching { signaling.send(it) } },
            onState = {
                when (it) {
                    PeerConnectionState.CONNECTED -> connected.complete(Unit)
                    PeerConnectionState.FAILED -> ended.complete("Lost the connection to ${signaling.peerName}")
                    else -> Unit
                }
            },
        )) ?: error("Could not start WebRTC")
        val track = factory.createVideoTrack("screen", source)
        val soundSource = factory.createAudioSource(musicConstraints())
        val soundTrack = factory.createAudioTrack("sound", soundSource)

        try {
            val transceiver = peer.addTransceiver(
                track, RtpTransceiver.RtpTransceiverInit(RtpTransceiver.RtpTransceiverDirection.SEND_ONLY, STREAM)
            )
            // Always agreed up front, even with sound off, so the switch works without reconnecting.
            val soundTransceiver = peer.addTransceiver(
                soundTrack,
                RtpTransceiver.RtpTransceiverInit(
                    RtpTransceiver.RtpTransceiverDirection.SEND_ONLY, STREAM,
                    listOf(RtpParameters.Encoding(null, false, null)), // Paused until SoundSender resumes it.
                )
            )
            val soundSender = SoundSender(context, projection, peer, soundTransceiver.sender)
            // H.264 first: it's what streaming sticks decode in hardware.
            transceiver.setCodecPreferences(
                factory.getRtpSenderCapabilities(MediaType.MEDIA_TYPE_VIDEO).codecs
                    .sortedByDescending { it.name.equals("H264", ignoreCase = true) }
            )

            coroutineScope {
                val offer = peer.offer()
                signaling.send(Message.Offer(offer.description))
                peer.setLocal(offer)
                transceiver.sender.parameters = transceiver.sender.parameters.apply {
                    degradationPreference = RtpParameters.DegradationPreference.MAINTAIN_RESOLUTION
                    encodings.forEach {
                        it.maxBitrateBps = MAX_BITRATE
                    }
                }
                peer.setBitrate(MIN_BITRATE, START_BITRATE, MAX_BITRATE)

                val watch = SmoothnessWatch()
                val framesMade = AtomicInteger()
                val quality = MutableStateFlow(wanted.value)
                val steppedDownTo = MutableStateFlow<Quality?>(null)

                launch {
                    val reason = runCatching {
                        while (true) {
                            when (val message = signaling.receive()) {
                                is Message.Answer -> peer.setRemote(SessionDescription.Type.ANSWER, message.sdp)
                                is Message.Candidate -> peer.addCandidate(message)
                                is Message.Playback -> {
                                    val made = minOf(framesMade.get(), quality.value.fps)
                                    if (!paused.value && watch.isStruggling(made, message.fps)) {
                                        Log.i("Screencast", "Stepping down: made $made fps, shown ${message.fps}")
                                        watch.restart()
                                        quality.value.stepDown()?.let { steppedDownTo.value = it }
                                    }
                                }
                                is Message.Pause -> paused.value = message.on
                                is Message.Bye, null -> break
                                else -> Unit
                            }
                        }
                        "${signaling.peerName} stopped the cast"
                    }.getOrElse { "Connection problem: ${it.message}" }
                    ended.complete(reason)
                }

                val soundSwitch = launch {
                    connected.await()
                    combine(sound, paused) { on, isPaused -> on && !isPaused }.collect { soundSender.set(it) }
                }

                val background = launch {
                    connected.await()
                    launch { countFrames(peer, framesMade) }
                    // A new choice from the user gets a fresh try.
                    launch { wanted.drop(1).collect { steppedDownTo.value = null } }
                    combine(wanted, steppedDownTo, paused) { want, lowered, isPaused ->
                        val byPhone = want.within(supported)
                        val byBoth = want.within(supported, signaling.peerSupports)
                        val result = byBoth.within(listOfNotNull(lowered))
                        val reducedBy = when {
                            result != byBoth -> "to keep it smooth"
                            byBoth != byPhone -> "the most ${signaling.peerName} supports"
                            byPhone != want -> "the most this device supports"
                            else -> null
                        }
                        Triple(result, reducedBy, isPaused)
                    }.distinctUntilChanged().collect { (result, reducedBy, isPaused) ->
                        watch.restart()
                        quality.value = result
                        transceiver.sender.parameters = transceiver.sender.parameters.apply {
                            encodings.forEach {
                                it.maxFramerate = result.fps
                                it.active = !isPaused
                            }
                        }
                        Log.i("Screencast", "Quality: ${result.resolution} ${result.fps} fps ${reducedBy.orEmpty()}")
                        runCatching { signaling.send(Message.Pause(isPaused)) }
                        onQuality(signaling.peerName, result, reducedBy)
                    }
                }

                try {
                    withTimeoutOrNull(CONNECT_TIMEOUT_MS) {
                        launch { connected.await() }.let { waiting ->
                            ended.invokeOnCompletion { waiting.cancel() }
                            waiting.join()
                        }
                    } ?: ended.complete("Found ${signaling.peerName}, but video could not connect")
                    ended.await()
                } finally {
                    withContext(NonCancellable) {
                        background.cancelAndJoin()
                        soundSwitch.cancelAndJoin()
                        soundSender.set(false)
                    }
                    runCatching { signaling.send(Message.Bye) }
                    signaling.close() // Unblocks the read loop above.
                }
            }
        } finally {
            peer.dispose()
            track.dispose()
            soundTrack.dispose()
            soundSource.dispose()
        }
    }
}

/** Keeps [made] at the number of frames the screen produced in the last second. */
private suspend fun countFrames(peer: PeerConnection, made: AtomicInteger) {
    var last = 0L
    while (true) {
        delay(1000)
        peer.getStats { report ->
            val source = report.statsMap.values.firstOrNull { it.type == "media-source" && it.members["kind"] == "video" }
            val total = (source?.members?.get("frames") as? Number)?.toLong() ?: return@getStats
            made.set((total - last).toInt())
            last = total
        }
    }
}
