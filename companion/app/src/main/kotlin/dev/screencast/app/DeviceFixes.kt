package dev.screencast.app

import android.opengl.GLES11Ext
import android.opengl.GLES20
import android.os.Build
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.FloatBuffer
import org.webrtc.DefaultVideoDecoderFactory
import org.webrtc.EglBase
import org.webrtc.GlRectDrawer
import org.webrtc.GlShader
import org.webrtc.HardwareVideoDecoderFactory
import org.webrtc.PlatformSoftwareVideoDecoderFactory
import org.webrtc.RendererCommon.GlDrawer
import org.webrtc.SoftwareVideoDecoderFactory
import org.webrtc.VideoCodecInfo
import org.webrtc.VideoCodecStatus
import org.webrtc.VideoDecoder
import org.webrtc.VideoDecoderFactory
import org.webrtc.VideoDecoderFallback

/** Decodes in hardware, falling back to software, like WebRTC's own default but with [SteadyDecoder] added. */
class DecoderFactory(egl: EglBase.Context) : VideoDecoderFactory {
    private val default = DefaultVideoDecoderFactory(egl)
    private val hardware = HardwareVideoDecoderFactory(egl)
    private val software = listOf(SoftwareVideoDecoderFactory(), PlatformSoftwareVideoDecoderFactory(egl))

    override fun getSupportedCodecs(): Array<VideoCodecInfo> = default.supportedCodecs

    override fun createDecoder(info: VideoCodecInfo): VideoDecoder? {
        val fast = hardware.createDecoder(info)?.let(::SteadyDecoder)
        val slow = software.firstNotNullOfOrNull { it.createDecoder(info) }
        return if (fast != null && slow != null) VideoDecoderFallback(slow, fast) else fast ?: slow
    }
}

/**
 * Reports a short decode time for every frame.
 *
 * Some decoders, like the Fire Stick's, hold a frame until the next one arrives. While the picture is still,
 * WebRTC mistakes that wait for slow decoding and starts decoding far too early. The decoder can only have one
 * finished frame waiting to be shown, so nearly every new frame was then dropped for the next 10 seconds.
 */
private class SteadyDecoder(private val decoder: VideoDecoder) : VideoDecoder by decoder {
    override fun initDecode(settings: VideoDecoder.Settings, callback: VideoDecoder.Callback): VideoCodecStatus =
        decoder.initDecode(settings) { frame, decodeMs, quality ->
            callback.onDecodedFrame(frame, decodeMs?.coerceAtMost(MAX_REPORTED_MS), quality)
        }

    private companion object {
        const val MAX_REPORTED_MS = 10
    }
}

/** Fire TV devices with this chip swap red and blue when drawing video from their own decoder. */
private val swapsRedAndBlue = Build.HARDWARE == "mt8696"

fun videoDrawer(): GlDrawer = if (swapsRedAndBlue) SwappedColourDrawer() else GlRectDrawer()

/** Reads the decoder's raw colours, which have the two colour channels the wrong way round, and swaps them back. */
private class SwappedColourDrawer(private val normal: GlRectDrawer = GlRectDrawer()) : GlDrawer by normal {
    private var shader: GlShader? = null

    override fun drawOes(
        texture: Int, matrix: FloatArray, frameWidth: Int, frameHeight: Int,
        x: Int, y: Int, width: Int, height: Int,
    ) {
        val shader = shader ?: GlShader(VERTEX, FRAGMENT).also { shader = it }
        shader.useProgram()
        GLES20.glUniform1i(shader.getUniformLocation("tex"), 0)
        GLES20.glUniformMatrix4fv(shader.getUniformLocation("tex_mat"), 1, false, matrix, 0)
        shader.setVertexAttribArray("in_pos", 2, POSITIONS)
        shader.setVertexAttribArray("in_tc", 2, TEXTURE_POSITIONS)
        GLES20.glActiveTexture(GLES20.GL_TEXTURE0)
        GLES20.glBindTexture(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, texture)
        GLES20.glViewport(x, y, width, height)
        GLES20.glDrawArrays(GLES20.GL_TRIANGLE_STRIP, 0, 4)
        GLES20.glBindTexture(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, 0)
    }

    override fun release() {
        shader?.release()
        shader = null
        normal.release()
    }

    private companion object {
        val POSITIONS = floats(-1f, -1f, 1f, -1f, -1f, 1f, 1f, 1f)
        val TEXTURE_POSITIONS = floats(0f, 0f, 1f, 0f, 0f, 1f, 1f, 1f)

        fun floats(vararg values: Float): FloatBuffer =
            ByteBuffer.allocateDirect(values.size * 4).order(ByteOrder.nativeOrder()).asFloatBuffer()
                .apply { put(values); rewind() }

        const val VERTEX = """#version 300 es
in vec4 in_pos;
in vec4 in_tc;
uniform mat4 tex_mat;
out vec2 tc;
void main() {
    gl_Position = in_pos;
    tc = (tex_mat * in_tc).xy;
}
"""
        const val FRAGMENT = """#version 300 es
#extension GL_EXT_YUV_target : require
precision mediump float;
uniform __samplerExternal2DY2YEXT tex;
in vec2 tc;
out vec4 colour;
void main() {
    colour = vec4(yuv_2_rgb(texture(tex, tc).xzy, itu_709), 1.0);
}
"""
    }
}
