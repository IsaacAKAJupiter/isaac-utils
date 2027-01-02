package dev.screencast.core

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
import kotlinx.serialization.modules.SerializersModule
import kotlinx.serialization.modules.polymorphic

const val PROTOCOL_VERSION = 3

/** How long a sender keeps trying to get a lost cast back. */
const val RECONNECT_MS = 60_000L

/** Below 32768, because Android lends higher ports to any app that opens a connection. */
const val DEFAULT_PORT = 27800

/** A device that can show a cast, or play its sound. */
const val CAN_CAST = "cast"

/** A device that takes text. */
const val CAN_TEXT = "text"

/** A device that takes files. */
const val CAN_FILES = "files"

/** A computer that puts pictures on its clipboard. */
const val CAN_PICTURES = "pictures"

/** A phone that can be asked for a picture, which its user then takes or not. */
const val CAN_ASK_CAMERA = "camera"

/** A file that is going to be sent. */
@Serializable
data class Listed(
    /** Starts with the name of the file or folder that the user chose. Always with slashes. */
    val path: String,
    val size: Long,
    /** Milliseconds since 1970, or 0. */
    val modified: Long = 0,
)

/** What devices say before the connection is encrypted. */
@Serializable
internal sealed interface Step {
    @Serializable @SerialName("hello")
    data class Hello(
        val protocol: Int = 0,
        val id: String = "",
        val name: String = "",
        /** Where this device answers others, or 0. */
        val port: Int = 0,
        /** What it can do, such as [CAN_CAST]. */
        val can: List<String> = emptyList(),
        /** For agreeing on a secret. New for every connection. */
        val key: String = "",
    ) : Step

    /** Shows that it has the pairing key without giving it away. */
    @Serializable @SerialName("proof")
    data class Proof(val value: String) : Step

    /** The answerer doesn't know the caller, or has another key for it. */
    @Serializable @SerialName("not-paired")
    data object NotPaired : Step

    /** From the caller, asks to pair. From the answerer, says its PIN is showing. */
    @Serializable @SerialName("pairing")
    data object Pairing : Step

    @Serializable @SerialName("commit")
    data class Commit(val value: String) : Step

    @Serializable @SerialName("reveal")
    data class Reveal(val value: String) : Step

    /** The answerer shows a new one. */
    @Serializable @SerialName("wrong-pin")
    data object WrongPin : Step

    /** The reason is meant for the user. */
    @Serializable @SerialName("reject")
    data class Reject(val reason: String) : Step
}

/** What paired devices say to each other. */
@Serializable
sealed interface Message {
    /** From the sender, asks to cast. From the receiver, says that it may. */
    @Serializable @SerialName("cast")
    data class Cast(
        /** Carries on a cast that lost its connection. */
        val resuming: Boolean = false,
        /** What this device can send or show. */
        val supported: List<Quality> = emptyList(),
    ) : Message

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

    @Serializable @SerialName("text")
    data class Text(val id: String, val text: String) : Message

    /** Files that the sender wants to send. They follow in this order, as data, once the other side accepts them. */
    @Serializable @SerialName("files")
    data class Files(
        val id: String,
        val files: List<Listed>,
        val folders: List<String> = emptyList(),
        /** It's one picture, which was just taken for the clipboard. */
        val picture: Boolean = false,
    ) : Message {
        val size: Long get() = files.sumOf { it.size }
    }

    @Serializable @SerialName("accepted")
    data class Accepted(
        val id: String,
        /** So many files are there already, from before the connection broke, and so many bytes of the next one. */
        val complete: Int = 0,
        val partial: Long = 0,
    ) : Message

    /** A computer asks the user of this phone to take a picture for it. */
    @Serializable @SerialName("ask-picture")
    data class AskPicture(val id: String) : Message

    /** All data of a file has been sent. The hash is SHA-256, in hex. */
    @Serializable @SerialName("file-end")
    data class FileEnd(val hash: String) : Message

    /** The item with that ID arrived. */
    @Serializable @SerialName("received")
    data class Received(val id: String) : Message

    /** Either side gave up, or didn't want it. The reason is meant for the user. */
    @Serializable @SerialName("ended")
    data class Ended(val id: String, val reason: String) : Message

    /** Said now and then while there is nothing else to say. */
    @Serializable @SerialName("still-here")
    data object StillHere : Message

    /** From a newer version, or for something that this one doesn't do. */
    @Serializable @SerialName("unknown")
    data object Unknown : Message
}

private val json = Json {
    ignoreUnknownKeys = true
    encodeDefaults = true
    serializersModule = SerializersModule {
        polymorphic(Message::class) { defaultDeserializer { Message.Unknown.serializer() } }
    }
}

internal fun Step.encode(): String = json.encodeToString(Step.serializer(), this)
internal fun decodeStep(text: String): Step = json.decodeFromString(Step.serializer(), text)

fun Message.encode(): String = json.encodeToString(Message.serializer(), this)
fun decodeMessage(text: String): Message = json.decodeFromString(Message.serializer(), text)
