package dev.screencast.core

data class Address(val host: String, val port: Int = DEFAULT_PORT) {
    companion object {
        /** Accepts "192.168.1.20" or "192.168.1.20:27800". Returns null if it can't be an address. */
        fun parse(text: String): Address? {
            val parts = text.trim().split(":")
            val host = parts[0]
            if (host.isEmpty() || host.any { it.isWhitespace() || it == '/' }) return null
            return when (parts.size) {
                1 -> Address(host)
                2 -> parts[1].toIntOrNull()?.takeIf { it in 1..65535 }?.let { Address(host, it) }
                else -> null
            }
        }
    }
}
