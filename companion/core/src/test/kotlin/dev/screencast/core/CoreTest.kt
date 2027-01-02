package dev.screencast.core

import java.io.DataInputStream
import java.io.IOException
import java.net.ServerSocket
import java.net.Socket
import java.util.concurrent.BlockingQueue
import java.util.concurrent.CompletableFuture
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertTrue

class CoreTest {
    private fun <T> CompletableFuture<T>.await(): T = get(10, TimeUnit.SECONDS)

    @Test
    fun `messages survive a round trip`() {
        listOf(
            Message.Cast(true, listOf(Quality(1920, 60))),
            Message.Offer("v=0\r\no=- 1 2\r\n"),
            Message.Answer("v=0\r\n"),
            Message.Candidate("0", 0, "candidate:1 1 udp"),
            Message.Candidate(null, 0, "x"),
            Message.Playback(58),
            Message.Pause(true),
            Message.Bye,
        ).forEach { assertEquals(it, decodeMessage(it.encode())) }
        listOf(
            Step.Hello(3, "ab", "Living room \"TV\"", 27800, listOf("cast"), "00"),
            Step.Proof("ab"),
            Step.NotPaired,
            Step.Pairing,
            Step.Commit("ab"),
            Step.Reveal("ab"),
            Step.WrongPin,
            Step.Reject("no"),
        ).forEach { assertEquals(it, decodeStep(it.encode())) }
        assertEquals(Message.AskPicture("1"), decodeMessage("""{"type":"ask-picture","id":"1"}"""))
        assertEquals(Message.Unknown, decodeMessage("""{"type":"something-new","id":"1"}"""))
    }

    private class Memory(override val ownId: String) : Pairings {
        val keys = java.util.concurrent.ConcurrentHashMap<String, ByteArray>()
        override fun keyFor(id: String) = keys[id]
        override fun save(id: String, name: String, key: ByteArray) { keys[id] = key }
    }

    private val phoneKeys = Memory("aa")
    private val tvKeys = Memory("bb")
    private val phoneDevice = Device("Phone", listOf(Quality(1920, 60)), phoneKeys)
    private val tvDevice = Device("TV", listOf(Quality(1280, 60)), tvKeys)

    private fun pairBeforehand() = ByteArray(32) { 7 }.let { phoneKeys.keys["bb"] = it; tvKeys.keys["aa"] = it }

    /** Runs [phone] against a TV that shows [pins], and returns what the TV made of it. */
    private fun meet(
        pins: BlockingQueue<String> = LinkedBlockingQueue(),
        busy: String? = null,
        phone: (SignalingConnection) -> Unit,
    ): Result<SignalingConnection> = SignalingServer(tvDevice, 0).use { server ->
        val tv = CompletableFuture.supplyAsync {
            val connection = server.accept()!!
            runCatching { connection.apply { authenticateSender { pins.put(it); busy } } }
                .onFailure { connection.close() }
        }
        SignalingConnection.connect(Address("127.0.0.1", server.port), phoneDevice).use { phone(it); tv.await() }
    }

    private fun BlockingQueue<String>.next(): String = poll(10, TimeUnit.SECONDS)!!

    /** Differs in the last bit, which takes the longest to notice. */
    private fun wrong(pin: String) = (pin.toInt() xor (1 shl PIN_BITS - 1)).toString()

    @Test
    fun `pairing with the right PIN is remembered by both`() {
        val pins = LinkedBlockingQueue<String>()
        meet(pins) { phone ->
            assertEquals("TV", phone.peerName)
            assertEquals(listOf(CAN_CAST), phone.peerCan)
            assertFalse(phone.prove())
            phone.requestPairing()
            val pin = pins.next()
            assertTrue(pin.matches(Regex("[0-9]{6}")))
            assertTrue(phone.tryPin(pin))
        }.getOrThrow().let { assertEquals("Phone", it.peerName) }
        assertTrue(phoneKeys.keys["bb"]!!.contentEquals(tvKeys.keys["aa"]!!))

        meet { phone -> assertTrue(phone.prove()) }.getOrThrow()
    }

    @Test
    fun `three wrong PINs end the attempt and nothing is saved`() {
        val pins = LinkedBlockingQueue<String>()
        val result = meet(pins) { phone ->
            phone.requestPairing()
            assertFalse(phone.tryPin(wrong(pins.next())))
            assertFalse(phone.tryPin(wrong(pins.next())))
            assertFailsWith<RejectedException> { phone.tryPin(wrong(pins.next())) }
        }
        assertTrue(result.isFailure)
        assertTrue(phoneKeys.keys.isEmpty() && tvKeys.keys.isEmpty())
    }

    @Test
    fun `a wrong PIN can be corrected with a new one`() {
        val pins = LinkedBlockingQueue<String>()
        meet(pins) { phone ->
            phone.requestPairing()
            assertFalse(phone.tryPin(wrong(pins.next())))
            assertTrue(phone.tryPin(pins.next()))
        }.getOrThrow()
    }

    @Test
    fun `a sender with the wrong key has to pair again`() {
        pairBeforehand()
        phoneKeys.keys["bb"] = ByteArray(32)
        val pins = LinkedBlockingQueue<String>()
        meet(pins) { phone ->
            assertFalse(phone.prove())
            phone.requestPairing()
            assertTrue(phone.tryPin(pins.next()))
        }.getOrThrow()
        assertTrue(phoneKeys.keys["bb"]!!.contentEquals(tvKeys.keys["aa"]!!))
    }

    @Test
    fun `a sender that skips pairing is turned away`() {
        assertTrue(meet { assertFailsWith<IOException> { it.send(Message.Offer("let me in")) } }.isFailure)
    }

    /** Lets the phone talk to something that says [replies] after its hello. */
    private fun impostor(vararg replies: Step, phone: (SignalingConnection) -> Unit) = ServerSocket(0).use { fake ->
        val done = CompletableFuture.runAsync {
            fake.accept().use { socket ->
                val input = DataInputStream(socket.getInputStream())
                fun hear() = input.readNBytes(Integer.reverseBytes(input.readInt()))
                hear()
                socket.getOutputStream().write(frame(hello(KeyExchange().publicKey)))
                replies.forEach {
                    hear()
                    socket.getOutputStream().write(frame(it))
                }
                input.read() // Until the phone hangs up.
            }
        }
        SignalingConnection.connect(Address("127.0.0.1", fake.localPort), phoneDevice).use(phone)
        done.await()
    }

    private fun hello(key: String, protocol: Int = PROTOCOL_VERSION) = Step.Hello(protocol, "bb", "TV", 0, listOf(CAN_CAST), key)

    private fun frame(step: Step) = step.encode().toByteArray().let { littleEndian(it.size.toLong(), 4) + it }

    @Test
    fun `a receiver that only pretends to be paired is noticed`() {
        pairBeforehand()
        impostor(Step.Proof("00".repeat(32))) { assertFailsWith<RejectedException> { it.prove() } }
    }

    @Test
    fun `a receiver that doesn't know its own PIN is noticed`() {
        impostor(Step.Pairing, Step.Commit("00".repeat(32)), Step.Reveal("00".repeat(32))) {
            it.requestPairing()
            assertFailsWith<RejectedException> { it.tryPin("123456") }
        }
        assertTrue(phoneKeys.keys.isEmpty())
    }

    @Test
    fun `a busy receiver says why it can't pair`() {
        val result = meet(busy = "Busy") { phone ->
            assertEquals("Busy", assertFailsWith<RejectedException> { phone.requestPairing() }.message)
        }
        assertTrue(result.isFailure)
    }

    /** Calls [block] with a paired phone and TV. */
    private fun connected(block: (phone: SignalingConnection, tv: SignalingConnection) -> Unit) {
        pairBeforehand()
        SignalingServer(tvDevice, 0).use { server ->
            val tv = CompletableFuture.supplyAsync { server.accept()!!.apply { authenticateSender { null } } }
            SignalingConnection.connect(Address("127.0.0.1", server.port), phoneDevice).use {
                assertTrue(it.prove())
                block(it, tv.await())
            }
        }
    }

    @Test
    fun `a cast starts with what both support`() = connected { phone, tv ->
        val asked = CompletableFuture.supplyAsync { tv.awaitCast() }
        phone.startCast(resuming = true)
        assertNull(asked.await())
        assertTrue(tv.isResuming)
        assertEquals(phoneDevice.supported, tv.peerSupports)
        assertEquals(tvDevice.supported, phone.peerSupports)
    }

    @Test
    fun `a sender that came for something else isn't shown`() = connected { phone, tv ->
        phone.send(Message.Pause(true))
        assertEquals(Message.Pause(true), tv.awaitCast())
    }

    @Test
    fun `sender and receiver talk both ways`() = connected { phone, tv ->
        repeat(3) {
            phone.send(Message.Offer("line1\r\nline2 $it"))
            assertEquals(Message.Offer("line1\r\nline2 $it"), tv.receive())
            tv.send(Message.Answer("ok $it"))
            assertEquals(Message.Answer("ok $it"), phone.receive())
        }
        tv.close()
        assertNull(phone.receive())
    }

    @Test
    fun `changed and repeated frames are refused`() {
        val secret = SessionSecret(ByteArray(32))
        val send = secret.cipher(Side.Caller, ByteArray(32))
        val first = send.encrypt("one".toByteArray())
        val second = send.encrypt("two".toByteArray())
        fun receiver() = secret.cipher(Side.Caller, ByteArray(32))
        receiver().let {
            assertEquals("one", it.decrypt(first).decodeToString())
            assertEquals("two", it.decrypt(second).decodeToString())
        }
        assertFailsWith<IOException> { receiver().apply { decrypt(first) }.decrypt(first) }
        assertFailsWith<IOException> { receiver().decrypt(second) }
        assertFailsWith<IOException> { receiver().decrypt(first.clone().also { it[0] = (it[0] + 1).toByte() }) }
        assertFailsWith<IOException> { receiver().decrypt(ByteArray(0)) }
        assertFailsWith<IOException> { secret.cipher(Side.Answerer, ByteArray(32)).decrypt(first) }
    }

    /** pairing.rs in `src-tauri/link` has the same test, so that computers and phones keep understanding each other. */
    @Test
    fun `computers get the same results`() {
        val secret = SessionSecret(ByteArray(32) { it.toByte() })
        val key = ByteArray(32) { 7 }
        assertEquals("fe0795c3117e404485faadf0e7b6319b494fc7bec672dc1e4323eadc6938f4e9", secret.proof(Side.Caller, key))
        assertEquals("f962664528f77802ca5d6dbe6d5c16c85d82d3811ee53a97f6384328c8384584", secret.newPairingKey().toHex())
        assertEquals(
            "ed34288a1ca4713911190314c57d2829a31f8e365d5360e36ccde4ab18559067",
            secret.commit(Side.Answerer, 1 shl 19, 19, ByteArray(32) { 9 }),
        )
        val cipher = secret.cipher(Side.Caller, key)
        assertEquals(listOf("5f903907583f8e1d298dfe19e36dc5aa52284b", "ef6b307e5d447cedccab839c2104726e847b0b"), listOf("one", "two").map { cipher.encrypt(it.toByteArray()).toHex() })
    }

    @Test
    fun `a listener can't derive the secret and unusable keys are refused`() {
        val a = KeyExchange()
        val b = KeyExchange()
        val key = ByteArray(32)
        val said = "t".toByteArray()
        val proof = a.agree(b.publicKey, said).proof(Side.Caller, key)
        assertTrue(b.agree(a.publicKey, said).checkProof(Side.Caller, key, proof))
        assertFalse(b.agree(a.publicKey, "changed".toByteArray()).checkProof(Side.Caller, key, proof))
        assertFalse(KeyExchange().agree(a.publicKey, said).checkProof(Side.Caller, key, proof))
        listOf("", "zz", "00", a.publicKey.dropLast(2)).forEach { assertFailsWith<IOException>(it) { a.agree(it, said) } }
    }

    @Test
    fun `commitments bind to everything`() {
        val secret = SessionSecret(ByteArray(32))
        val nonce = randomBytes(32)
        val commit = secret.commit(Side.Caller, 0b10, 1, nonce)
        assertTrue(secret.checkCommit(Side.Caller, 0b10, 1, commit, nonce.toHex()))
        assertFalse(secret.checkCommit(Side.Caller, 0b00, 1, commit, nonce.toHex()))
        assertFalse(secret.checkCommit(Side.Answerer, 0b10, 1, commit, nonce.toHex()))
        assertFalse(secret.checkCommit(Side.Caller, 0b110, 2, commit, nonce.toHex()))
        assertFalse(SessionSecret(ByteArray(32) { 1 }).checkCommit(Side.Caller, 0b10, 1, commit, nonce.toHex()))
        assertFalse(secret.checkCommit(Side.Caller, 0b10, 1, commit, "zz"))
    }

    @Test
    fun `junk connections do not stop the next real sender`() {
        SignalingServer(tvDevice, 0).use { server ->
            val accepted = CompletableFuture.supplyAsync { server.accept()!! }
            listOf("GET / HTTP/1.1\r\n\r\n".toByteArray(), frame(Step.Pairing), frame(hello("junk"))).forEach { junk ->
                Socket("127.0.0.1", server.port).use { it.getOutputStream().write(junk) }
            }
            SignalingConnection.connect(Address("127.0.0.1", server.port), phoneDevice).use {
                assertEquals("Phone", accepted.await().peerName)
            }
        }
    }

    @Test
    fun `another version is told so`() = ServerSocket(0).use { old ->
        CompletableFuture.runAsync {
            old.accept().getOutputStream().write(frame(hello(KeyExchange().publicKey, protocol = PROTOCOL_VERSION + 1)))
        }
        val why = assertFailsWith<RejectedException> {
            SignalingConnection.connect(Address("127.0.0.1", old.localPort), phoneDevice)
        }
        assertTrue("version" in why.message!!)
    }

    @Test
    fun `an endless message is refused`() {
        SignalingServer(tvDevice, 0).use { server ->
            val accepted = CompletableFuture.supplyAsync { server.accept()!! }
            Socket("127.0.0.1", server.port).use {
                it.getOutputStream().write(byteArrayOf(-1, -1, -1, -1))
                assertEquals(-1, it.apply { soTimeout = 3_000 }.getInputStream().read())
            }
            SignalingConnection.connect(Address("127.0.0.1", server.port), phoneDevice).use { accepted.await() }
        }
    }

    @Test
    fun `closing the server ends accept`() {
        val server = SignalingServer(tvDevice, 0)
        val ended = CompletableFuture.supplyAsync { server.accept() == null }
        Thread.sleep(100)
        server.close()
        assertTrue(ended.await())
    }

    @Test
    fun addresses() {
        assertEquals(Address("192.168.1.20", DEFAULT_PORT), Address.parse(" 192.168.1.20 "))
        assertEquals(Address("192.168.1.20", 5000), Address.parse("192.168.1.20:5000"))
        listOf("", "a b", "http://x", "1.2.3.4:", "1.2.3.4:99999", "1:2:3").forEach {
            assertNull(Address.parse(it), it)
        }
    }

    @Test
    fun `only opus is asked for stereo`() {
        val sdp = "a=rtpmap:96 H264/90000\r\na=fmtp:96 x=1\r\na=rtpmap:111 opus/48000/2\r\na=fmtp:111 minptime=10\r\n"
        assertEquals(sdp.replace("minptime=10", "minptime=10;stereo=1;maxaveragebitrate=160000"), askForStereo(sdp))
        assertEquals("a=rtpmap:96 H264/90000\r\n", askForStereo("a=rtpmap:96 H264/90000\r\n"))
    }

    @Test
    fun `quality drops to what both devices support`() {
        val wanted = Quality(1920, 60)
        val fullHd = listOf(Quality(1920, 60), Quality(1280, 60))
        assertEquals(wanted, wanted.within())
        assertEquals(wanted, wanted.within(emptyList(), fullHd))
        assertEquals(Quality(1280, 60), wanted.within(fullHd, listOf(Quality(1280, 60))))
        assertEquals(Quality(1920, 50), wanted.within(fullHd, listOf(Quality(3840, 50))))
        assertEquals(Quality(1280, 30), Quality(1280, 30).within(fullHd, fullHd))
        // Smooth beats sharp, unless the other device can't be smooth anyway.
        val either = listOf(Quality(1920, 30), Quality(1280, 60))
        assertEquals(Quality(1280, 60), wanted.within(either, fullHd))
        assertEquals(Quality(1920, 30), wanted.within(either, listOf(Quality(1920, 30))))
        assertEquals(Quality(1920, 30), Quality(1920, 30).within(either))
        assertEquals(Quality(320, 10), wanted.within(listOf(Quality(0, -1))))
        assertEquals(listOf("1080p", "720p", "480p"), listOf(1920, 1280, 854).map { Quality(it, 60).resolution })
    }

    @Test
    fun `stepping down ends at the lowest quality`() {
        assertEquals(
            listOf(Quality(1920, 60), Quality(1280, 60), Quality(854, 60), Quality(854, 30)),
            generateSequence(Quality(1920, 60)) { it.stepDown() }.toList(),
        )
    }

    @Test
    fun `only lasting trouble counts as struggling`() {
        val watch = SmoothnessWatch()
        fun seconds(count: Int, made: Int, shown: Int) = (1..count).map { watch.isStruggling(made, shown) }
        assertFalse(seconds(9, 60, 10).any { it }) // 5 to settle, 4 bad
        assertFalse(seconds(1, 60, 58).any { it })
        assertFalse(seconds(4, 60, 10).any { it })
        assertTrue(seconds(1, 60, 10).single())
        watch.restart()
        assertFalse(seconds(30, 60, 50).any { it })
        assertFalse(seconds(30, 4, 1).any { it }) // still picture
        assertFalse(seconds(30, 60, 0).any { it }) // connection gone
    }

    @Test
    fun `video sizes`() {
        assertEquals(VideoSize(848, 1920), VideoSize(1080, 2424).fitWithin(1920))
        assertEquals(VideoSize(1920, 848), VideoSize(2424, 1080).fitWithin(1920))
        assertEquals(VideoSize(1280, 720), VideoSize(1280, 720).fitWithin(1920))
    }
}
