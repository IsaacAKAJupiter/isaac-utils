package dev.screencast.core

import java.io.Closeable
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.security.MessageDigest
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import kotlin.concurrent.thread

/** How long the other side may say nothing before the connection counts as lost. */
private const val PATIENCE_MS = 15_000
private const val SAY_SOMETHING_EVERY_MS = 4_000L
private const val BLOCK = 256 * 1024
private const val MAX_TEXT = 1_000_000

/** Something went wrong on this device. The message is for this user, and [there] for the other one. */
class LocalException(message: String, val there: String) : IOException(message)

/** The other device ended it, and says why. */
class EndedException(reason: String) : IOException(reason)

/** The user stopped it on this device. */
class StoppedException : IOException("Cancelled")

/** Whether it's worth trying again, as only the connection broke. */
fun isLostConnection(e: Throwable): Boolean =
    e is IOException && e !is RejectedException && e !is LocalException && e !is EndedException && e !is StoppedException

/** A file to send. [open] is called again if the connection breaks. */
class Outgoing(val listed: Listed, val open: () -> InputStream)

/** Where received files go. */
interface Inbox {
    /** Starts a file, which isn't visible to the user before [finish]. */
    fun start(file: Listed): OutputStream
    fun finish()
    /** Removes the file that was started and didn't finish. */
    fun discard()
}

/** Files that are being received. It outlasts a connection, so that the next one can carry on. */
class Incoming(val offer: Message.Files, val inbox: Inbox) : Closeable {
    internal var complete = 0
        private set
    internal var partial = 0L
        private set
    private var out: OutputStream? = null
    private val hash = MessageDigest.getInstance("SHA-256")

    val done: Long get() = offer.files.take(complete).sumOf { it.size } + partial

    internal fun write(bytes: ByteArray) {
        val out = out ?: inbox.start(offer.files[complete]).also { out = it }
        out.write(bytes)
        hash.update(bytes)
        partial += bytes.size
    }

    /** Returns false if the file was damaged on the way. */
    internal fun finish(expected: String): Boolean {
        write(ByteArray(0)) // An empty file has no data that would start it.
        if (hash.digest().toHex() != expected) return false
        out?.close()
        out = null
        inbox.finish()
        complete++
        partial = 0
        return true
    }

    /** Gives up on what isn't complete. */
    override fun close() {
        val unfinished = out ?: return
        out = null
        runCatching { unfinished.close() }
        runCatching { inbox.discard() }
    }
}

/** Keeps telling the other side that this one is still there, until it's closed. */
private class Talker(connection: SignalingConnection) : Closeable {
    private val thread = thread(isDaemon = true, name = "still here") {
        runCatching {
            while (true) {
                Thread.sleep(SAY_SOMETHING_EVERY_MS)
                connection.send(Message.StillHere)
            }
        }
    }

    override fun close() = thread.interrupt()
}

/** Returns once the other device has the text. */
fun SignalingConnection.sendText(id: String, text: String) {
    if (CAN_TEXT !in peerCan) throw RejectedException("$peerName can't receive text.")
    if (text.length > MAX_TEXT) throw LocalException("That's too long to send as text.", "")
    send(Message.Text(id, text))
    while (true) {
        val reply = receive(PATIENCE_MS) ?: throw IOException("It didn't confirm")
        if (reply == Message.Received(id)) return
    }
}

/**
 * Returns once the other device has saved all files. [progress] gets how many bytes are there so far, for the first time
 * once the other side has accepted.
 */
fun SignalingConnection.sendFiles(
    id: String,
    files: List<Outgoing>,
    me: String,
    isStopped: () -> Boolean = { false },
    picture: Boolean = false,
    progress: (Long) -> Unit = {},
) {
    if ((if (picture) CAN_PICTURES else CAN_FILES) !in peerCan) {
        throw RejectedException("$peerName can't receive ${if (picture) "pictures" else "files"}.")
    }
    // Read all the time, so that it's noticed when the other side ends it or is gone.
    val heard = LinkedBlockingQueue<Result<Message>>()
    val reader = thread(isDaemon = true, name = "sharing") {
        try {
            while (true) heard.put(Result.success(receive(PATIENCE_MS) ?: throw IOException("The connection ended")))
        } catch (e: Exception) {
            heard.put(Result.failure(e))
            close() // Frees the other thread if it's stuck in sending.
        }
    }
    fun hear(wait: Long): Message? {
        val message = heard.poll(wait, TimeUnit.MILLISECONDS)?.getOrThrow()
        if (message is Message.Ended) throw EndedException(message.reason)
        return message
    }
    fun checkStopped() { if (isStopped()) throw StoppedException() }
    fun <T : Any> await(wanted: (Message) -> T?): T {
        while (true) {
            checkStopped()
            hear(200)?.let(wanted)?.let { return it }
        }
    }
    fun transfer() {
        send(Message.Files(id, files.map { it.listed }, picture = picture))
        // It may have everything already, if the connection broke before this side heard that.
        val accepted = await { message ->
            message.takeIf { it is Message.Accepted && it.id == id || it == Message.Received(id) }
        } as? Message.Accepted ?: return
        if (accepted.complete !in 0..files.size) throw IOException("It says that it has more than there is")
        var skip = accepted.partial
        var sent = files.take(accepted.complete).sumOf { it.listed.size } + skip
        progress(sent)
        val block = ByteArray(BLOCK)
        for (file in files.drop(accepted.complete)) {
            val name = file.listed.path
            fun <T> reading(read: () -> T): T = try {
                read()
            } catch (e: Exception) { // Other apps provide the files, and anything can go wrong there.
                throw LocalException("$name could not be read.", "$me could not read $name.")
            }
            val hash = MessageDigest.getInstance("SHA-256")
            var left = file.listed.size
            reading(file.open).use { input ->
                while (left > 0) {
                    checkStopped()
                    while (hear(0) != null) { /* Only what ends it matters here. */ }
                    val got = reading { input.read(block, 0, minOf(left, BLOCK.toLong()).toInt()) }
                    if (got <= 0) "$name changed while it was sent.".let { throw LocalException(it, it) }
                    hash.update(block, 0, got)
                    left -= got
                    // What is there already only counts for the checksum.
                    val skipped = minOf(skip, got.toLong()).toInt()
                    skip -= skipped
                    if (skipped < got) {
                        sendData(block, skipped, got)
                        sent += got - skipped
                        progress(sent)
                    }
                }
                if (skip > 0) throw IOException("It says that it has more than there is")
                if (reading { input.read() } != -1) "$name changed while it was sent.".let { throw LocalException(it, it) }
            }
            send(Message.FileEnd(hash.digest().toHex()))
        }
        await { it.takeIf { it == Message.Received(id) } }
    }
    try {
        Talker(this).use { transfer() }
    } catch (e: LocalException) {
        tellEnd(id, e.there)
        throw e
    } catch (e: StoppedException) {
        tellEnd(id, "$me cancelled it.")
        throw e
    } catch (e: IOException) {
        // Sending fails as well when the other side ended it, and that says why.
        reader.join(1_000)
        while (true) {
            val last = heard.poll()?.getOrNull() ?: break
            if (last is Message.Ended) throw EndedException(last.reason)
        }
        throw e
    }
}

/**
 * Saves files that the other device offered, and returns once they're all there. Only then call [confirm]. While
 * [isAccepted] says no, it waits for the user.
 */
fun SignalingConnection.receiveFiles(
    incoming: Incoming,
    me: String,
    isAccepted: () -> Boolean,
    isStopped: () -> Boolean = { false },
    progress: (Long) -> Unit = {},
) {
    val offer = incoming.offer
    fun <T> saving(save: () -> T): T = try {
        save()
    } catch (e: Exception) { // Android throws all kinds of them here.
        throw LocalException("Could not save it: ${e.message}", "$me could not save it.")
    }
    fun transfer() {
        var heardAt = System.nanoTime()
        while (!isAccepted()) {
            if (isStopped()) throw StoppedException()
            if (hasNews()) {
                val news = next(PATIENCE_MS) ?: throw IOException("The connection ended")
                ((news as? News.Said)?.message as? Message.Ended)?.let { throw EndedException(it.reason) }
                heardAt = System.nanoTime()
            } else {
                if (System.nanoTime() - heardAt > PATIENCE_MS * 1_000_000L) throw IOException("It went silent")
                Thread.sleep(50)
            }
        }
        send(Message.Accepted(offer.id, incoming.complete, incoming.partial))
        progress(incoming.done)
        while (incoming.complete < offer.files.size) {
            if (isStopped()) throw StoppedException()
            val file = offer.files[incoming.complete]
            val left = file.size - incoming.partial
            when (val news = next(PATIENCE_MS) ?: throw IOException("The connection ended")) {
                is News.Data -> {
                    if (news.bytes.size > left) throw IOException("It sent more than it said")
                    saving { incoming.write(news.bytes) }
                    progress(incoming.done)
                }
                is News.Said -> when (val message = news.message) {
                    is Message.FileEnd -> {
                        if (left != 0L) throw IOException("It sent less than it said")
                        if (!saving { incoming.finish(message.hash) }) {
                            "${file.path} was damaged on the way.".let { throw LocalException(it, it) }
                        }
                    }
                    is Message.Ended -> throw EndedException(message.reason)
                    else -> Unit
                }
            }
        }
    }
    try {
        Talker(this).use { transfer() }
    } catch (e: LocalException) {
        tellEnd(offer.id, e.there)
        throw e
    } catch (e: StoppedException) {
        tellEnd(offer.id, "$me cancelled it.")
        throw e
    }
}

/** Says that an item arrived. The sender forgets about it then. */
fun SignalingConnection.confirm(id: String) = send(Message.Received(id))

/** Blocks for the next thing that a paired device says. Returns null if it hung up, or says nothing for a while. */
fun SignalingConnection.awaitNext(): Message? = runCatching { receive(PATIENCE_MS) }.getOrNull()

/** Tells the other side why it ends here. */
fun SignalingConnection.tellEnd(id: String, reason: String) {
    runCatching { send(Message.Ended(id, reason)) }
    hangUp()
}

/** The names of the folders and the file, without anything that could lead out of the chosen folder. */
fun safePath(path: String): List<String> = path.split('/', '\\').map { part ->
    val name = part.map { if (it.isISOControl() || it in ":*?\"<>|") '_' else it }.joinToString("").trim().trimEnd('.')
    shortened(name).ifEmpty { "_" }
}

/** Leaves room for a number, as names can have 255 bytes. Keeps the ending. */
private fun shortened(name: String): String {
    val end = name.substringAfterLast('.', "").takeIf { it.length in 1..10 }?.let { ".$it" }.orEmpty()
    var start = name.removeSuffix(end)
    while ((start + end).toByteArray().size > 200) {
        start = start.dropLast(if (start.length > 1 && start[start.length - 2].isHighSurrogate()) 2 else 1)
    }
    return start + end
}
