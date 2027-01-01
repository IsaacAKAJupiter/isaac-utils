package dev.screencast.app

import android.hardware.display.DisplayManager
import android.hardware.display.VirtualDisplay
import android.media.projection.MediaProjection
import android.view.Surface
import dev.screencast.core.VideoSize
import org.webrtc.SurfaceTextureHelper
import org.webrtc.VideoFrame
import org.webrtc.VideoSource

private const val FIRST_REPEAT_MS = 25L
private const val REPEAT_MS = 250L

/**
 * Feeds the screen into WebRTC.
 *
 * WebRTC's own ScreenCapturerAndroid makes a new virtual display when the screen rotates, which
 * Android 14+ forbids. This one resizes the display it already has.
 */
class ScreenCapturer(private val projection: MediaProjection, private val source: VideoSource) {
    private val textures = SurfaceTextureHelper.create("ScreenCapture", Rtc.egl.eglBaseContext)
    private var display: VirtualDisplay? = null
    private var surface: Surface? = null
    private var screen: VideoSize? = null
    private var longSide = 0
    private var size: VideoSize? = null

    /**
     * Android only draws a frame when the screen changes. Once it stops changing, the last frame is repeated:
     * quickly the first time, because some decoders hold a frame until the next one arrives, then slowly, so a
     * still picture sharpens.
     */
    private val repeatFrame = Runnable { textures.forceFrame() }
    private var lastCaptured = 0L

    private fun onFrame(frame: VideoFrame) {
        // A repeated frame keeps its old timestamp, and WebRTC drops those, so stamp each one afresh.
        source.capturerObserver.onFrameCaptured(VideoFrame(frame.buffer, frame.rotation, System.nanoTime()))
        val isRepeat = frame.timestampNs == lastCaptured
        lastCaptured = frame.timestampNs
        textures.handler.removeCallbacks(repeatFrame)
        textures.handler.postDelayed(repeatFrame, if (isRepeat) REPEAT_MS else FIRST_REPEAT_MS)
    }

    /** Starts capturing, or changes the size if already started. */
    @Synchronized
    fun start(currentScreen: VideoSize, longSide: Int) {
        this.longSide = longSide
        if (display != null) return fit()
        val fitted = (screen ?: currentScreen.also { screen = it }).fitWithin(longSide)
        size = fitted
        textures.setTextureSize(fitted.width, fitted.height)
        source.capturerObserver.onCapturerStarted(true)
        textures.startListening(::onFrame)
        surface = Surface(textures.surfaceTexture)
        display = projection.createVirtualDisplay(
            "Screencast", fitted.width, fitted.height, 320,
            DisplayManager.VIRTUAL_DISPLAY_FLAG_AUTO_MIRROR, surface, null, null,
        )
    }

    @Synchronized
    fun resize(screen: VideoSize) {
        this.screen = screen
        fit()
    }

    private fun fit() {
        val current = display ?: return
        val fitted = screen?.fitWithin(longSide) ?: return
        if (fitted == size) return
        size = fitted
        textures.setTextureSize(fitted.width, fitted.height)
        current.resize(fitted.width, fitted.height, 320)
    }

    @Synchronized
    fun stop() {
        textures.stopListening()
        textures.handler.removeCallbacks(repeatFrame)
        source.capturerObserver.onCapturerStopped()
        display?.release()
        display = null
        surface?.release()
        textures.dispose()
    }
}
