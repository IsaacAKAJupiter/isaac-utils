package dev.screencast.app

import android.content.Context
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import android.os.Build
import android.util.Log
import dev.screencast.core.Address
import dev.screencast.core.CAN_CAST
import java.net.Inet4Address
import kotlin.coroutines.resume
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.channels.awaitClose
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.callbackFlow
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withTimeoutOrNull

data class FoundReceiver(val id: String, val name: String, val address: Address, val can: List<String> = listOf(CAN_CAST))

/** Lets devices on the same network find each other without typing an address (mDNS). */
object Discovery {
    private const val TAG = "Screencast"
    private const val TYPE = "_isaac-utils._tcp"

    private fun manager(context: Context) = context.applicationContext.getSystemService(NsdManager::class.java)

    /** Announces this device and what it [can] do right now, until the returned function is called. */
    fun announce(context: Context, port: Int, can: List<String>): () -> Unit {
        val info = NsdServiceInfo().apply {
            serviceName = deviceName(context)
            serviceType = TYPE
            setPort(port)
            setAttribute("id", PairingStore(context).ownId)
            setAttribute("can", can.joinToString(","))
        }
        val listener = object : NsdManager.RegistrationListener {
            override fun onServiceRegistered(info: NsdServiceInfo) { Log.i(TAG, "Announced as ${info.serviceName}") }
            override fun onRegistrationFailed(info: NsdServiceInfo, error: Int) { Log.w(TAG, "Could not announce: $error") }
            override fun onServiceUnregistered(info: NsdServiceInfo) = Unit
            override fun onUnregistrationFailed(info: NsdServiceInfo, error: Int) = Unit
        }
        // Typing the address still works if this fails.
        runCatching { manager(context).registerService(info, NsdManager.PROTOCOL_DNS_SD, listener) }
            .onFailure { Log.w(TAG, "Could not announce", it) }
        return { runCatching { manager(context).unregisterService(listener) } }
    }

    /** The receivers on this network, updated as they come and go. */
    fun receivers(context: Context): Flow<List<FoundReceiver>> =
        devices(context, CAN_CAST)

    /** The devices on this network that can do [what]. */
    fun devices(context: Context, what: String): Flow<List<FoundReceiver>> =
        announcements(context).map { all -> all.filter { what in it.can }.distinctBy { it.id }.sortedBy { it.name } }

    /** All devices, and one that changed its address may also still be listed with the old one. */
    fun announcements(context: Context): Flow<List<FoundReceiver>> = callbackFlow {
        val ownId = PairingStore(context).ownId
        val changes = Channel<Pair<NsdServiceInfo, Boolean>>(Channel.UNLIMITED)
        val listener = object : NsdManager.DiscoveryListener {
            override fun onServiceFound(info: NsdServiceInfo) { changes.trySend(info to true) }
            override fun onServiceLost(info: NsdServiceInfo) { changes.trySend(info to false) }
            override fun onDiscoveryStarted(type: String) = Unit
            override fun onDiscoveryStopped(type: String) = Unit
            override fun onStartDiscoveryFailed(type: String, error: Int) { Log.w(TAG, "Could not look for TVs: $error") }
            override fun onStopDiscoveryFailed(type: String, error: Int) = Unit
        }
        trySend(emptyList())
        // One at a time, because older Android versions refuse to look up two at once.
        launch {
            val found = linkedMapOf<String, FoundReceiver>()
            for ((info, present) in changes) {
                val receiver = if (present) lookUp(context, info) else null
                if (receiver != null && receiver.id != ownId) found[info.serviceName] = receiver
                else found.remove(info.serviceName)
                send(found.values.toList())
            }
        }
        runCatching { manager(context).discoverServices(TYPE, NsdManager.PROTOCOL_DNS_SD, listener) }
            .onFailure { Log.w(TAG, "Could not look for TVs", it) }
        awaitClose { runCatching { manager(context).stopServiceDiscovery(listener) } }
    }

    private suspend fun lookUp(context: Context, info: NsdServiceInfo): FoundReceiver? = withTimeoutOrNull(5_000) {
        val details = suspendCancellableCoroutine<NsdServiceInfo?> { waiting ->
            @Suppress("DEPRECATION") // The replacement needs Android 14.
            manager(context).resolveService(info, object : NsdManager.ResolveListener {
                override fun onServiceResolved(info: NsdServiceInfo) { if (waiting.isActive) waiting.resume(info) }
                override fun onResolveFailed(info: NsdServiceInfo, error: Int) {
                    Log.w(TAG, "Could not look up ${info.serviceName}: $error")
                    if (waiting.isActive) waiting.resume(null)
                }
            })
        } ?: return@withTimeoutOrNull null
        @Suppress("DEPRECATION")
        val hosts = if (Build.VERSION.SDK_INT >= 34) details.hostAddresses else listOfNotNull(details.host)
        val host = hosts.firstOrNull { it is Inet4Address }?.hostAddress ?: return@withTimeoutOrNull null
        val can = details.attributes["can"]?.let { String(it) }.orEmpty().split(',')
        val id = details.attributes["id"]?.let { String(it) } ?: return@withTimeoutOrNull null
        FoundReceiver(id, info.serviceName, Address(host, details.port), can)
    }
}
