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

fun randomHex(bytes: Int): String = ByteArray(bytes).also(SecureRandom()::nextBytes).toHex()

internal fun newPin(): String = "%06d".format(SecureRandom().nextInt(1_000_000))

/** One side of a key exchange. Someone listening in sees both public keys but can't work out the secret. */
internal class KeyExchange {
    private val pair = KeyPairGenerator.getInstance("EC").apply { initialize(ECGenParameterSpec("secp256r1")) }.generateKeyPair()
    val publicKey: String = pair.public.encoded.toHex()

    /** [transcript] is everything said so far, so changing any of it on the way gives the two sides different secrets. */
    fun agree(peerPublicKey: String, transcript: String): SessionSecret = try {
        val peer = KeyFactory.getInstance("EC").generatePublic(X509EncodedKeySpec(peerPublicKey.hexToBytes()))
        val shared = KeyAgreement.getInstance("ECDH").apply { init(pair.private); doPhase(peer, true) }.generateSecret()
        SessionSecret(hmac(shared, MessageDigest.getInstance("SHA-256").digest(transcript.toByteArray())))
    } catch (e: Exception) {
        if (e !is GeneralSecurityException && e !is IllegalArgumentException) throw e
        throw IOException("The other device sent an unusable key", e)
    }
}

/** Known only to the two ends of one connection. Everything else is derived from it. */
internal class SessionSecret(private val secret: ByteArray) {
    /** Shows that the [side] knows [shared] (a PIN or a pairing key) without revealing it. */
    fun proof(side: String, shared: ByteArray): String = derive("proof-$side", shared).toHex()

    fun checkProof(side: String, shared: ByteArray, proof: String): Boolean =
        MessageDigest.isEqual(proof(side, shared).toByteArray(), proof.toByteArray())

    fun newPairingKey(): ByteArray = derive("pairing", ByteArray(0))

    fun cipher(side: String, pairingKey: ByteArray) = LineCipher(derive("cipher-$side", pairingKey))

    private fun derive(purpose: String, input: ByteArray) = hmac(secret, purpose.toByteArray() + 0 + input)
}

/** Encrypts lines sent in one direction. Lines that were changed, repeated or reordered fail to decrypt. */
internal class LineCipher(key: ByteArray) {
    private val key = SecretKeySpec(key, "AES")
    private var count = 0L

    fun encrypt(line: String): String = run(Cipher.ENCRYPT_MODE, line.toByteArray()).toHex()

    fun decrypt(line: String): String = try {
        String(run(Cipher.DECRYPT_MODE, line.hexToBytes()))
    } catch (e: Exception) {
        if (e !is GeneralSecurityException && e !is IllegalArgumentException) throw e
        throw IOException("A message was damaged or changed on the way", e)
    }

    private fun run(mode: Int, data: ByteArray): ByteArray {
        val number = count++
        val nonce = ByteArray(12) { if (it < 8) (number shr (it * 8)).toByte() else 0 }
        return Cipher.getInstance("AES/GCM/NoPadding").apply { init(mode, key, GCMParameterSpec(128, nonce)) }.doFinal(data)
    }
}

private fun hmac(key: ByteArray, data: ByteArray): ByteArray =
    Mac.getInstance("HmacSHA256").apply { init(SecretKeySpec(key, "HmacSHA256")) }.doFinal(data)
