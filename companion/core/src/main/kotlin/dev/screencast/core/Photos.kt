package dev.screencast.core

import java.io.ByteArrayOutputStream
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream

/**
 * Copies a photo without the details that cameras and editors put in, such as the place and time. The picture itself stays
 * exactly the same. Returns false if this kind of file isn't supported, and then what was written is of no use.
 */
fun copyWithoutDetails(from: InputStream, to: OutputStream): Boolean {
    val input = from.buffered()
    val head = input.readUpTo(2)
    if (head.contentEquals(bytes(0xff, 0xd8))) return true.also { copyJpeg(input, to) }
    val start = head + input.readUpTo(6)
    if (start.contentEquals(bytes(0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a))) {
        to.write(start)
        return true.also { copyPng(input, to) }
    }
    return false
}

private fun bytes(vararg values: Int) = ByteArray(values.size) { values[it].toByte() }

private fun InputStream.readUpTo(count: Int): ByteArray {
    val data = ByteArray(count)
    var got = 0
    while (got < count) got += read(data, got, count - got).also { if (it < 0) return data.copyOf(got) }
    return data
}

private fun InputStream.readAll(count: Int): ByteArray =
    readUpTo(count).also { if (it.size < count) throw IOException("The photo ends too early") }

private fun InputStream.readOne(): Int = read().also { if (it < 0) throw IOException("The photo ends too early") }

/** Ends at the end of the picture, as phones also put a short video or another version after it. */
private fun copyJpeg(input: InputStream, out: OutputStream) {
    out.write(bytes(0xff, 0xd8))
    var marker = nextMarker(input)
    while (true) {
        if (marker == 0xd9) return out.write(bytes(0xff, 0xd9))
        if (marker == 0x01 || marker in 0xd0..0xd7) { // These have no content.
            out.write(bytes(0xff, marker))
            marker = nextMarker(input)
            continue
        }
        val length = input.readAll(2)
        val size = (length[0].toInt() and 0xff shl 8) + (length[1].toInt() and 0xff)
        if (size < 2) throw IOException("The photo is damaged")
        val content = input.readAll(size - 2)
        val kept = when (marker) {
            0xe1 -> orientation(content)?.let(::onlyOrientation)
            // Colours are in APP2, but so is where to find other versions of the picture.
            0xe2 -> content.takeIf { it.startsWith("ICC_PROFILE\u0000") }
            // APP0 and APP14 say how to read the colours.
            in 0xe3..0xed, 0xef, 0xfe -> null
            else -> content
        }
        if (kept != null) {
            out.write(bytes(0xff, marker, kept.size + 2 shr 8, kept.size + 2 and 0xff))
            out.write(kept)
        }
        marker = if (marker == 0xda) copyPicture(input, out) else nextMarker(input)
    }
}

private fun nextMarker(input: InputStream): Int {
    if (input.readOne() != 0xff) throw IOException("The photo is damaged")
    while (true) input.readOne().let { if (it != 0xff) return it }
}

/** Copies up to the next marker, and returns that. */
private fun copyPicture(input: InputStream, out: OutputStream): Int {
    while (true) {
        val byte = input.readOne()
        if (byte != 0xff) {
            out.write(byte)
            continue
        }
        var next = input.readOne()
        while (next == 0xff) next = input.readOne()
        // Part of the picture: a real 0xff, or a place to start again after damage.
        if (next != 0 && next !in 0xd0..0xd7) return next
        out.write(0xff)
        out.write(next)
    }
}

private fun ByteArray.startsWith(text: String) =
    size >= text.length && text.indices.all { this[it].toInt() == text[it].code }

private const val EXIF = "Exif\u0000\u0000"

/** Which way is up, from 2 to 8. Without it, photos would arrive on their side. Null if they need no turning. */
private fun orientation(exif: ByteArray): Int? {
    if (!exif.startsWith(EXIF) || exif.size < EXIF.length + 8) return null
    val base = EXIF.length
    val little = exif[base].toInt() == 'I'.code
    fun number(at: Int, count: Int): Int {
        if (at < 0 || at + count > exif.size) return 0
        return (0 until count).fold(0) { all, i ->
            val byte = exif[at + if (little) count - 1 - i else i].toInt() and 0xff
            (all shl 8) or byte
        }
    }
    val list = base + number(base + 4, 4)
    for (i in 0 until number(list, 2)) {
        val entry = list + 2 + i * 12
        if (number(entry, 2) == 0x0112) return number(entry + 8, 2).takeIf { it in 2..8 }
    }
    return null
}

private fun onlyOrientation(value: Int): ByteArray = EXIF.toByteArray() +
    bytes('M'.code, 'M'.code, 0, 42, 0, 0, 0, 8) + // Starts right after this.
    bytes(0, 1, 0x01, 0x12, 0, 3, 0, 0, 0, 1, 0, value, 0, 0) + // One entry, a short number.
    bytes(0, 0, 0, 0)

private val PNG_DETAILS = setOf("eXIf", "tEXt", "zTXt", "iTXt", "tIME")

private fun copyPng(input: InputStream, out: OutputStream) {
    while (true) {
        val head = input.readAll(8)
        val size = (0..3).fold(0L) { all, i -> (all shl 8) or (head[i].toLong() and 0xff) }
        val kind = head.decodeToString(4)
        val skip = kind in PNG_DETAILS
        if (!skip) out.write(head)
        var left = size + 4 // With the checksum.
        while (left > 0) {
            val piece = input.readAll(minOf(left, 64L * 1024).toInt())
            if (!skip) out.write(piece)
            left -= piece.size
        }
        if (kind == "IEND") return
    }
}

/** Whether a photo's details can be left out, going by its type. */
fun canLeaveOutDetails(type: String): Boolean = type in setOf("image/jpeg", "image/jpg", "image/png")

internal fun withoutDetails(photo: ByteArray): ByteArray? =
    ByteArrayOutputStream().also { if (!copyWithoutDetails(photo.inputStream(), it)) return null }.toByteArray()
