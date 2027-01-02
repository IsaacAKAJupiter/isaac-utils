package dev.screencast.core

import java.io.ByteArrayOutputStream
import java.io.IOException
import java.io.OutputStream
import java.util.concurrent.CompletableFuture
import java.util.concurrent.TimeUnit
import kotlin.random.Random
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertNull
import kotlin.test.assertTrue

class SharingTest {
    private class Memory(override val ownId: String, val other: String) : Pairings {
        override fun keyFor(id: String) = ByteArray(32) { 7 }.takeIf { id == other }
        override fun save(id: String, name: String, key: ByteArray) = Unit
    }

    private val can = listOf(CAN_TEXT, CAN_FILES)
    private val one = Device("One", emptyList(), Memory("aa", "bb"), can)
    private val two = Device("Two", emptyList(), Memory("bb", "aa"), can)

    private class Folder : Inbox {
        val saved = linkedMapOf<String, ByteArray>()
        var discarded = 0
        private var now: Pair<String, ByteArrayOutputStream>? = null
        override fun start(file: Listed): OutputStream = ByteArrayOutputStream().also { now = file.path to it }
        override fun finish() { now!!.let { (name, data) -> saved[name] = data.toByteArray() } }
        override fun discard() { discarded++ }
    }

    private fun file(name: String, data: ByteArray, size: Int = data.size) =
        Outgoing(Listed(name, size.toLong(), 5)) { data.inputStream() }

    private fun <T> between(receive: (SignalingConnection) -> Unit, send: (SignalingConnection) -> T): Pair<Result<T>, Result<Unit>> =
        SignalingServer(two, 0).use { server ->
            val there = CompletableFuture.supplyAsync {
                runCatching { server.accept()!!.use { it.authenticateSender { "no" }; receive(it) } }
            }
            val here = runCatching {
                SignalingConnection.connect(Address("127.0.0.1", server.port), one, 1234).use { assertTrue(it.prove()); send(it) }
            }
            here to there.get(30, TimeUnit.SECONDS)
        }

    private val files = listOf(
        file("big.bin", Random(1).nextBytes(3_000_000)),
        file("empty", ByteArray(0)),
        file("folder/small.txt", "hello".toByteArray()),
    )

    private fun check(folder: Folder) {
        assertEquals(files.map { it.listed.path }, folder.saved.keys.toList())
        files.forEach { assertContentEquals(it.open().readBytes(), folder.saved[it.listed.path]) }
    }

    @Test
    fun `text arrives`() {
        val (sent, got) = between({
            assertEquals(Address("127.0.0.1", 1234), it.peerAddress)
            assertEquals(Message.Text("1", "héllo"), it.awaitNext())
            it.confirm("1")
        }) { it.sendText("1", "héllo") }
        sent.getOrThrow()
        got.getOrThrow()
    }

    @Test
    fun `files carry on after the connection breaks`() {
        val folder = Folder()
        lateinit var incoming: Incoming
        val (first, _) = between({
            incoming = Incoming(it.awaitNext() as Message.Files, folder)
            it.receiveFiles(incoming, "Two", { true }) { done -> if (done > 1_000_000) throw IOException("cable pulled") }
        }) { it.sendFiles("1", files, "One") }
        assertTrue(isLostConnection(first.exceptionOrNull()!!))
        assertTrue(incoming.done > 1_000_000)

        val progress = mutableListOf<Long>()
        val (second, got) = between({
            assertEquals(incoming.offer, it.awaitNext())
            it.receiveFiles(incoming, "Two", { true })
            it.confirm("1")
        }) { it.sendFiles("1", files, "One", progress = progress::add) }
        second.getOrThrow()
        got.getOrThrow()
        assertEquals(progress.first(), progress.min())
        assertTrue(progress.first() > 1_000_000)
        assertEquals(3_000_005, progress.last())
        check(folder)
    }

    @Test
    fun `either side can stop it and the other hears why`() {
        val (refused, _) = between({
            it.receiveFiles(Incoming(it.awaitNext() as Message.Files, Folder()), "Two", { false }, { true })
        }) { it.sendFiles("1", files, "One") }
        assertEquals("Two cancelled it.", assertFailsWith<EndedException> { refused.getOrThrow() }.message)

        val folder = Folder()
        val (stopped, heard) = between({
            Incoming(it.awaitNext() as Message.Files, folder).use { incoming -> it.receiveFiles(incoming, "Two", { true }) }
        }) { c ->
            var sent = 0L
            c.sendFiles("1", files, "One", { sent > 500_000 }) { sent = it }
        }
        assertFailsWith<StoppedException> { stopped.getOrThrow() }
        assertEquals("One cancelled it.", assertFailsWith<EndedException> { heard.getOrThrow() }.message)
        assertEquals(1, folder.discarded)
    }

    @Test
    fun `a file that changed isn't passed off as complete`() {
        for (claimed in listOf(2, 9)) {
            val folder = Folder()
            val (sent, got) = between({
                it.receiveFiles(Incoming(it.awaitNext() as Message.Files, folder), "Two", { true })
            }) { it.sendFiles("1", listOf(file("a", "hello".toByteArray(), claimed)), "One") }
            assertFailsWith<LocalException> { sent.getOrThrow() }
            assertEquals("a changed while it was sent.", assertFailsWith<EndedException> { got.getOrThrow() }.message)
            assertTrue(folder.saved.isEmpty())
        }
    }

    @Test
    fun `names can't lead out of the folder`() {
        assertEquals(listOf("_", "_", "a_b", "c.txt"), safePath("../.. /a:b\\c.txt"))
        assertEquals(listOf("_", "etc"), safePath("/etc"))
        val long = safePath("é".repeat(300) + ".jpeg").single()
        assertTrue(long.endsWith("é.jpeg") && long.toByteArray().size in 190..200)
    }

    private fun hex(text: String) = text.filterNot { it.isWhitespace() }.lowercase().hexToBytes()

    private fun part(marker: String, content: ByteArray) =
        hex("ff$marker") + byteArrayOf((content.size + 2 shr 8).toByte(), (content.size + 2).toByte()) + content

    @Test
    fun `a JPEG keeps its picture and turn but not its details`() {
        val turned = "Exif\u0000\u0000".toByteArray() +
            hex("49492a00 08000000 0200 0f01 0200 04000000 41424300 1201 0300 01000000 06000000 00000000") + "GPS".toByteArray()
        val start = hex("ffd8")
        val look = part("e0", "JFIF".toByteArray())
        val colours = part("e2", "ICC_PROFILE\u0000x".toByteArray())
        val picture = part("db", ByteArray(64)) + part("da", ByteArray(4)) + hex("12ff00 34ffd0 56") +
            part("da", ByteArray(4)) + hex("78ffd9")
        val clean = withoutDetails(
            start + look + part("e1", turned) + part("e1", "http://ns.adobe.com/xap".toByteArray()) + colours +
                part("e2", "MPF\u0000".toByteArray()) + part("fe", "note".toByteArray()) + picture + "a video".toByteArray()
        )!!
        val turn = part("e1", "Exif\u0000\u0000".toByteArray() + hex("4d4d002a 00000008 0001 0112 0003 00000001 0006 0000 00000000"))
        assertContentEquals(start + look + turn + colours + picture, clean)
        // What it wrote can be read again.
        assertContentEquals(clean, withoutDetails(clean))
        assertFailsWith<IOException> { withoutDetails(clean.copyOf(clean.size - 1)) }
    }

    @Test
    fun `a PNG keeps its picture but not its details`() {
        fun chunk(kind: String, size: Int) = littleEndian(size.toLong(), 4).reversedArray() + kind.toByteArray() + ByteArray(size + 4) { 9 }
        val start = hex("89504e470d0a1a0a")
        val clean = withoutDetails(start + chunk("IHDR", 13) + chunk("eXIf", 30) + chunk("tEXt", 3) + chunk("IDAT", 70_000) + chunk("IEND", 0))
        assertContentEquals(start + chunk("IHDR", 13) + chunk("IDAT", 70_000) + chunk("IEND", 0), clean)
        assertNull(withoutDetails("something else".toByteArray()))
    }
}
