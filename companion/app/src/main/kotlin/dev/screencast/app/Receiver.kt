package dev.screencast.app

import android.content.Context
import android.util.Log
import dev.screencast.core.Message
import dev.screencast.core.RECONNECT_MS
import dev.screencast.core.SignalingConnection
import dev.screencast.core.SignalingServer
import dev.screencast.core.askForStereo
import java.io.IOException
import java.net.Inet4Address
import java.net.NetworkInterface
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.getAndUpdate
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.job
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import org.webrtc.PeerConnection
import org.webrtc.PeerConnection.PeerConnectionState
import org.webrtc.SessionDescription
import org.webrtc.VideoSink
import org.webrtc.VideoTrack

data class ReceiverState(
    val sender: String? = null,
    /** The sender sends no picture. */
    val soundOnly: Boolean = false,
    val stats: String = "",
    val error: String? = null,
    val paused: Boolean = false,
    /** The connection dropped, and the sender may still come back. */
    val lost: Boolean = false,
    val pairing: PairingRequest? = null,
) {
    val playsSound: Boolean get() = sender != null && soundOnly
}

data class PairingRequest(val sender: String, val pin: String)

/** How long to wait for a sender of only sound, such as a PC that went to sleep. */
private const val SOUND_WAIT_MS = 60 * 60_000L

/** Waits for senders and shows whichever connected most recently. */
@OptIn(ExperimentalCoroutinesApi::class) // For reading a result that is already in.
class Receiver(private val context: Context) {
    val state = MutableStateFlow(ReceiverState())

    /** Where the picture goes. */
    @Volatile var screen: VideoSink? = null
    private val toScreen = VideoSink { screen?.onFrame(it) }

    private class Session(val signaling: SignalingConnection) {
        /** Whether the connection was lost, rather than ended by someone. */
        val ended = CompletableDeferred<Boolean>()
        val stoppedHere = CompletableDeferred<Unit>()
    }
    @Volatile private var session: Session? = null

    /** A sender stopped from here, which may not have heard about it. */
    @Volatile private var stoppedId: String? = null

    fun stopCast() {
        val session = session ?: return
        stoppedId = session.signaling.peerId
        session.ended.complete(false)
        session.stoppedHere.complete(Unit)
    }

    /** Asks the sender, whose reply updates [state]. */
    suspend fun setPaused(on: Boolean): Unit = withContext(Dispatchers.IO) {
        runCatching { session?.signaling?.send(Message.Pause(on)) }
    }

    /** Runs until cancelled. */
    suspend fun run(): Unit = withContext(Dispatchers.IO) {
        val server = openServer()
        val stopAnnouncing = Discovery.announce(context, server.port, abilities(context))
        if (!isTv(context)) launch { Sharing.sayHello(context, server.port) }
        launch {
            val takeOver = Mutex()
            var current: Job? = null
            while (true) {
                val sender = server.accept() ?: break
                // Only a paired sender may replace the current one.
                launch {
                    sender.use {
                        if (!letIn(it)) return@use
                        takeOver.withLock {
                            val playing = session?.signaling?.peerId
                            if (it.isResuming && (stoppedId == it.peerId || playing != null && playing != it.peerId)) {
                                Log.i(TAG, "${it.peerName} came back too late")
                                runCatching { it.send(Message.Bye) }
                                return@use
                            }
                            stoppedId = null
                            current?.cancelAndJoin()
                            // Keeps the last picture up if it's the same sender coming back.
                            if (it.isResuming && playing != null) state.update { old -> old.copy(lost = true) }
                            else state.value = ReceiverState()
                            current = coroutineContext.job
                        }
                        show(it)
                    }
                }
            }
        }
        try {
            awaitCancellation()
        } finally {
            stopAnnouncing()
            server.close() // Unblocks accept.
        }
    }

    /** Keeps trying, in case another app is using the port for a moment. */
    private suspend fun openServer(): SignalingServer {
        Sharing.listening.first { !it }
        while (true) {
            try {
                return SignalingServer(thisDevice(context, DeviceLimits.receiving(context)))
                    .also { state.value = ReceiverState() }
            } catch (e: IOException) {
                Log.w(TAG, "Could not open the port", e)
                state.value = ReceiverState(error = "Another app is using this app's connection. Retrying…")
                delay(2000)
            }
        }
    }

    /** Checks that a sender is paired and wants to cast, and not to send text or files, showing a PIN if it has to pair first. */
    private suspend fun letIn(sender: SignalingConnection): Boolean = coroutineScope {
        var showing: PairingRequest? = null
        val check = async {
            runCatching {
                sender.authenticateSender { pin ->
                    val request = PairingRequest(sender.peerName, pin)
                    val shown = showing
                    val before = state.getAndUpdate {
                        if (it.sender == null && it.pairing === shown) it.copy(pairing = request) else it
                    }
                    when {
                        before.sender != null -> "Another cast is playing. Stop it, then pair."
                        before.pairing !== shown -> "Another device is pairing. Try again in a moment."
                        else -> null.also { showing = request }
                    }
                }
                PairingStore(context).met(sender)
                val other = sender.awaitCast()
                if (other != null && !isTv(context)) Sharing.serve(context, sender, other)
                other == null
            }.onFailure { Log.w(TAG, "Not let in: ${it.message}") }.getOrDefault(false)
        }
        try {
            check.await()
        } finally {
            if (!check.isCompleted) sender.close() // Unblocks the check.
            showing?.let { mine -> state.update { if (it.pairing === mine) it.copy(pairing = null) else it } }
        }
    }

    private suspend fun show(signaling: SignalingConnection) {
        val session = Session(signaling)
        val ended = session.ended
        var video: VideoTrack? = null
        val peer = Rtc.factory(context).createPeerConnection(Rtc.config(), PeerObserver(
            onCandidate = { runCatching { signaling.send(it) } },
            onState = {
                Log.i(TAG, "Connection: $it")
                when (it) {
                    PeerConnectionState.CONNECTED -> state.update { it.copy(sender = signaling.peerName, lost = false) }
                    PeerConnectionState.DISCONNECTED -> state.update { it.copy(lost = true) }
                    PeerConnectionState.FAILED -> ended.complete(true)
                    else -> Unit
                }
            },
            onVideo = { video = it; it.addSink(toScreen) },
        )) ?: return

        this.session = session
        try {
            val lost = coroutineScope {
                launch {
                    val byeSaid = runCatching {
                        while (true) {
                            when (val message = signaling.receive()) {
                                is Message.Offer -> {
                                    state.update { it.copy(soundOnly = "m=video" !in message.sdp) }
                                    peer.setRemote(SessionDescription.Type.OFFER, message.sdp)
                                    val answer = peer.answer()
                                        .let { SessionDescription(it.type, askForStereo(it.description)) }
                                    signaling.send(Message.Answer(answer.description))
                                    peer.setLocal(answer)
                                }
                                is Message.Candidate -> peer.addCandidate(message)
                                is Message.Pause -> state.update { it.copy(paused = message.on) }
                                is Message.Bye -> break
                                null -> return@runCatching false
                                else -> Unit
                            }
                        }
                        true
                    }.onFailure { Log.w(TAG, "Sender connection ended", it) }.getOrDefault(false)
                    ended.complete(!byeSaid)
                }
                val stats = launch { reportStats(peer, signaling) }
                try {
                    ended.await()
                } finally {
                    stats.cancel()
                    // After a lost connection, silence tells the sender that it may come back.
                    val isLost = ended.isCompleted && ended.getCompleted()
                    if (!isLost) runCatching { signaling.send(Message.Bye) }
                    signaling.close() // Unblocks the read loop above.
                }
            }
            if (lost && state.value.sender != null) {
                state.update { it.copy(lost = true) }
                // A bit longer than a phone keeps trying, as this side may notice first.
                val wait = if (state.value.soundOnly) SOUND_WAIT_MS else RECONNECT_MS + 15_000
                withTimeoutOrNull(wait) { session.stoppedHere.await() }
            }
            state.value = ReceiverState()
        } finally {
            this.session = null
            video?.removeSink(toScreen)
            peer.dispose()
        }
    }

    private suspend fun reportStats(peer: PeerConnection, signaling: SignalingConnection) {
        val reader = StatsReader()
        while (true) {
            delay(1000)
            peer.getStats { report ->
                reader.read(report)?.let { line ->
                    Log.i(TAG, line)
                    state.update { it.copy(stats = line) }
                    runCatching { signaling.send(Message.Playback(reader.fps)) }
                }
            }
        }
    }

    companion object {
        private const val TAG = "Screencast"

        /** This device's addresses on the local network. */
        fun localAddresses(): List<String> = NetworkInterface.getNetworkInterfaces().asSequence()
            .filter { it.isUp && !it.isLoopback }
            .flatMap { it.inetAddresses.asSequence() }
            .filterIsInstance<Inet4Address>()
            .filter { it.isSiteLocalAddress }
            .mapNotNull { it.hostAddress }
            .toList()
    }
}
