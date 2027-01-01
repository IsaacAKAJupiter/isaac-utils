package dev.screencast.core

import java.io.IOException
import java.net.Socket
import java.util.concurrent.CompletableFuture
import java.util.concurrent.TimeUnit
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertIs
import kotlin.test.assertNull
import kotlin.test.assertTrue

class CoreTest {
    private fun <T> CompletableFuture<T>.await(): T = get(10, TimeUnit.SECONDS)

    @Test
    fun `messages survive a round trip on one line`() {
        listOf(
            Message.Hello(1, "Living room \"TV\""),
            Message.Reject("no"),
            Message.Offer("v=0\r\no=- 1 2\r\n"),
            Message.Answer("v=0\r\n"),
            Message.Candidate("0", 0, "candidate:1 1 udp"),
            Message.Candidate(null, 0, "x"),
            Message.Hello(1, "TV", listOf(Quality(1920, 60))),
            Message.Playback(58),
            Message.Pause(true),
            Message.Pairing,
            Message.Proof("ab"),
            Message.WrongPin,
            Message.Bye,
        ).forEach {
            assertFalse(it.encode().contains('\n'))
            assertEquals(it, decodeMessage(it.encode()))
        }
    }

    private class Memory(override val ownId: String) : Pairings {
        val keys = java.util.concurrent.ConcurrentHashMap<String, ByteArray>()
        override fun keyFor(id: String) = keys[id]
        override fun save(id: String, name: String, key: ByteArray) { keys[id] = key }
    }

    private val phoneKeys = Memory("phone")
    private val tvKeys = Memory("tv")
    private val phoneDevice = Device("Phone", listOf(Quality(1920, 60)), phoneKeys)
    private val tvDevice = Device("TV", listOf(Quality(1280, 60)), tvKeys)

    private fun pairBeforehand() = ByteArray(32) { 7 }.let { phoneKeys.keys["tv"] = it; tvKeys.keys["phone"] = it }

    /** Runs [phone] against a TV that shows [pins], and returns what the TV made of it. */
    private fun meet(
        pins: CompletableFuture<String> = CompletableFuture(),
        busy: String? = null,
        resuming: Boolean = false,
        phone: (SignalingConnection) -> Unit,
    ): Result<SignalingConnection> = SignalingServer(tvDevice, 0).use { server ->
        val tv = CompletableFuture.supplyAsync {
            val connection = server.accept()!!
            runCatching { connection.apply { authenticateSender { pins.complete(it); busy } } }
                .onFailure { connection.close() }
        }
        SignalingConnection.connect(Address("127.0.0.1", server.port), phoneDevice, resuming).use { phone(it); tv.await() }
    }

    @Test
    fun `pairing with the right PIN is remembered by both`() {
        val pin = CompletableFuture<String>()
        meet(pin) { phone ->
            assertEquals("TV", phone.peerName)
            assertEquals(tvDevice.supported, phone.peerSupports)
            assertTrue(phone.needsPairing)
            phone.requestPairing()
            assertTrue(pin.await().matches(Regex("[0-9]{6}")))
            assertTrue(phone.tryPin(pin.await()))
        }.getOrThrow().let {
            assertEquals("Phone", it.peerName)
            assertEquals(phoneDevice.supported, it.peerSupports)
        }
        assertTrue(phoneKeys.keys["tv"]!!.contentEquals(tvKeys.keys["phone"]!!))

        meet { phone ->
            assertFalse(phone.needsPairing)
            phone.prove()
        }.getOrThrow()
    }

    @Test
    fun `three wrong PINs end the attempt and nothing is saved`() {
        val pin = CompletableFuture<String>()
        val result = meet(pin) { phone ->
            phone.requestPairing()
            val wrong = if (pin.await() == "000000") "000001" else "000000"
            assertFalse(phone.tryPin(wrong))
            assertFalse(phone.tryPin(wrong))
            assertFailsWith<RejectedException> { phone.tryPin(wrong) }
        }
        assertTrue(result.isFailure)
        assertTrue(phoneKeys.keys.isEmpty() && tvKeys.keys.isEmpty())
    }

    @Test
    fun `a wrong PIN can be corrected`() {
        val pin = CompletableFuture<String>()
        meet(pin) { phone ->
            phone.requestPairing()
            assertFalse(phone.tryPin("x"))
            assertTrue(phone.tryPin(pin.await()))
        }.getOrThrow()
    }

    @Test
    fun `a sender with the wrong key is turned away`() {
        pairBeforehand()
        phoneKeys.keys["tv"] = ByteArray(32)
        assertTrue(meet { assertFailsWith<RejectedException> { it.prove() } }.isFailure)
    }

    @Test
    fun `a sender that skips pairing is turned away`() {
        assertTrue(meet { it.send(Message.Offer("let me in")); assertNull(runCatching { it.receive() }.getOrNull()) }.isFailure)
    }

    @Test
    fun `a receiver that only pretends to be paired is noticed`() {
        pairBeforehand()
        java.net.ServerSocket(0).use { fake ->
            CompletableFuture.runAsync {
                fake.accept().let { socket ->
                    val lines = socket.getInputStream().bufferedReader()
                    fun say(message: Message) = socket.getOutputStream().write((message.encode() + "\n").toByteArray())
                    lines.readLine()
                    say(Message.Hello(PROTOCOL_VERSION, "TV", emptyList(), "tv", KeyExchange().publicKey, known = true))
                    lines.readLine()
                    say(Message.Proof("00".repeat(32)))
                }
            }
            SignalingConnection.connect(Address("127.0.0.1", fake.localPort), phoneDevice).use {
                assertFailsWith<RejectedException> { it.prove() }
            }
        }
    }

    @Test
    fun `a receiver knows a returning sender from a new one`() {
        pairBeforehand()
        assertFalse(meet { it.prove() }.getOrThrow().isResuming)
        val returning = meet(resuming = true) { it.prove() }.getOrThrow()
        assertTrue(returning.isResuming)
        assertEquals("phone", returning.peerId)
    }

    @Test
    fun `a returning sender must still be paired`() {
        pairBeforehand()
        phoneKeys.keys["tv"] = ByteArray(32) { 8 }
        assertTrue(meet(resuming = true) { runCatching { it.prove() } }.isFailure)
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
                it.prove()
                block(it, tv.await())
            }
        }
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
    fun `changed, repeated and unencrypted lines are refused`() {
        val secret = SessionSecret(ByteArray(32))
        val send = secret.cipher("sender", ByteArray(32))
        val first = send.encrypt("one")
        val second = send.encrypt("two")
        assertFalse(first.contains("one".toByteArray().toHex()))
        fun receiver() = secret.cipher("sender", ByteArray(32))
        receiver().let {
            assertEquals("one", it.decrypt(first))
            assertEquals("two", it.decrypt(second))
        }
        assertFailsWith<IOException> { receiver().apply { decrypt(first) }.decrypt(first) }
        assertFailsWith<IOException> { receiver().decrypt(second) }
        assertFailsWith<IOException> { receiver().decrypt((if (first[0] == '0') "1" else "0") + first.drop(1)) }
        assertFailsWith<IOException> { receiver().decrypt(Message.Bye.encode()) }
        assertFailsWith<IOException> { secret.cipher("receiver", ByteArray(32)).decrypt(first) }
    }

    @Test
    fun `a listener can't derive the secret and unusable keys are refused`() {
        val a = KeyExchange()
        val b = KeyExchange()
        val pin = "123456".toByteArray()
        val proof = a.agree(b.publicKey, "t").proof("sender", pin)
        assertTrue(b.agree(a.publicKey, "t").checkProof("sender", pin, proof))
        assertFalse(b.agree(a.publicKey, "changed").checkProof("sender", pin, proof))
        assertFalse(KeyExchange().agree(a.publicKey, "t").checkProof("sender", pin, proof))
        listOf("", "zz", "00", a.publicKey.dropLast(2)).forEach { assertFailsWith<IOException>(it) { a.agree(it, "t") } }
    }

    @Test
    fun `junk connections do not stop the next real sender`() {
        SignalingServer(tvDevice, 0).use { server ->
            val accepted = CompletableFuture.supplyAsync { server.accept()!! }
            listOf("GET / HTTP/1.1\n", Message.Hello(PROTOCOL_VERSION, "x", key = "junk").encode() + "\n").forEach { junk ->
                Socket("127.0.0.1", server.port).use { it.getOutputStream().write(junk.toByteArray()) }
            }
            SignalingConnection.connect(Address("127.0.0.1", server.port), phoneDevice).use {
                assertEquals("Phone", accepted.await().peerName)
            }
        }
    }

    @Test
    fun `a version from before pairing is rejected with a reason`() {
        SignalingServer(tvDevice, 0).use { server ->
            CompletableFuture.runAsync { server.accept() }
            Socket("127.0.0.1", server.port).use { socket ->
                socket.getOutputStream().write(("""{"type":"hello","protocol":1,"name":"Old"}""" + "\n").toByteArray())
                assertIs<Message.Reject>(decodeMessage(socket.getInputStream().bufferedReader().readLine()))
            }
        }
    }

    @Test
    fun `an endless message is refused`() {
        SignalingServer(tvDevice, 0).use { server ->
            val tv = CompletableFuture.supplyAsync { server.accept()!! }
            val phone = CompletableFuture.supplyAsync { SignalingConnection.connect(Address("127.0.0.1", server.port), phoneDevice) }
            phone.await().use {
                CompletableFuture.runAsync { runCatching { it.send(Message.Offer("a".repeat(400_000))) } }
                assertFailsWith<IOException> { tv.await().receive() }
                tv.await().close()
            }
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
