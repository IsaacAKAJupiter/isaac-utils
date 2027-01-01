package dev.screencast.app

import android.Manifest
import android.annotation.SuppressLint
import android.content.Context
import android.content.SharedPreferences
import android.content.pm.PackageManager
import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioPlaybackCaptureConfiguration
import android.media.AudioRecord
import android.media.projection.MediaProjection
import android.os.Build
import android.util.Log
import androidx.annotation.RequiresApi
import org.webrtc.PeerConnection
import org.webrtc.RtpSender

/** Sends the sound other apps are playing, and can be switched on and off during a cast. */
class SoundSender(
    private val context: Context,
    private val projection: MediaProjection,
    private val peer: PeerConnection,
    private val sender: RtpSender,
) {
    private var on = false

    /** Only call this once connected. */
    suspend fun set(turnOn: Boolean) {
        // Also covers sound being switched off while reconnecting, when the phone was left muted.
        if (!turnOn) PhoneSpeaker.setMuted(context, false)
        if (turnOn == on) return
        if (turnOn) {
            if (Build.VERSION.SDK_INT < 29 || !canSendSound(context)) return
            // Resuming the stream makes WebRTC prepare a microphone recorder. Holding recording back until that
            // recorder is replaced means the microphone itself is never started. (Adding and removing the track
            // instead would start it straight away.)
            peer.setAudioRecording(false)
            setSending(true)
            try {
                Rtc.replaceRecorder(peer, appSoundRecorder())
            } catch (e: Exception) {
                Log.e("Screencast", "Could not capture sound", e)
                setSending(false)
                return
            }
            peer.setAudioRecording(true)
        } else {
            setSending(false)
        }
        on = turnOn
        if (turnOn) PhoneSpeaker.setMuted(context, true)
    }

    /** Leaves the phone muted, so it doesn't blare out while reconnecting. */
    fun stop() {
        if (on) setSending(false)
        on = false
    }

    private fun setSending(active: Boolean) {
        sender.parameters = sender.parameters.apply { encodings.forEach { it.active = active } }
    }

    @SuppressLint("MissingPermission") // Checked by canSendSound.
    @RequiresApi(29)
    private fun appSoundRecorder(): AudioRecord {
        val capture = AudioPlaybackCaptureConfiguration.Builder(projection)
            .addMatchingUsage(AudioAttributes.USAGE_MEDIA)
            .addMatchingUsage(AudioAttributes.USAGE_GAME)
            .addMatchingUsage(AudioAttributes.USAGE_UNKNOWN)
            .build()
        val format = AudioFormat.Builder()
            .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
            .setSampleRate(Rtc.SAMPLE_RATE)
            .setChannelMask(AudioFormat.CHANNEL_IN_STEREO)
            .build()
        val minimum = AudioRecord.getMinBufferSize(format.sampleRate, format.channelMask, format.encoding)
        return AudioRecord.Builder()
            .setAudioPlaybackCaptureConfig(capture)
            .setAudioFormat(format)
            .setBufferSizeInBytes(minimum * 2)
            .build()
    }

    companion object {
        /** Android 10 was the first version that lets apps capture each other's sound. */
        val supported = Build.VERSION.SDK_INT >= 29

        fun canSendSound(context: Context) = supported &&
            context.checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED
    }
}

/** Keeps the phone quiet while its sound plays on the TV. */
object PhoneSpeaker {
    private const val MUTED = "muted_by_cast"

    fun setMuted(context: Context, mute: Boolean) {
        val audio = context.getSystemService(AudioManager::class.java)
        val settings = settings(context)
        if (mute) {
            if (audio.isStreamMute(AudioManager.STREAM_MUSIC)) return // Already quiet, so leave it that way after.
            settings.edit().putBoolean(MUTED, true).commit()
            audio.adjustStreamVolume(AudioManager.STREAM_MUSIC, AudioManager.ADJUST_MUTE, 0)
        } else if (settings.getBoolean(MUTED, false)) {
            audio.adjustStreamVolume(AudioManager.STREAM_MUSIC, AudioManager.ADJUST_UNMUTE, 0)
            settings.edit().putBoolean(MUTED, false).apply()
        }
    }
}

fun settings(context: Context): SharedPreferences = context.getSharedPreferences("settings", Context.MODE_PRIVATE)
