package dev.screencast.app

import android.content.Context
import android.media.AudioAttributes
import android.media.AudioRecord
import dev.screencast.core.Message
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.delay
import kotlinx.coroutines.withTimeoutOrNull
import org.webrtc.DataChannel
import org.webrtc.DefaultVideoEncoderFactory
import org.webrtc.EglBase
import org.webrtc.IceCandidate
import org.webrtc.MediaConstraints
import org.webrtc.MediaStream
import org.webrtc.PeerConnection
import org.webrtc.PeerConnectionFactory
import org.webrtc.RtpTransceiver
import org.webrtc.SdpObserver
import org.webrtc.SessionDescription
import org.webrtc.VideoTrack
import org.webrtc.audio.JavaAudioDeviceModule

/** The parts of WebRTC that sending and receiving share. */
object Rtc {
    val egl: EglBase by lazy { EglBase.create() }

    const val SAMPLE_RATE = 48_000

    private var sharedFactory: PeerConnectionFactory? = null
    private lateinit var audio: JavaAudioDeviceModule

    @Synchronized
    fun factory(context: Context): PeerConnectionFactory = sharedFactory ?: run {
        PeerConnectionFactory.initialize(
            PeerConnectionFactory.InitializationOptions.builder(context.applicationContext)
                .createInitializationOptions()
        )
        audio = JavaAudioDeviceModule.builder(context.applicationContext)
            .setSampleRate(SAMPLE_RATE)
            .setUseStereoInput(true)
            .setUseStereoOutput(true)
            .setUseLowLatency(!isTv(context)) // Untested on TVs, where the picture is just as late anyway.
            .setUseHardwareAcousticEchoCanceler(false)
            .setUseHardwareNoiseSuppressor(false)
            .setAudioAttributes(
                AudioAttributes.Builder()
                    .setUsage(AudioAttributes.USAGE_MEDIA)
                    .setContentType(AudioAttributes.CONTENT_TYPE_MOVIE)
                    .build()
            )
            .createAudioDeviceModule()
        PeerConnectionFactory.builder()
            .setAudioDeviceModule(audio)
            .setVideoEncoderFactory(DefaultVideoEncoderFactory(egl.eglBaseContext, true, true))
            .setVideoDecoderFactory(DecoderFactory(egl.eglBaseContext))
            .createPeerConnectionFactory()
            .also { sharedFactory = it }
    }

    /**
     * Swaps WebRTC's microphone recorder, prepared but not yet started, for [recorder].
     * WebRTC has no public way to do this, and prepares its recorder on its own thread, so this waits for it.
     */
    suspend fun replaceRecorder(peer: PeerConnection, recorder: AudioRecord) {
        val input = JavaAudioDeviceModule::class.java.getField("audioInput").get(audio)!!
        val field = input.javaClass.getDeclaredField("audioRecord").apply { isAccessible = true }
        val microphone = withTimeoutOrNull(3000) {
            while (field.get(input) == null) delay(20)
            peer.setAudioRecording(false) // Runs on that thread too, so once it returns, preparing has finished.
            field.get(input) as AudioRecord?
        }
        if (microphone == null) {
            recorder.release()
            error("WebRTC did not prepare a recorder")
        }
        if (microphone.recordingState != AudioRecord.RECORDSTATE_STOPPED) {
            recorder.release()
            error("WebRTC started the microphone, so sound was turned off")
        }
        field.set(input, recorder)
        microphone.release()
    }

    /** No STUN or TURN servers: both devices are on the same network, so nothing leaves it. */
    fun config() = PeerConnection.RTCConfiguration(emptyList()).apply {
        sdpSemantics = PeerConnection.SdpSemantics.UNIFIED_PLAN
    }
}

/** Callbacks arrive on a WebRTC thread, so they must not block or dispose anything. */
class PeerObserver(
    private val onCandidate: (Message.Candidate) -> Unit,
    private val onState: (PeerConnection.PeerConnectionState) -> Unit,
    private val onVideo: (VideoTrack) -> Unit = {},
) : PeerConnection.Observer {
    override fun onIceCandidate(c: IceCandidate) = onCandidate(Message.Candidate(c.sdpMid, c.sdpMLineIndex, c.sdp))
    override fun onConnectionChange(state: PeerConnection.PeerConnectionState) = onState(state)
    override fun onTrack(transceiver: RtpTransceiver) {
        (transceiver.receiver.track() as? VideoTrack)?.let(onVideo)
    }

    override fun onSignalingChange(state: PeerConnection.SignalingState) = Unit
    override fun onIceConnectionChange(state: PeerConnection.IceConnectionState) = Unit
    override fun onIceConnectionReceivingChange(receiving: Boolean) = Unit
    override fun onIceGatheringChange(state: PeerConnection.IceGatheringState) = Unit
    override fun onIceCandidatesRemoved(candidates: Array<out IceCandidate>) = Unit
    override fun onAddStream(stream: MediaStream) = Unit
    override fun onRemoveStream(stream: MediaStream) = Unit
    override fun onDataChannel(channel: DataChannel) = Unit
    override fun onRenegotiationNeeded() = Unit
}

fun PeerConnection.addCandidate(c: Message.Candidate) = addIceCandidate(IceCandidate(c.mid, c.index, c.candidate))

suspend fun PeerConnection.offer() = sdp { createOffer(it, MediaConstraints()) }!!
suspend fun PeerConnection.answer() = sdp { createAnswer(it, MediaConstraints()) }!!
suspend fun PeerConnection.setLocal(description: SessionDescription) { sdp { setLocalDescription(it, description) } }
suspend fun PeerConnection.setRemote(type: SessionDescription.Type, text: String) {
    sdp { setRemoteDescription(it, SessionDescription(type, text)) }
}

private suspend fun sdp(start: (SdpObserver) -> Unit): SessionDescription? {
    val result = CompletableDeferred<SessionDescription?>()
    start(object : SdpObserver {
        override fun onCreateSuccess(description: SessionDescription) { result.complete(description) }
        override fun onSetSuccess() { result.complete(null) }
        override fun onCreateFailure(error: String?) { result.completeExceptionally(IllegalStateException(error)) }
        override fun onSetFailure(error: String?) { result.completeExceptionally(IllegalStateException(error)) }
    })
    return result.await()
}
