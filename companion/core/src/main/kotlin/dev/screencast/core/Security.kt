package dev.screencast.core

import java.io.IOException
import java.security.GeneralSecurityException
import java.security.KeyFactory
import java.security.KeyPairGenerator
import java.security.MessageDigest
import java.security.SecureRandom
import java.security.spec.ECGenParameterSpec
import java.security.spec.X509EncodedKeySpec
import javax.crypto.Cipher
import javax.crypto.KeyAgreement
import javax.crypto.Mac
import javax.crypto.spec.GCMParameterSpec
import javax.crypto.spec.SecretKeySpec

/** Where a device keeps the keys it shares with the devices it has paired with. */
interface Pairings {
    /** A random name for this installation, which stays the same. */
    val ownId: String
    fun keyFor(id: String): ByteArray?
    fun save(id: String, name: String, key: ByteArray)
}

fun ByteArray.toHex(): String = joinToString("") { "%02x".format(it) }

fun String.hexToBytes(): ByteArray {
    require(length % 2 == 0 && all { it in '0'..'9' || it in 'a'..'f' }) { "Not hex" }
    return ByteArray(length / 2) { substring(it * 2, it * 2 + 2).toInt(16).toByte() }
}

fun randomHex(bytes: Int): String = randomBytes(bytes).toHex()

internal fun randomBytes(count: Int): ByteArray = ByteArray(count).also(SecureRandom()::nextBytes)

internal fun newPin(): Int = SecureRandom().nextInt(1_000_000)

/** Enough bits for six digits. */
internal const val PIN_BITS = 20

/** The side that opened the connection, or the one that answered it. */
internal enum class Side(val id: String) {
    Caller("caller"),
    Answerer("answerer");

    val other: Side get() = if (this == Caller) Answerer else Caller
}

/** One side of a key exchange. Someone listening in sees both public keys but can't work out the secret. */
internal class KeyExchange {
    private val pair = KeyPairGenerator.getInstance("EC").apply { initialize(ECGenParameterSpec("secp256r1")) }.generateKeyPair()
    val publicKey: String = pair.public.encoded.toHex()

    /** [said] is everything said so far, so changing any of it on the way gives the two sides different secrets. */
    fun agree(peerPublicKey: String, vararg said: ByteArray): SessionSecret = try {
        val peer = KeyFactory.getInstance("EC").generatePublic(X509EncodedKeySpec(peerPublicKey.hexToBytes()))
        val shared = KeyAgreement.getInstance("ECDH").apply { init(pair.private); doPhase(peer, true) }.generateSecret()
        val all = MessageDigest.getInstance("SHA-256")
        said.forEach {
            all.update(littleEndian(it.size.toLong(), 8))
            all.update(it)
        }
        SessionSecret(hmac(shared, all.digest()))
    } catch (e: Exception) {
        if (e !is GeneralSecurityException && e !is IllegalArgumentException) throw e
        throw IOException("The other device sent an unusable key", e)
    }
}

/**
 * Known only to the two ends of one connection. Everything else is derived from it.
 *
 * A PIN only has a million possibilities, so nothing that is made from the whole PIN may ever be sent: someone in
 * between could try them all. Instead, both sides show that they know it one bit at a time, as Bluetooth does. For each
 * bit, both first [commit] to it, and only then reveal what they committed to. Someone in between has to guess each bit
 * before seeing it, and the first wrong guess ends the attempt.
 */
internal class SessionSecret(private val secret: ByteArray) {
    /** Shows that [side] has the pairing key without revealing it. */
    fun proof(side: Side, pairingKey: ByteArray): String = derive("proof", side.id, pairingKey).toHex()

    fun checkProof(side: Side, pairingKey: ByteArray, proof: String): Boolean = same(proof(side, pairingKey), proof)

    /** For the next connections, after the PIN was right. */
    fun newPairingKey(): ByteArray = derive("pairing", "both", ByteArray(0))

    /** Encrypts what [side] sends. */
    fun cipher(side: Side, pairingKey: ByteArray) = FrameCipher(derive("cipher", side.id, pairingKey))

    /** Settles on a bit of the PIN without showing it, until [nonce] is revealed. */
    fun commit(side: Side, pin: Int, bit: Int, nonce: ByteArray): String {
        val value = (pin shr bit and 1).toByte()
        return hmac(nonce, secret + side.id.toByteArray() + byteArrayOf(0, bit.toByte(), value)).toHex()
    }

    fun checkCommit(side: Side, pin: Int, bit: Int, commit: String, nonce: String): Boolean {
        val bytes = runCatching { nonce.hexToBytes() }.getOrNull()?.takeIf { it.size == 32 } ?: return false
        return same(commit(side, pin, bit, bytes), commit)
    }

    private fun same(a: String, b: String) = MessageDigest.isEqual(a.toByteArray(), b.toByteArray())

    private fun derive(purpose: String, side: String, input: ByteArray) =
        hmac(secret, purpose.toByteArray() + 0 + side.toByteArray() + 0 + input)
}

/** Encrypts what is sent in one direction. Anything changed, repeated or reordered on the way fails to decrypt. */
internal class FrameCipher(key: ByteArray) {
    private val key = SecretKeySpec(key, "AES")
    private var count = 0L

    fun encrypt(data: ByteArray): ByteArray = run(Cipher.ENCRYPT_MODE, data)

    fun decrypt(data: ByteArray): ByteArray = try {
        run(Cipher.DECRYPT_MODE, data)
    } catch (e: GeneralSecurityException) {
        throw IOException("Something was damaged or changed on the way", e)
    }

    private fun run(mode: Int, data: ByteArray): ByteArray {
        val nonce = littleEndian(count++, 12)
        return Cipher.getInstance("AES/GCM/NoPadding").apply { init(mode, key, GCMParameterSpec(128, nonce)) }.doFinal(data)
    }
}

internal fun littleEndian(number: Long, bytes: Int) =
    ByteArray(bytes) { if (it < 8) (number shr (it * 8)).toByte() else 0 }

private fun hmac(key: ByteArray, data: ByteArray): ByteArray =
    Mac.getInstance("HmacSHA256").apply { init(SecretKeySpec(key, "HmacSHA256")) }.doFinal(data)
