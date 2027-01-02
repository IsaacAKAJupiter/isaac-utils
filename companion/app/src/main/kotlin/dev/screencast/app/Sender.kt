@file:OptIn(ExperimentalCoroutinesApi::class) // For reading results that are already in.

package dev.screencast.app

import android.content.Context
import android.media.projection.MediaProjection
import android.os.SystemClock
import android.util.Log
import dev.screencast.core.Address
import dev.screencast.core.CAN_CAST
import dev.screencast.core.Device
import dev.screencast.core.Message
import dev.screencast.core.Quality
import dev.screencast.core.RECONNECT_MS
import dev.screencast.core.RejectedException
import dev.screencast.core.SignalingConnection
import dev.screencast.core.SmoothnessWatch
import java.io.IOException
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.async
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.drop
import kotlinx.coroutines.flow.filterNotNull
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
private const val RETRY_MS = 1_000L
private const val SEARCH_MS = 10_000L

/** WebRTC often gets a link back by itself within this time. */
private const val RECOVER_MS = 5_000L

/** Shared by picture and sound so the receiver keeps them in sync. */
private val STREAM = listOf("cast")

/** Turns off the clean-up meant for voice calls, which ruins music. */
private fun musicConstraints() = MediaConstraints().apply {
    listOf("googEchoCancellation", "googAutoGainControl", "googNoiseSuppression", "googHighpassFilter").forEach {
        mandatory.add(MediaConstraints.KeyValuePair(it, "false"))
    }
}

/** How one connection ended. [lost] means nobody stopped it, so it's worth connecting again. */
private data class End(val reason: String, val lost: Boolean = false, val wasConnected: Boolean = false)

/**
 * Connects to a receiver and sends [source] until the cast ends, connecting again if the connection is lost.
 * Calls [askPin] if the two aren't paired yet.
 * Calls [onQuality] once connected, and again whenever the quality changes.
 * Calls [onLink] when the connection is lost (false) or works (true).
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
    onLink: (works: Boolean) -> Unit,
    onQuality: (receiverName: String, quality: Quality, reducedBy: String?) -> Unit,
): String = withContext(Dispatchers.IO) {
    val me = Device(deviceName(context), DeviceLimits.sending(), PairingStore(context))
    suspend fun stream(signaling: SignalingConnection) =
        stream(context, signaling, me.supported, source, projection, sound, wanted, paused, onLink, onQuality)

    val first = connect(address, me)
    val receiverId = first.peerId
    val receiverName = first.peerName
    var end = first.use {
        if (!first.prove()) {
            first.requestPairing()
            var wrong = false
            while (!first.tryPin(askPin(receiverName, wrong))) wrong = true
        }
        first.startCast(resuming = false)
        rememberReceiver(context, FoundReceiver(receiverId, receiverName, address))
        stream(first)
    }
    if (!end.wasConnected) return@withContext end.reason

    var lastWorking = address
    val triedAt = mutableMapOf<Address, Long>()
    var giveUpAt = 0L
    val found = MutableStateFlow(emptyList<Address>())
    var search: Job? = null
    try {
        while (end.lost) {
            // Only a connection that worked earns more time, so this can't go on forever.
            if (end.wasConnected) giveUpAt = SystemClock.elapsedRealtime() + RECONNECT_MS
            if (SystemClock.elapsedRealtime() > giveUpAt) return@withContext "Lost the connection to $receiverName"
            onLink(false)
            if (search?.isActive != true) {
                found.value = emptyList()
                search = launch { searchFor(context, receiverId, found) }
            }
            // Takes turns, as what was found can also be out of date.
            val next = (found.value + lastWorking).minBy { triedAt[it] ?: 0 }
            triedAt[next] = SystemClock.elapsedRealtime()
            Log.i("Screencast", "Reconnecting to ${next.host}:${next.port}")
            end = try {
                connect(next, me).use {
                    if (it.peerId != receiverId) throw IOException("Another device has this address now")
                    if (!it.prove()) throw RejectedException("$receiverName no longer knows this phone. Cast again to pair.")
                    it.startCast(resuming = true)
                    search.cancel()
                    if (next != lastWorking) {
                        lastWorking = next
                        rememberReceiver(context, FoundReceiver(receiverId, receiverName, next))
                    }
                    stream(it)
                }
            } catch (e: RejectedException) {
                throw e
            } catch (e: IOException) {
                Log.i("Screencast", "Not back yet: ${e.message}")
                End("", lost = true)
            }
            if (end.lost) delay(RETRY_MS)
        }
        end.reason
    } finally {
        search?.cancel()
    }
}

/** Keeps [found] at the addresses announced for the receiver, which can change when it rejoins the Wi-Fi. */
private suspend fun searchFor(context: Context, receiverId: String, found: MutableStateFlow<List<Address>>) {
    while (true) {
        // Starts over now and then, because a search may not survive this phone losing the Wi-Fi.
        withTimeoutOrNull(SEARCH_MS) {
            Discovery.announcements(context).collect { all ->
                found.value = all.filter { it.id == receiverId }.map { it.address }
            }
        }
    }
}

/** Connecting can block for seconds, so if the user stops meanwhile, this returns at once and tidies up later. */
private suspend fun connect(address: Address, me: Device): SignalingConnection {
    val connecting = CoroutineScope(Dispatchers.IO).async { SignalingConnection.connect(address, me) }
    try {
        return connecting.await().also {
            if (CAN_CAST !in it.peerCan) {
                it.close()
                throw RejectedException("${it.peerName} can't show a cast.")
            }
        }
    } catch (e: CancellationException) {
        connecting.invokeOnCompletion { error -> if (error == null) connecting.getCompleted().close() }
        throw e
    }
}

/** Sends over one connection until it ends. */
private suspend fun stream(
    context: Context,
    signaling: SignalingConnection,
    supported: List<Quality>,
    source: VideoSource,
    projection: MediaProjection,
    sound: StateFlow<Boolean>,
    wanted: StateFlow<Quality>,
    paused: MutableStateFlow<Boolean>,
    onLink: (works: Boolean) -> Unit,
    onQuality: (receiverName: String, quality: Quality, reducedBy: String?) -> Unit,
): End {
    val lost = End("Lost the connection to ${signaling.peerName}", lost = true)
    val ended = CompletableDeferred<End>()
    val connected = CompletableDeferred<Unit>()
    val linkWorks = MutableStateFlow<Boolean?>(null)
    val factory = Rtc.factory(context)
    val peer = factory.createPeerConnection(Rtc.config(), PeerObserver(
        onCandidate = { runCatching { signaling.send(it) } },
        onState = {
            when (it) {
                PeerConnectionState.CONNECTED -> {
                    linkWorks.value = true
                    connected.complete(Unit)
                }
                PeerConnectionState.DISCONNECTED -> linkWorks.value = false
                PeerConnectionState.FAILED -> ended.complete(lost)
                else -> Unit
            }
        },
    )) ?: error("Could not start WebRTC")
    val track = factory.createVideoTrack("screen", source)
    val soundSource = factory.createAudioSource(musicConstraints())
    val soundTrack = factory.createAudioTrack("sound", soundSource)

    return try {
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
                val end = runCatching {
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
                            is Message.Bye -> break
                            null -> return@runCatching lost
                            else -> Unit
                        }
                    }
                    End("${signaling.peerName} stopped the cast")
                }.getOrElse {
                    Log.w("Screencast", "Receiver connection ended", it)
                    lost
                }
                ended.complete(end)
            }

            val link = launch {
                linkWorks.filterNotNull().collectLatest { works ->
                    onLink(works)
                    if (!works) {
                        delay(RECOVER_MS)
                        ended.complete(lost)
                    }
                }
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
                } ?: ended.complete(End("Found ${signaling.peerName}, but video could not connect", lost = true))
                ended.await().copy(wasConnected = connected.isCompleted)
            } finally {
                withContext(NonCancellable) {
                    link.cancelAndJoin()
                    background.cancelAndJoin()
                    soundSwitch.cancelAndJoin()
                    soundSender.stop()
                }
                // After a lost connection, silence tells the receiver to wait for this phone.
                val isLost = ended.isCompleted && ended.getCompleted().lost
                if (!isLost) runCatching { signaling.send(Message.Bye) }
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
