package dev.screencast.app

import android.Manifest
import android.content.ContentResolver
import android.content.ContentValues
import android.content.Context
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.provider.DocumentsContract
import android.provider.MediaStore
import android.provider.OpenableColumns
import android.webkit.MimeTypeMap
import androidx.annotation.RequiresApi
import dev.screencast.core.Inbox
import dev.screencast.core.Incoming
import dev.screencast.core.Listed
import dev.screencast.core.LocalException
import dev.screencast.core.Outgoing
import dev.screencast.core.canLeaveOutDetails
import dev.screencast.core.copyWithoutDetails
import dev.screencast.core.safePath
import java.io.File
import java.io.InputStream
import java.io.OutputStream

/** Saves received files in Downloads. Android itself adds a number if there is one with that name already. */
class Downloads(context: Context) : Inbox {
    private val files = context.applicationContext.contentResolver
    private var now: Uri? = null
    private var first: Uri? = null

    @RequiresApi(29)
    override fun start(file: Listed): OutputStream {
        val path = safePath(file.path)
        val ending = path.last().substringAfterLast('.', "").lowercase()
        val values = ContentValues().apply {
            put(MediaStore.MediaColumns.DISPLAY_NAME, path.last())
            put(MediaStore.MediaColumns.MIME_TYPE, MimeTypeMap.getSingleton().getMimeTypeFromExtension(ending) ?: "application/octet-stream")
            put(MediaStore.MediaColumns.RELATIVE_PATH, (listOf(Environment.DIRECTORY_DOWNLOADS) + path.dropLast(1)).joinToString("/"))
            // Hides it from other apps until it's complete. Android removes what stays like this for a week.
            put(MediaStore.MediaColumns.IS_PENDING, 1)
        }
        val uri = files.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values) ?: error("Android refused it.")
        now = uri
        return files.openOutputStream(uri) ?: error("Android refused it.")
    }

    @RequiresApi(29)
    override fun finish() {
        val uri = now ?: return
        files.update(uri, ContentValues().apply { put(MediaStore.MediaColumns.IS_PENDING, 0) }, null, null)
        if (first == null) first = uri
        now = null
    }

    override fun discard() {
        now?.let { files.delete(it, null, null) }
        now = null
    }

    companion object {
        fun freeSpace(): Long = Environment.getExternalStorageDirectory().usableSpace

        /** The first file that was saved. */
        fun first(incoming: Incoming): Uri? = (incoming.inbox as? Downloads)?.first
    }
}

/** Files that other apps share. */
object SharedFiles {
    /** The setting for leaving out the details of photos. */
    const val LEAVE_OUT = "leaveOutDetails"

    private fun folder(context: Context) = File(context.cacheDir, "sharing")

    fun type(context: Context, uri: Uri): String = runCatching { context.contentResolver.getType(uri) }.getOrNull().orEmpty()

    /** How many photos and videos have details that can't be left out. */
    fun cannotClean(context: Context, uris: List<Uri>): Int = uris.map { type(context, it) }
        .count { (it.startsWith("image/") || it.startsWith("video/")) && !canLeaveOutDetails(it) }

    /** Whether Android removes the location unless the user allows it to be read. */
    fun needsLocationPermission(context: Context, uris: List<Uri>): Boolean = Build.VERSION.SDK_INT >= 29 &&
        uris.any { it.authority == MediaStore.AUTHORITY && type(context, it).startsWith("image/") } && !canReadLocation(context)

    private fun canReadLocation(context: Context) = Build.VERSION.SDK_INT < 29 ||
        context.checkSelfPermission(Manifest.permission.ACCESS_MEDIA_LOCATION) == PackageManager.PERMISSION_GRANTED

    private fun about(context: Context, uri: Uri): Pair<String, Long> = runCatching {
        context.contentResolver.query(uri, null, null, null, null)?.use { row ->
            if (!row.moveToFirst()) return@use null
            fun column(name: String) = row.getColumnIndex(name).takeIf { it >= 0 && !row.isNull(it) }
            val name = column(OpenableColumns.DISPLAY_NAME)?.let(row::getString)
            val changed = column(DocumentsContract.Document.COLUMN_LAST_MODIFIED)?.let(row::getLong)
                ?: column(MediaStore.MediaColumns.DATE_MODIFIED)?.let { row.getLong(it) * 1000 }
            name?.let { it to (changed ?: 0L) }
        }
    }.getOrNull() ?: ((uri.lastPathSegment?.substringAfterLast('/') ?: "file") to 0L)

    /** Gets them ready for sending. [id] is of the item, for [tidy]. */
    fun prepare(context: Context, id: String, uris: List<Uri>, leaveOut: Boolean): List<Outgoing> {
        val used = mutableSetOf<String>()
        return uris.mapIndexed { number, uri ->
            val (given, changed) = about(context, uri)
            val simple = safePath(given.replace('/', '_')).last()
            // Two from different places can have the same name.
            val name = generateSequence(1) { it + 1 }.map { numbered(simple, it) }.first(used::add)
            try {
                prepare(context, File(folder(context), "$id-$number"), uri, name, changed.coerceAtLeast(0), leaveOut)
            } catch (e: LocalException) {
                throw e
            } catch (e: Exception) { // Other apps provide them, and anything can go wrong there.
                throw LocalException("$name could not be read: ${e.message}", "")
            }
        }
    }

    private fun prepare(context: Context, copy: File, uri: Uri, name: String, changed: Long, leaveOut: Boolean): Outgoing {
        val files = context.contentResolver
        if (leaveOut && canLeaveOutDetails(type(context, uri))) {
            val cleaned = runCatching {
                copy.parentFile?.mkdirs()
                open(files, uri).use { from -> copy.outputStream().buffered().use { copyWithoutDetails(from, it) } }
            }.getOrDefault(false)
            if (!cleaned) throw LocalException("The details of $name could not be left out, so it wasn't sent.", "")
            return Outgoing(Listed(name, copy.length(), changed)) { copy.inputStream() }
        }
        val source = if (leaveOut) uri else withLocation(context, uri)
        val size = files.openFileDescriptor(source, "r")?.use { it.statSize } ?: -1
        if (size >= 0) return Outgoing(Listed(name, size, changed)) { open(files, source) }
        // It doesn't say how long it is, and may not be readable twice.
        copy.parentFile?.mkdirs()
        open(files, source).use { from -> copy.outputStream().use { from.copyTo(it) } }
        return Outgoing(Listed(name, copy.length(), changed)) { copy.inputStream() }
    }

    private fun open(files: ContentResolver, uri: Uri): InputStream = files.openInputStream(uri) ?: error("It isn't there.")

    /** Android removes the location from photos, unless an app asks for the original and may have it. */
    private fun withLocation(context: Context, uri: Uri): Uri {
        if (Build.VERSION.SDK_INT < 29 || uri.authority != MediaStore.AUTHORITY || !canReadLocation(context)) return uri
        return runCatching {
            MediaStore.setRequireOriginal(uri).also { context.contentResolver.openFileDescriptor(it, "r")!!.close() }
        }.getOrDefault(uri)
    }

    private fun numbered(name: String, number: Int): String {
        if (number == 1) return name
        val dot = name.lastIndexOf('.').takeIf { it > 0 } ?: name.length
        return "${name.take(dot)} ($number)${name.drop(dot)}"
    }

    /** Removes the copies that were made for sending an item. */
    fun tidy(context: Context, id: String) {
        folder(context).listFiles()?.filter { it.name.startsWith("$id-") }?.forEach { it.delete() }
    }

    /** Removes copies that are left from when the app was ended. */
    fun tidy(context: Context, before: Long) {
        folder(context).listFiles()?.filter { it.lastModified() < before }?.forEach { it.delete() }
    }
}
