package dev.screencast.app

import android.content.Context
import android.net.Uri
import android.util.Log
import dev.screencast.core.Address
import dev.screencast.core.CAN_CAST
import dev.screencast.core.CAN_FILES
import dev.screencast.core.CAN_TEXT
import dev.screencast.core.Incoming
import dev.screencast.core.LocalException
import dev.screencast.core.Message
import dev.screencast.core.Outgoing
import dev.screencast.core.RejectedException
import dev.screencast.core.SignalingConnection
import dev.screencast.core.SignalingServer
import dev.screencast.core.StoppedException
import dev.screencast.core.awaitNext
import dev.screencast.core.confirm
import dev.screencast.core.isLostConnection
import dev.screencast.core.randomHex
import dev.screencast.core.receiveFiles
import dev.screencast.core.sendFiles
import dev.screencast.core.sendText
import dev.screencast.core.tellEnd
import java.io.File
import java.io.IOException
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONArray
import org.json.JSONObject

/** Something sent or received. */
data class ShareItem(
    val id: String,
    val device: String,
    val deviceName: String,
    val incoming: Boolean,
    /** Null if it's files. */
    val text: String? = null,
    val names: List<String> = emptyList(),
    val size: Long = 0,
    val done: Long = 0,
    val status: Status = Status.Starting,
    /** Why it failed. */
    val reason: String = "",
    /** The first received file. */
    val saved: Uri? = null,
    /** Kept until it has arrived. */
    val picture: File? = null,
) {
    /** What it's called in a list. */
    val title: String
        get() = text ?: when (names.size) {
            0 -> "Files"
            1 -> names[0]
            else -> "${names[0]} and ${names.size - 1} more"
        }
}

enum class Status {
    /** Looking up what to send, or connecting. */
    Starting,
    /** The other side has to accept it. */
    Waiting,
    /** This user has to accept it. */
    Asking,
    Moving,
    /** The connection broke, and it carries on once the other device is back. */
    Paused,
    Done,
    Failed,
    Cancelled;

    val isFinal: Boolean get() = this >= Done
}

sealed interface SharePairing {
    val device: String
    data class Connecting(override val device: String) : SharePairing
    data class Typing(override val device: String, val lastWasWrong: Boolean) : SharePairing
    data class Showing(override val device: String, val pin: String) : SharePairing
}

/** Exchanges text and files with paired devices. Others can reach this one while something holds it. */
object Sharing {
    private const val TAG = "Screencast"
    private const val MAX_ITEMS = 100
    private const val PROGRESS_EVERY_MS = 250L
    private const val RETRY_MS = 3_000L
    private const val GIVE_UP_MS = 10 * 60_000L
    private const val PIN_TIMEOUT_MS = 120_000L

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    /** Newest first. */
    val items = MutableStateFlow(emptyList<ShareItem>())
    val pairing = MutableStateFlow<SharePairing?>(null)

    /** Why the last pairing failed. */
    val message = MutableStateFlow("")

    /** Goes up when a paired device was added, changed or removed. */
    val devicesChanged = MutableStateFlow(0)

    /** Something arrived that the user should see. */
    val news = MutableStateFlow(false)

    /** Whether it uses the port. */
    val listening = MutableStateFlow(false)

    private val pins = Channel<String>(Channel.CONFLATED)
    private var pairingJob: Job? = null
    @Volatile private var pairingConnection: SignalingConnection? = null

    private val stopped: MutableSet<String> = ConcurrentHashMap.newKeySet()
    private val accepted: MutableSet<String> = ConcurrentHashMap.newKeySet()
    private val busy: MutableSet<String> = ConcurrentHashMap.newKeySet()

    /** Files that arrived halfway, to carry on with. */
    private val halfway = ConcurrentHashMap<String, Incoming>()

    // Being reachable

    private var users = 0
    private var job: Job? = null

    /** Call from the main thread, as with [release]. */
    fun hold(context: Context) {
        if (users++ > 0) return
        val app = context.applicationContext
        restore(app)
        val before = job
        job = scope.launch {
            before?.join()
            Receiving.inUse.collectLatest { if (!it) listen(app) }
        }
    }

    fun release() {
        if (--users == 0) job?.cancel()
    }

    /** Runs until cancelled. */
    private suspend fun listen(context: Context): Unit = coroutineScope {
        listening.value = true
        var server: SignalingServer? = null
        try {
            while (server == null) {
                server = try {
                    SignalingServer(thisDevice(context))
                } catch (e: IOException) {
                    Log.w(TAG, "Could not open the port for sharing", e)
                    delay(1_000)
                    null
                }
            }
            val open = server
            val stopAnnouncing = Discovery.announce(context, open.port, abilities(context) - CAN_CAST)
            try {
                launch { sayHello(context, open.port) }
                launch {
                    while (true) {
                        val caller = open.accept() ?: break
                        // Goes on when the app is left.
                        scope.launch { caller.use { welcome(context, it) } }
                    }
                }
                awaitCancellation()
            } finally {
                stopAnnouncing()
            }
        } finally {
            server?.close() // Unblocks accept.
            listening.value = false
        }
    }

    /** Tells paired devices that this one can be reached now, so that they send what waits for it. */
    suspend fun sayHello(context: Context, port: Int): Unit = coroutineScope {
        PairingStore(context).sharers().forEach { device ->
            val address = device.address ?: return@forEach
            launch {
                runCatching {
                    SignalingConnection.connect(address, thisDevice(context), port).use {
                        if (it.peerId == device.id) it.prove()
                    }
                }
            }
        }
    }

    private fun welcome(context: Context, caller: SignalingConnection) {
        var showing: SharePairing? = null
        try {
            caller.authenticateSender { pin ->
                val next = SharePairing.Showing(caller.peerName, pin)
                if (!pairing.compareAndSet(showing, next)) return@authenticateSender "Another device is pairing. Try again in a moment."
                showing = next
                pairingConnection = caller
                message.value = ""
                news.value = true
                null
            }
        } catch (e: IOException) {
            Log.w(TAG, "Not let in: ${e.message}")
            return
        } finally {
            showing?.let { pairing.compareAndSet(it, null) }
        }
        met(context, caller)
        serve(context, caller, caller.awaitNext() ?: return)
    }

    private fun met(context: Context, connection: SignalingConnection) {
        PairingStore(context).met(connection)
        devicesChanged.update { it + 1 }
    }

    /** Takes what a paired device sends, until it hangs up. */
    fun serve(context: Context, from: SignalingConnection, first: Message) {
        var next: Message? = first
        try {
            while (next != null) {
                when (next) {
                    is Message.Text -> {
                        gotText(context, from, next)
                        from.confirm(next.id)
                    }
                    is Message.AskPicture -> {
                        val problem = Asking.show(context, from.peerId, from.peerName)
                        if (problem != null) return from.tellEnd(next.id, problem)
                        from.confirm(next.id)
                    }
                    is Message.Files -> if (!gotFiles(context, from, next)) return
                    is Message.Cast -> return // Only on the receive screen.
                    else -> Unit
                }
                next = from.awaitNext()
            }
        } catch (e: IOException) {
            Log.i(TAG, "A device that was sending is gone: ${e.message}")
        }
    }

    // Receiving

    private fun gotText(context: Context, from: SignalingConnection, text: Message.Text) {
        val id = "${from.peerId}:${text.id}"
        // The confirmation may have got lost, so that it was sent again.
        if (items.value.any { it.id == id }) return
        add(ShareItem(id, from.peerId, from.peerName, incoming = true, text = text.text, status = Status.Done))
        keep(context)
        news.value = true
    }

    /** Returns whether the connection can still be used. */
    private fun gotFiles(context: Context, from: SignalingConnection, offer: Message.Files): Boolean {
        val id = "${from.peerId}:${offer.id}"
        val me = deviceName(context)
        // It's the same one again if the connection broke.
        when (items.value.find { it.id == id }?.status) {
            Status.Done -> return true.also { from.confirm(offer.id) }
            Status.Cancelled -> return false.also { from.tellEnd(offer.id, "$me cancelled it.") }
            else -> Unit
        }
        if (CAN_FILES !in abilities(context)) return false.also { from.tellEnd(offer.id, "$me can't receive files.") }
        // The old connection may not have noticed yet that it's broken. The sender tries again in a moment.
        if (!busy.add(id)) return false
        stopped.remove(id)
        val inbox = Downloads(context)
        val before = halfway.remove(id)
        val incoming = if (before?.offer == offer) before else Incoming(offer, inbox).also { before?.close() }
        if (PairingStore(context).device(from.peerId)?.alwaysAccept == true) accepted += id
        val asks = id !in accepted
        val names = (offer.folders + offer.files.map { it.path }).map { it.substringBefore('/') }.distinct()
        add(ShareItem(
            id, from.peerId, from.peerName, incoming = true, names = names, size = offer.size, done = incoming.done,
            status = if (asks) Status.Asking else Status.Moving,
        ))
        if (asks) news.value = true
        try {
            from.receiveFiles(incoming, me, {
                val free = Downloads.freeSpace()
                (id in accepted).also { yes ->
                    if (yes && free < offer.size - incoming.done) throw LocalException("There isn't enough free space.", "$me doesn't have enough free space.")
                }
            }, { id in stopped }, progress(id) { ShareService.start(context) })
            change(id) { it.copy(status = Status.Done, done = it.size, saved = Downloads.first(incoming)) }
            accepted -= id
            // Only now, as this is when the sender forgets about it.
            from.confirm(offer.id)
            return true
        } catch (e: IOException) {
            if (isLostConnection(e) && id !in stopped) {
                Log.i(TAG, "Receiving was interrupted: ${e.message}")
                // Without an answer yet, it asks again next time.
                if (id in accepted) {
                    halfway[id] = incoming
                    change(id) { it.copy(status = Status.Paused) }
                } else items.update { all -> all.filter { it.id != id } }
                return false
            }
            incoming.close()
            accepted -= id
            ended(id, e)
            return false
        } finally {
            busy -= id
        }
    }

    fun accept(id: String) { accepted += id }

    /** Stops sending or receiving something, or doesn't accept it. */
    fun cancel(id: String) {
        stopped += id
        change(id) { it.copy(status = Status.Cancelled) }
        if (id !in busy) halfway.remove(id)?.close()
        items.value.find { it.id == id }?.picture?.delete()
    }

    fun remove(context: Context, id: String) {
        items.value.find { it.id == id && it.status.isFinal }?.picture?.delete()
        items.update { all -> all.filter { it.id != id || !it.status.isFinal } }
        keep(context)
    }

    // Sending

    /** [files] is called in the background, and its errors are shown to the user. */
    fun send(
        context: Context,
        to: KnownDevice,
        text: String? = null,
        files: ((id: String) -> List<Outgoing>)? = null,
        onEnd: () -> Unit = {},
        picture: File? = null,
        id: String = randomHex(8),
    ) {
        val app = context.applicationContext
        add(ShareItem(id, to.id, to.name, incoming = false, text = text, picture = picture))
        scope.launch {
            try {
                val outgoing = files?.invoke(id).orEmpty()
                change(id) { it.copy(names = outgoing.map { f -> f.listed.path }, size = outgoing.sumOf { f -> f.listed.size }) }
                keepTrying(id) {
                    connect(app, to).use { c ->
                        if (text != null) return@use c.sendText(id, text)
                        change(id) { it.copy(status = Status.Waiting) }
                        c.sendFiles(id, outgoing, deviceName(app), { id in stopped }, picture != null, progress(id) {})
                    }
                }
                picture?.delete()
                change(id) { it.copy(status = Status.Done, done = it.size) }
            } catch (e: Exception) {
                if (e is CancellationException) throw e
                ended(id, e)
            } finally {
                onEnd()
            }
        }
    }

    /** Until it worked, or the device was away for too long. */
    private suspend fun keepTrying(id: String, send: suspend () -> Unit) {
        var since = System.nanoTime()
        var done = 0L
        while (true) {
            if (id in stopped) throw StoppedException()
            try {
                return send()
            } catch (e: IOException) {
                if (!isLostConnection(e)) throw e
                Log.i(TAG, "Could not send, and will try again: ${e.message}")
                val now = items.value.find { it.id == id }?.done ?: 0
                if (now > done) since = System.nanoTime()
                done = now
                if (System.nanoTime() - since > GIVE_UP_MS * 1_000_000) throw e
            }
            change(id) { it.copy(status = Status.Paused) }
            delay(RETRY_MS)
        }
    }

    /** Whether a paired device can be reached now. */
    suspend fun isThere(context: Context, device: KnownDevice): Boolean = withContext(Dispatchers.IO) {
        try {
            connect(context, device).close()
            true
        } catch (e: IOException) {
            false
        }
    }

    /** Connects to a paired device, wherever it is now. */
    private suspend fun connect(context: Context, to: KnownDevice): SignalingConnection {
        fun reach(address: Address): SignalingConnection {
            val connection = SignalingConnection.connect(address, thisDevice(context))
            try {
                if (connection.peerId != to.id) throw IOException("Another device has this address now")
                if (!connection.prove()) throw RejectedException("${to.name} isn't paired with this device any more. Pair them again.")
                return connection.also { met(context, it) }
            } catch (e: Exception) {
                connection.close()
                throw e
            }
        }
        val last = PairingStore(context).device(to.id)?.address
        try {
            if (last != null) return reach(last)
        } catch (e: IOException) {
            if (!isLostConnection(e)) throw e
        }
        // It may have a new address since.
        val found = withTimeoutOrNull(5_000) {
            Discovery.announcements(context).map { all -> all.find { it.id == to.id && it.address != last } }.first { it != null }
        }
        return reach(found?.address ?: throw IOException("It isn't there"))
    }

    // Pairing

    fun pair(context: Context, name: String, address: Address) {
        val app = context.applicationContext
        val connecting = SharePairing.Connecting(name)
        if (!pairing.compareAndSet(null, connecting)) return
        message.value = ""
        pins.tryReceive() // One from an earlier try.
        pairingJob = scope.launch {
            try {
                SignalingConnection.connect(address, thisDevice(app)).use { c ->
                    pairingConnection = c
                    if (CAN_FILES !in c.peerCan && CAN_TEXT !in c.peerCan) {
                        throw RejectedException("${c.peerName} can't receive text or files.")
                    }
                    if (!c.prove()) {
                        c.requestPairing()
                        var wrong = false
                        do {
                            pairing.value = SharePairing.Typing(c.peerName, wrong)
                            val pin = withTimeoutOrNull(PIN_TIMEOUT_MS) { pins.receive() }
                                ?: throw RejectedException("Nobody typed the PIN. Pair again to get a new one.")
                            wrong = true
                        } while (!c.tryPin(pin))
                    }
                    met(app, c)
                }
            } catch (e: RejectedException) {
                message.value = e.message.orEmpty()
            } catch (e: IOException) {
                Log.w(TAG, "Could not pair", e)
                if (pairing.value != null) {
                    message.value = "Could not pair with $name. Check that Isaac Utils is open there, on the same network."
                }
            } finally {
                pairing.value = null
            }
        }
    }

    fun typePin(pin: String) { pins.trySend(pin) }

    fun cancelPairing() {
        pairing.value = null
        pairingJob?.cancel()
        scope.launch { runCatching { pairingConnection?.close() } }
    }

    fun forget(context: Context, id: String) {
        PairingStore(context).forget(id)
        Asking.hide(context, id)
        devicesChanged.update { it + 1 }
    }

    fun setAlwaysAccept(context: Context, id: String, on: Boolean) {
        PairingStore(context).setAlwaysAccept(id, on)
        devicesChanged.update { it + 1 }
    }

    // Telling the user

    private fun add(item: ShareItem) = items.update { all ->
        val rest = all.filter { it.id != item.id }
        (listOf(item) + rest).filterIndexed { i, it -> i < MAX_ITEMS || !it.status.isFinal }
    }

    /** Changes an item that hasn't ended yet. */
    private fun change(id: String, edit: (ShareItem) -> ShareItem) = items.update { all ->
        all.map { if (it.id == id && !it.status.isFinal) edit(it) else it }
    }

    private fun ended(id: String, e: Exception) {
        Log.i(TAG, "Sharing ended", e)
        change(id) { item ->
            when {
                e is StoppedException || id in stopped -> item.copy(status = Status.Cancelled)
                isLostConnection(e) -> item.copy(status = Status.Failed, reason = "${item.deviceName} can't be reached.")
                e is IOException -> item.copy(status = Status.Failed, reason = e.message.orEmpty())
                else -> item.copy(status = Status.Failed, reason = "Something went wrong: ${e.message}")
            }
        }
    }

    /** Takes how many bytes were moved, and shows it now and then. [onStart] is for the first time. */
    private fun progress(id: String, onStart: () -> Unit): (Long) -> Unit {
        var last = 0L
        return { done ->
            val now = System.nanoTime()
            if (last == 0L) onStart()
            if (last == 0L || now - last > PROGRESS_EVERY_MS * 1_000_000) {
                last = now
                change(id) { it.copy(status = Status.Moving, done = done) }
            }
        }
    }

    // Received text stays until the user removes it, as the other device has forgotten about it.

    private fun file(context: Context) = context.getSharedPreferences("received", Context.MODE_PRIVATE)

    @Synchronized
    private fun keep(context: Context) {
        val texts = items.value.filter { it.incoming && it.text != null }.map {
            JSONObject().put("id", it.id).put("device", it.device).put("name", it.deviceName).put("text", it.text)
        }
        file(context).edit().putString("texts", JSONArray(texts).toString()).commit()
    }

    private var restored = false
    private val startedAt = System.currentTimeMillis()

    private fun restore(context: Context) {
        if (restored) return
        restored = true
        scope.launch { SharedFiles.tidy(context, before = startedAt) }
        val texts = runCatching { JSONArray(file(context).getString("texts", "[]")) }.getOrElse { JSONArray() }
        val old = (0 until texts.length()).map(texts::getJSONObject).map {
            ShareItem(
                it.getString("id"), it.getString("device"), it.getString("name"), incoming = true,
                text = it.getString("text"), status = Status.Done,
            )
        }
        items.update { it + old }
    }
}
