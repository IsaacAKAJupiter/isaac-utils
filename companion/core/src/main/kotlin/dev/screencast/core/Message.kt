package dev.screencast.core

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json

const val PROTOCOL_VERSION = 2

/** How long a sender keeps trying to get a lost cast back. */
const val RECONNECT_MS = 60_000L

/** Below 32768, because Android lends higher ports to any app that opens a connection. */
const val DEFAULT_PORT = 27800

/**
 * Everything a sender and receiver say to each other while setting up a cast.
 * Each message is one JSON object, so a TV web page can speak the same protocol later.
 */
@Serializable
sealed interface Message {
    @Serializable @SerialName("hello")
    data class Hello(
        val protocol: Int,
        val name: String,
        /** What this device can send or show. */
        val supported: List<Quality> = emptyList(),
        val id: String = "",
        /** For agreeing on a secret. New for every connection. */
        val key: String = "",
        /** From the receiver: whether it remembers pairing with this sender. */
        val known: Boolean = false,
        /** From the sender: whether it wants to carry on a cast that lost its connection. */
        val resuming: Boolean = false,
    ) : Message

    @Serializable @SerialName("reject")
    data class Reject(val reason: String) : Message

    /** From the sender, asks to pair. From the receiver, says its PIN is showing. */
    @Serializable @SerialName("pairing")
    data object Pairing : Message

    /** Shows knowledge of the PIN or pairing key without giving it away. */
    @Serializable @SerialName("proof")
    data class Proof(val value: String) : Message

    @Serializable @SerialName("wrong-pin")
    data object WrongPin : Message

    @Serializable @SerialName("offer")
    data class Offer(val sdp: String) : Message

    @Serializable @SerialName("answer")
    data class Answer(val sdp: String) : Message

    @Serializable @SerialName("candidate")
    data class Candidate(val mid: String?, val index: Int, val candidate: String) : Message

    /** Sent by the receiver every second. */
    @Serializable @SerialName("playback")
    data class Playback(val fps: Int) : Message

    /** From the receiver, a request. From the sender, whether the cast is paused now. */
    @Serializable @SerialName("pause")
    data class Pause(val on: Boolean) : Message

    @Serializable @SerialName("bye")
    data object Bye : Message
}

private val json = Json { ignoreUnknownKeys = true }

fun Message.encode(): String = json.encodeToString(Message.serializer(), this)
fun decodeMessage(text: String): Message = json.decodeFromString(Message.serializer(), text)
