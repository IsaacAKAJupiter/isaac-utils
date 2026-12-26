package dev.screencast.core

import java.io.BufferedInputStream
import java.io.ByteArrayOutputStream
import java.io.Closeable
import java.io.IOException
import java.net.InetSocketAddress
import java.net.ServerSocket
import java.net.Socket

private const val MAX_MESSAGE_BYTES = 256 * 1024
private const val TIMEOUT_MS = 5_000
private const val PIN_TIMEOUT_MS = 120_000
private const val PIN_TRIES = 3

private const val SENDER = "sender"
private const val RECEIVER = "receiver"

/** How this device introduces itself. */
class Device(val name: String, val supported: List<Quality>, val pairings: Pairings)

/** The other device said no. The message is meant for the user. */
class RejectedException(reason: String) : IOException(reason)

/**
 * A connection to the other device. Messages are sent as one line of JSON each.
 *
 * Both sides say hello, then must show they are paired: the sender calls [prove], or [requestPairing] and
 * [tryPin] if [needsPairing]. The receiver calls [authenticateSender]. Everything after that is encrypted.
 */
class SignalingConnection internal constructor(private val socket: Socket, private val me: Device) : Closeable {
    private val input = BufferedInputStream(socket.getInputStream())
    private val output = socket.getOutputStream()
    private val exchange = KeyExchange()
    private lateinit var secret: SessionSecret
    private var encrypt: LineCipher? = null
    private var decrypt: LineCipher? = null

    var peerId: String = ""
        private set
    var peerName: String = ""
        private set
    var peerSupports: List<Quality> = emptyList()
        private set

    /** For the sender: whether the user has to type the receiver's PIN first. */
    var needsPairing: Boolean = true
        private set

    /** For the receiver: whether the sender wants to carry on a cast that lost its connection. */
    var isResuming: Boolean = false
        private set

    @Synchronized
    fun send(message: Message) {
        val text = message.encode()
        writeLine(encrypt?.encrypt(text) ?: text)
    }

    /** Blocks for the next message. Returns null once the connection has ended. */
    fun receive(): Message? {
        val line = try {
            readLine()
        } catch (e: IOException) {
            if (socket.isClosed) null else throw e
        } ?: return null
        return decode(decrypt?.decrypt(line) ?: line)
    }

    private fun decode(text: String): Message = try {
        decodeMessage(text)
    } catch (e: IllegalArgumentException) {
        throw IOException("Unreadable message from the other device", e)
    }

    private fun writeLine(line: String) {
        output.write((line + "\n").toByteArray())
        output.flush()
    }

    private fun readLine(): String? {
        val buffer = ByteArrayOutputStream()
        while (true) {
            val b = input.read()
            if (b == -1) return null
            if (b == '\n'.code) return buffer.toString("UTF-8")
            if (buffer.size() >= MAX_MESSAGE_BYTES) throw IOException("Message too large")
            buffer.write(b)
        }
    }

    // Hello

    private fun hello(known: Boolean = false, resuming: Boolean = false) = Message.Hello(
        PROTOCOL_VERSION, me.name, me.supported, me.pairings.ownId, exchange.publicKey, known, resuming,
    ).encode()

    private fun met(peer: Message.Hello, transcript: String) {
        peerId = peer.id
        peerName = peer.name
        peerSupports = peer.supported
        secret = exchange.agree(peer.key, transcript)
    }

    internal fun helloAsSender(resuming: Boolean) = withTimeout(TIMEOUT_MS) {
        val mine = hello(resuming = resuming)
        writeLine(mine)
        val line = readLine() ?: throw IOException("That address isn't a screencast receiver")
        when (val reply = decode(line)) {
            is Message.Hello -> {
                if (reply.protocol != PROTOCOL_VERSION) throw RejectedException(DIFFERENT_VERSIONS)
                met(reply, mine + "\n" + line)
                needsPairing = !reply.known || me.pairings.keyFor(peerId) == null
            }
            is Message.Reject -> throw RejectedException(reply.reason)
            else -> throw IOException("That address isn't a screencast receiver")
        }
    }

    internal fun helloAsReceiver() = withTimeout(TIMEOUT_MS) {
        val line = readLine() ?: throw IOException("Expected hello")
        val hello = decode(line) as? Message.Hello ?: throw IOException("Expected hello")
        if (hello.protocol != PROTOCOL_VERSION) reject(DIFFERENT_VERSIONS)
        val mine = hello(known = me.pairings.keyFor(hello.id) != null)
        met(hello, line + "\n" + mine)
        isResuming = hello.resuming
        writeLine(mine)
    }

    // Sender's side of pairing

    /** Shows the receiver that this device is already paired, and checks that it's the same receiver. */
    fun prove() = withTimeout(TIMEOUT_MS) {
        val key = me.pairings.keyFor(peerId) ?: throw IOException("Not paired")
        check(exchangeProofs(key))
        startEncryption(SENDER, RECEIVER, key)
    }

    /** Asks the receiver to show a PIN. */
    fun requestPairing() = withTimeout(TIMEOUT_MS) {
        send(Message.Pairing)
        when (val reply = receive()) {
            is Message.Pairing -> Unit
            is Message.Reject -> throw RejectedException(reply.reason)
            else -> throw IOException("Pairing was interrupted")
        }
    }

    /** Returns false if the PIN was wrong and the user may try again. */
    fun tryPin(pin: String): Boolean = withTimeout(TIMEOUT_MS) {
        if (!exchangeProofs(pin.toByteArray())) return@withTimeout false
        val key = secret.newPairingKey()
        me.pairings.save(peerId, peerName, key)
        startEncryption(SENDER, RECEIVER, key)
        true
    }

    private fun exchangeProofs(shared: ByteArray): Boolean {
        send(Message.Proof(secret.proof(SENDER, shared)))
        return when (val reply = receive()) {
            is Message.Proof -> {
                if (!secret.checkProof(RECEIVER, shared, reply.value)) {
                    throw RejectedException("$peerName couldn't show that it's the device you paired with.")
                }
                true
            }
            is Message.WrongPin -> false
            is Message.Reject -> throw RejectedException(reply.reason)
            else -> throw IOException("Pairing was interrupted")
        }
    }

    // Receiver's side of pairing

    /**
     * Returns once the sender has shown it's paired. If it isn't yet, [showPin] gets a PIN to show the user,
     * or returns why pairing isn't possible now. Throws if the sender should not be let in.
     */
    fun authenticateSender(showPin: (pin: String) -> String?) {
        val first = withTimeout(TIMEOUT_MS) { receive() }
        val key = when (first) {
            is Message.Proof -> {
                val key = me.pairings.keyFor(peerId)
                if (key == null || !secret.checkProof(SENDER, key, first.value)) {
                    reject("The pairing doesn't match. Forget paired devices on the receiving device, then pair again.")
                }
                send(Message.Proof(secret.proof(RECEIVER, key)))
                key
            }
            is Message.Pairing -> pair(showPin)
            else -> throw IOException("Expected proof of pairing")
        }
        startEncryption(RECEIVER, SENDER, key)
    }

    private fun pair(showPin: (String) -> String?): ByteArray {
        val pin = newPin()
        showPin(pin)?.let { reject(it) }
        send(Message.Pairing)
        repeat(PIN_TRIES) { attempt ->
            val guess = withTimeout(PIN_TIMEOUT_MS) { receive() } as? Message.Proof ?: throw IOException("Pairing was cancelled")
            if (secret.checkProof(SENDER, pin.toByteArray(), guess.value)) {
                val key = secret.newPairingKey()
                me.pairings.save(peerId, peerName, key)
                send(Message.Proof(secret.proof(RECEIVER, pin.toByteArray())))
                return key
            }
            Thread.sleep(1_000) // Slows down guessing.
            if (attempt < PIN_TRIES - 1) send(Message.WrongPin)
        }
        reject("Wrong PIN $PIN_TRIES times. Try again to get a new one.")
    }

    private fun reject(reason: String): Nothing {
        send(Message.Reject(reason))
        throw IOException("Turned away $peerName: $reason")
    }

    private fun startEncryption(mySide: String, peerSide: String, key: ByteArray) {
        encrypt = secret.cipher(mySide, key)
        decrypt = secret.cipher(peerSide, key)
    }

    private fun <T> withTimeout(milliseconds: Int, block: () -> T): T {
        socket.soTimeout = milliseconds
        return block().also { socket.soTimeout = 0 }
    }

    override fun close() = socket.close()

    companion object {
        private const val DIFFERENT_VERSIONS = "The two devices have different app versions. Update both."

        fun connect(address: Address, me: Device, resuming: Boolean = false): SignalingConnection {
            val socket = Socket()
            try {
                socket.tcpNoDelay = true
                socket.connect(InetSocketAddress(address.host, address.port), TIMEOUT_MS)
                return SignalingConnection(socket, me).apply { helloAsSender(resuming) }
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
                return SignalingConnection(socket, me).apply { helloAsReceiver() }
            } catch (e: IOException) {
                socket.close()
            }
        }
    }

    override fun close() = server.close()
}
