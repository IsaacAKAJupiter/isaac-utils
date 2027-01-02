package dev.screencast.core

import java.io.Closeable
import java.io.IOException
import java.net.InetSocketAddress
import java.net.ServerSocket
import java.net.Socket

/** Before the other side has proved who it is, and after. */
private const val MAX_FIRST_FRAME = 16 * 1024
private const val MAX_FRAME = 8 * 1024 * 1024

private const val TIMEOUT_MS = 5_000
private const val PIN_TIMEOUT_MS = 120_000
private const val PIN_TRIES = 3

/** The kinds of encrypted frames: a message, or a piece of a file. */
private const val MESSAGE: Byte = 0
private const val DATA: Byte = 1

/** How this device introduces itself. */
class Device(
    val name: String,
    val supported: List<Quality>,
    val pairings: Pairings,
    /** What it can do, such as [CAN_CAST]. */
    val can: List<String> = listOf(CAN_CAST),
)

/** What arrives on an encrypted connection. */
internal sealed interface News {
    class Said(val message: Message) : News
    class Data(val bytes: ByteArray) : News
}

/** The other device said no. The message is meant for the user. */
class RejectedException(reason: String) : IOException(reason)

/**
 * A connection to the other device, the same as in `src-tauri/link` of Isaac Utils.
 *
 * Everything is sent in frames: four bytes with the length, and then that many bytes. Both sides first say hello. Then
 * they must show they are paired: the sender calls [prove], and if that returns false, [requestPairing] and [tryPin].
 * The receiver calls [authenticateSender]. Everything after that is encrypted. An encrypted frame starts with a byte for
 * its kind.
 */
class SignalingConnection internal constructor(
    private val socket: Socket,
    private val me: Device,
    private val side: Side,
) : Closeable {
    private val input = socket.getInputStream()
    private val output = socket.getOutputStream()
    private val exchange = KeyExchange()
    private lateinit var secret: SessionSecret
    private var encrypt: FrameCipher? = null
    private var decrypt: FrameCipher? = null

    var peerId: String = ""
        private set
    var peerName: String = ""
        private set

    /** What the other device can do, such as [CAN_CAST]. */
    var peerCan: List<String> = emptyList()
        private set

    /** Where the other device answers, if it does. */
    var peerAddress: Address? = null
        private set

    /** Known once the cast has started. */
    var peerSupports: List<Quality> = emptyList()
        private set

    /** For the receiver: whether the sender wants to carry on a cast that lost its connection. */
    var isResuming: Boolean = false
        private set

    @Synchronized
    fun send(message: Message) {
        val data = byteArrayOf(MESSAGE) + message.encode().toByteArray()
        if (data.size > MAX_FRAME - 16) throw LocalException("That's too much at once.", "")
        sendEncrypted(data)
    }

    /** Sends a piece of a file. */
    @Synchronized
    internal fun sendData(bytes: ByteArray, from: Int, to: Int) {
        val data = ByteArray(to - from + 1)
        data[0] = DATA
        bytes.copyInto(data, 1, from, to)
        sendEncrypted(data)
    }

    private fun sendEncrypted(data: ByteArray) =
        writeFrame((encrypt ?: throw IOException("Not paired yet")).encrypt(data))

    /** Blocks for the next message. Returns null once the connection has ended. */
    fun receive(): Message? = receive(null)

    internal fun receive(timeout: Int?): Message? {
        while (true) {
            return when (val news = next(timeout) ?: return null) {
                is News.Said -> news.message
                is News.Data -> continue
            }
        }
    }

    /** Whether something has arrived that wasn't read yet. */
    internal fun hasNews(): Boolean = input.available() > 0

    /** Returns null once the connection has ended. */
    internal fun next(timeout: Int?): News? {
        val cipher = decrypt ?: throw IOException("Not paired yet")
        while (true) {
            val frame = try {
                readFrame(MAX_FRAME, timeout)
            } catch (e: IOException) {
                if (socket.isClosed) null else throw e
            } ?: return null
            val data = cipher.decrypt(frame)
            when (data.firstOrNull()) {
                MESSAGE -> return News.Said(decode { decodeMessage(data.decodeToString(1)) })
                DATA -> return News.Data(data.copyOfRange(1, data.size))
            }
        }
    }

    private fun <T> decode(read: () -> T): T = try {
        read()
    } catch (e: IllegalArgumentException) {
        throw IOException("Unreadable message from the other device", e)
    }

    private fun writeFrame(data: ByteArray) {
        // In one go, so it isn't sent as two packets.
        output.write(littleEndian(data.size.toLong(), 4) + data)
        output.flush()
    }

    /** Returns null if the connection ended before it. Without a [timeout], it waits forever. */
    private fun readFrame(max: Int, timeout: Int?): ByteArray? {
        val deadline = timeout?.let { System.nanoTime() + it * 1_000_000L }
        val head = readExactly(4, deadline) ?: return null
        val length = (0..3).sumOf { (head[it].toLong() and 0xff) shl (it * 8) }
        if (length > max) throw IOException("Message too large")
        return readExactly(length.toInt(), deadline) ?: throw IOException("The connection ended")
    }

    private fun readExactly(count: Int, deadline: Long?): ByteArray? {
        val data = ByteArray(count)
        var got = 0
        while (got < count) {
            val left = deadline?.let { (it - System.nanoTime()) / 1_000_000 }
            if (left != null && left <= 0) throw IOException("The other device didn't answer in time")
            socket.soTimeout = left?.toInt() ?: 0
            val more = input.read(data, got, count - got)
            if (more == -1) return if (got == 0) null else throw IOException("The connection ended")
            got += more
        }
        return data
    }

    private fun say(step: Step) = writeFrame(step.encode().toByteArray())

    private fun hear(timeout: Int = TIMEOUT_MS): Step {
        val frame = readFrame(MAX_FIRST_FRAME, timeout) ?: throw IOException("The connection ended")
        val step = decode { decodeStep(frame.decodeToString()) }
        if (step is Step.Reject) throw RejectedException(step.reason)
        return step
    }

    // Hello

    private fun hello(port: Int) = Step.Hello(
        PROTOCOL_VERSION, me.pairings.ownId, me.name, port, me.can, exchange.publicKey,
    ).encode().toByteArray()

    internal fun helloAsSender(port: Int) {
        val mine = hello(port)
        writeFrame(mine)
        val theirs = readFrame(MAX_FIRST_FRAME, TIMEOUT_MS) ?: throw IOException("It didn't say hello")
        when (val reply = decode { decodeStep(theirs.decodeToString()) }) {
            is Step.Hello -> met(reply, mine, theirs)
            is Step.Reject -> throw RejectedException(reply.reason)
            else -> throw IOException("It didn't say hello")
        }
    }

    internal fun helloAsReceiver(port: Int) {
        // Anything that isn't Isaac Utils gets no answer at all.
        val theirs = readFrame(MAX_FIRST_FRAME, TIMEOUT_MS) ?: throw IOException("Expected hello")
        val hello = decode { decodeStep(theirs.decodeToString()) } as? Step.Hello ?: throw IOException("Expected hello")
        val mine = hello(port)
        writeFrame(mine)
        met(hello, theirs, mine)
    }

    private fun met(peer: Step.Hello, vararg said: ByteArray) {
        if (peer.protocol != PROTOCOL_VERSION) {
            throw RejectedException("The two devices have different versions of Isaac Utils. Update both.")
        }
        if (peer.id == me.pairings.ownId) throw RejectedException("That is this device itself.")
        if (peer.id.length !in 1..64 || !peer.id.all { it in '0'..'9' || it in 'a'..'f' }) throw IOException("It has an unusable ID")
        peerId = peer.id
        peerName = peer.name.filterNot { it.isISOControl() }.trim().take(63).ifEmpty { "Unnamed device" }
        peerCan = peer.can
        peerAddress = when {
            side == Side.Caller -> Address(socket.inetAddress.hostAddress.orEmpty(), socket.port)
            peer.port in 1..65535 -> Address(socket.inetAddress.hostAddress.orEmpty(), peer.port)
            else -> null
        }
        secret = exchange.agree(peer.key, *said)
    }

    // Sender's side of pairing

    /**
     * Shows the receiver that this device is already paired, and checks that it's the same receiver. Returns false if they
     * aren't paired.
     */
    fun prove(): Boolean {
        val key = me.pairings.keyFor(peerId) ?: return false
        say(Step.Proof(secret.proof(side, key)))
        return when (val reply = hear()) {
            is Step.Proof -> {
                if (!secret.checkProof(side.other, key, reply.value)) {
                    throw RejectedException("$peerName couldn't show that it's the device you paired with.")
                }
                startEncryption(key)
                true
            }
            is Step.NotPaired -> false
            else -> throw IOException("It didn't prove who it is")
        }
    }

    /** Asks the receiver to show a PIN. */
    fun requestPairing() {
        say(Step.Pairing)
        awaitPin()
    }

    private fun awaitPin() {
        if (hear() !is Step.Pairing) throw IOException("Pairing was interrupted")
    }

    /** Returns false if the PIN was wrong and the user may try again with the new one that the receiver shows by then. */
    fun tryPin(pin: String): Boolean {
        if (!comparePin(pin.toIntOrNull() ?: throw IllegalArgumentException("Not a PIN"))) {
            awaitPin()
            return false
        }
        finishPairing()
        return true
    }

    private fun comparePin(pin: Int): Boolean {
        for (bit in 0 until PIN_BITS) {
            val nonce = randomBytes(32)
            say(Step.Commit(secret.commit(side, pin, bit, nonce)))
            val commit = hear() as? Step.Commit ?: throw IOException("Pairing was interrupted")
            say(Step.Reveal(nonce.toHex()))
            when (val reply = hear()) {
                // It said that the PIN was right so far, so it must know it itself.
                is Step.Reveal -> if (!secret.checkCommit(side.other, pin, bit, commit.value, reply.value)) {
                    throw RejectedException("$peerName didn't know its own PIN. Something may be interfering, so you aren't paired.")
                }
                is Step.WrongPin -> return false
                else -> throw IOException("Pairing was interrupted")
            }
        }
        return true
    }

    // Receiver's side of pairing

    /**
     * Returns once the sender has shown it's paired. If it isn't yet, [showPin] gets each PIN to show the user,
     * or returns why pairing isn't possible now. Throws if the sender should not be let in.
     */
    fun authenticateSender(showPin: (pin: String) -> String?) {
        var first = hear()
        if (first is Step.Proof) {
            val key = me.pairings.keyFor(peerId)
            if (key != null && secret.checkProof(side.other, key, first.value)) {
                say(Step.Proof(secret.proof(side, key)))
                return startEncryption(key)
            }
            say(Step.NotPaired)
            first = hear()
        }
        if (first !is Step.Pairing) throw IOException("Expected proof of pairing")
        repeat(PIN_TRIES) {
            // A new one each time, as a wrong try tells a little about the PIN.
            val pin = newPin()
            showPin("%06d".format(java.util.Locale.ROOT, pin))?.let { reject(it) }
            say(Step.Pairing)
            if (expectPin(pin)) return finishPairing()
            Thread.sleep(1_000) // Slows down guessing.
            say(Step.WrongPin)
        }
        reject("The PIN was wrong $PIN_TRIES times. Pair again to get a new one.")
    }

    private fun expectPin(pin: Int): Boolean {
        for (bit in 0 until PIN_BITS) {
            // The user has to type it first.
            val commit = hear(if (bit == 0) PIN_TIMEOUT_MS else TIMEOUT_MS) as? Step.Commit
                ?: throw IOException("Pairing was interrupted")
            val nonce = randomBytes(32)
            say(Step.Commit(secret.commit(side, pin, bit, nonce)))
            val reveal = hear() as? Step.Reveal ?: throw IOException("Pairing was interrupted")
            if (!secret.checkCommit(side.other, pin, bit, commit.value, reveal.value)) return false
            say(Step.Reveal(nonce.toHex()))
        }
        return true
    }

    private fun reject(reason: String): Nothing {
        say(Step.Reject(reason))
        throw IOException("Turned away $peerName: $reason")
    }

    private fun finishPairing() {
        val key = secret.newPairingKey()
        me.pairings.save(peerId, peerName, key)
        startEncryption(key)
    }

    private fun startEncryption(key: ByteArray) {
        encrypt = secret.cipher(side, key)
        decrypt = secret.cipher(side.other, key)
    }

    // Starting a cast

    /** For the sender, once paired: asks to cast. */
    fun startCast(resuming: Boolean) {
        send(Message.Cast(resuming, me.supported))
        val reply = receive(TIMEOUT_MS) as? Message.Cast ?: throw IOException("It didn't say what it can show")
        peerSupports = reply.supported
    }

    /** For the receiver, once the sender is let in. Returns what it said instead if it came for something else. */
    fun awaitCast(): Message? {
        val first = receive(TIMEOUT_MS) ?: throw IOException("It hung up")
        val asked = first as? Message.Cast ?: return first
        isResuming = asked.resuming
        peerSupports = asked.supported
        send(Message.Cast(supported = me.supported))
        return null
    }

    /** Ends the connection, but lets the other side hear what was said last. */
    internal fun hangUp() {
        runCatching {
            socket.shutdownOutput()
            val deadline = System.nanoTime() + TIMEOUT_MS * 1_000_000L
            val rest = ByteArray(64 * 1024)
            while (System.nanoTime() < deadline) {
                socket.soTimeout = TIMEOUT_MS
                if (input.read(rest) == -1) break
            }
        }
        close()
    }

    override fun close() = socket.close()

    companion object {
        /** [port] is where this device answers others, or 0. */
        fun connect(address: Address, me: Device, port: Int = 0): SignalingConnection {
            val socket = Socket()
            try {
                socket.tcpNoDelay = true
                socket.connect(InetSocketAddress(address.host, address.port), TIMEOUT_MS)
                return SignalingConnection(socket, me, Side.Caller).apply { helloAsSender(port) }
            } catch (e: Exception) {
                socket.close()
                throw e
            }
        }
    }
}

/** Listens for senders. Port 0 picks a free port, which the tests use. */
class SignalingServer(private val me: Device, port: Int = DEFAULT_PORT) : Closeable {
    private val server = ServerSocket().apply {
        reuseAddress = true
        bind(InetSocketAddress(port))
    }
    val port: Int get() = server.localPort

    /** Blocks for the next sender that says hello, ignoring anything else. Returns null once closed. */
    fun accept(): SignalingConnection? {
        while (true) {
            val socket = try {
                server.accept()
            } catch (e: IOException) {
                if (server.isClosed) return null else throw e
            }
            try {
                socket.tcpNoDelay = true
                return SignalingConnection(socket, me, Side.Answerer).apply { helloAsReceiver(port) }
            } catch (e: IOException) {
                socket.close()
            }
        }
    }

    override fun close() = server.close()
}
