package dev.screencast.app

import android.Manifest
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts.OpenMultipleDocuments
import androidx.activity.result.contract.ActivityResultContracts.RequestMultiplePermissions
import androidx.activity.result.contract.ActivityResultContracts.RequestPermission
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Card
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.content.IntentCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import dev.screencast.core.Address
import dev.screencast.core.CAN_FILES
import dev.screencast.core.CAN_PICTURES
import dev.screencast.core.CAN_TEXT
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/** Opens from the Share menu, to pick where it goes. */
class ShareActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val bars = SystemBarStyle.dark(android.graphics.Color.TRANSPARENT) // The app is always dark.
        enableEdgeToEdge(bars, bars)
        val one = IntentCompat.getParcelableExtra(intent, Intent.EXTRA_STREAM, Uri::class.java)
        val files = if (intent.action == Intent.ACTION_SEND_MULTIPLE) {
            IntentCompat.getParcelableArrayListExtra(intent, Intent.EXTRA_STREAM, Uri::class.java).orEmpty()
        } else listOfNotNull(one)
        // Only what other apps offer, so that none of them can have this app's own files sent.
        val shared = files.filter { it.scheme == "content" }
        val text = intent.getCharSequenceExtra(Intent.EXTRA_TEXT)?.toString()?.takeIf { it.isNotBlank() }
        if (shared.isEmpty() && text == null) {
            Toast.makeText(this, "There is nothing in it that can be sent.", Toast.LENGTH_LONG).show()
            return finish()
        }
        setContent {
            AppTheme {
                Surface(Modifier.fillMaxSize()) {
                    Page("Send") {
                        PickDevice(text, shared) {
                            Toast.makeText(this@ShareActivity, "Sending to ${it.name}", Toast.LENGTH_SHORT).show()
                            finish()
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun Page(title: String, content: @Composable ColumnScope.() -> Unit) = Column(
    Modifier.fillMaxSize().safeDrawingPadding().verticalScroll(rememberScrollState()).padding(24.dp),
    verticalArrangement = Arrangement.spacedBy(16.dp),
) {
    Text(title, style = MaterialTheme.typography.headlineMedium)
    content()
}

@Composable
private fun PickDevice(text: String?, files: List<Uri>, onSent: (KnownDevice) -> Unit) {
    val what = listOfNotNull(
        text,
        files.size.takeIf { it > 0 }?.let { if (it == 1) "1 file" else "$it files" },
    ).joinToString("\n")
    Text(what, maxLines = 4, overflow = TextOverflow.Ellipsis, color = MaterialTheme.colorScheme.onSurfaceVariant)
    if (files.isNotEmpty()) DetailsSwitch(files)
    val send = rememberSending(onSent)
    val needed = listOfNotNull(CAN_TEXT.takeIf { text != null }, CAN_FILES.takeIf { files.isNotEmpty() })
    val devices = knownDevices().filter { it.can.containsAll(needed) }
    devices.forEach { BrandButton(onClick = { send(it, text, files) }) { Text(it.name) } }
    PairingPart(showNearby = true)
}

/** Sends after asking for what Android wants asked. It works without, so the answer doesn't matter. */
@Composable
private fun rememberSending(onSent: (KnownDevice) -> Unit = {}): (KnownDevice, String?, List<Uri>) -> Unit {
    val context = LocalContext.current
    var waiting by remember { mutableStateOf<() -> Unit>({}) }
    val ask = rememberLauncherForActivityResult(RequestMultiplePermissions()) { waiting() }
    return { to, text, files ->
        waiting = {
            ShareService.send(context, to, text, files)
            onSent(to)
        }
        val leaveOut = settings(context).getBoolean(SharedFiles.LEAVE_OUT, false)
        ask.launch(listOfNotNull(
            Manifest.permission.POST_NOTIFICATIONS.takeIf { Build.VERSION.SDK_INT >= 33 },
            Manifest.permission.ACCESS_MEDIA_LOCATION.takeIf { !leaveOut && SharedFiles.needsLocationPermission(context, files) },
        ).toTypedArray())
    }
}

@Composable
private fun knownDevices(): List<KnownDevice> {
    val context = LocalContext.current
    val changes by Sharing.devicesChanged.collectAsState()
    return remember(changes) { PairingStore(context).sharers() }
}

@Composable
private fun LabelledSwitch(title: String, details: String, on: Boolean, onChange: (Boolean) -> Unit) = Row(
    Modifier.fillMaxWidth().toggleable(value = on, role = Role.Switch, onValueChange = onChange),
    horizontalArrangement = Arrangement.spacedBy(16.dp),
    verticalAlignment = Alignment.CenterVertically,
) {
    Column(Modifier.weight(1f)) {
        Text(title)
        Text(details, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
    Switch(checked = on, onCheckedChange = null)
}

@Composable
private fun DetailsSwitch(files: List<Uri>) {
    val context = LocalContext.current
    val settings = remember { settings(context) }
    var on by remember { mutableStateOf(settings.getBoolean(SharedFiles.LEAVE_OUT, false)) }
    val cannot by produceState(0, files) { value = withContext(Dispatchers.IO) { SharedFiles.cannotClean(context, files) } }
    LabelledSwitch(
        "Leave out photo details", "Such as where and when a photo was taken. Works for JPEG and PNG.", on,
    ) {
        on = it
        settings.edit().putBoolean(SharedFiles.LEAVE_OUT, it).apply()
    }
    if (on && cannot > 0) {
        val which = if (cannot == 1) "1 photo or video is" else "$cannot photos or videos are"
        Text(
            "$which of a kind that this doesn't work for. They will be sent with their details.",
            color = MaterialTheme.colorScheme.error,
        )
    }
}

@Composable
private fun ListenSwitch() {
    val context = LocalContext.current
    var on by remember { mutableStateOf(ListenService.isOn(context)) }
    // The question is a notification, so it can't work without them.
    val ask = rememberLauncherForActivityResult(RequestPermission()) { granted ->
        on = granted
        ListenService.setOn(context, granted)
    }
    LabelledSwitch(
        "Let computers ask for a picture",
        "Keeps the app running, with a notification that stays. Text and files arrive all the time then too. Uses some battery.", on,
    ) {
        if (it && Build.VERSION.SDK_INT >= 33) ask.launch(Manifest.permission.POST_NOTIFICATIONS)
        else {
            on = it
            ListenService.setOn(context, it)
        }
    }
}

/** The app's page for text and files. */
@Composable
fun SharingScreen() = Page("Text and files") {
    val context = LocalContext.current
    var text by rememberSaveable { mutableStateOf("") }
    var picking by rememberSaveable { mutableStateOf("") }
    val send = rememberSending()
    val pick = rememberLauncherForActivityResult(OpenMultipleDocuments()) { files ->
        PairingStore(context).device(picking)?.takeIf { files.isNotEmpty() }?.let { send(it, null, files) }
    }
    val pairing by Sharing.pairing.collectAsState()
    if (pairing != null) {
        PairingPart(showNearby = false)
        return@Page
    }
    val items by Sharing.items.collectAsState()
    items.filter { it.status == Status.Asking }.forEach { ItemCard(it) }
    val devices = knownDevices()
    if (devices.isNotEmpty()) {
        OutlinedTextField(text, { text = it }, Modifier.fillMaxWidth(), label = { Text("Text or link to send") }, maxLines = 6)
        DetailsSwitch(emptyList())
        if (devices.any { CAN_PICTURES in it.can }) ListenSwitch()
    }
    devices.forEach { device ->
        DeviceCard(
            device, canSendText = text.isNotBlank(),
            onText = {
                send(device, text, emptyList())
                text = ""
            },
            onFiles = {
                picking = device.id
                pick.launch(arrayOf("*/*"))
            },
        )
    }
    PairingPart(showNearby = true)
    items.filter { it.status != Status.Asking }.forEach { ItemCard(it) }
}

@Composable
private fun DeviceCard(device: KnownDevice, canSendText: Boolean, onText: () -> Unit, onFiles: () -> Unit) {
    val context = LocalContext.current
    var sure by remember(device.id) { mutableStateOf(false) }
    Card(Modifier.fillMaxWidth()) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(device.name, style = MaterialTheme.typography.titleMedium)
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                if (CAN_TEXT in device.can) OutlinedButton(onClick = onText, enabled = canSendText) { Text("Send text") }
                if (CAN_FILES in device.can) OutlinedButton(onClick = onFiles) { Text("Send files") }
            }
            if (CAN_FILES in device.can) LabelledSwitch(
                "Always accept its files", "They go to Downloads without asking.", device.alwaysAccept,
            ) { Sharing.setAlwaysAccept(context, device.id, it) }
            TextButton(onClick = { if (sure) Sharing.forget(context, device.id) else sure = true }) {
                Text(if (sure) "Tap again to forget ${device.name}" else "Forget")
            }
        }
    }
}

/** Pairs with a device nearby, or shows how that is going. */
@Composable
private fun PairingPart(showNearby: Boolean) {
    val context = LocalContext.current
    val pairing by Sharing.pairing.collectAsState()
    val message by Sharing.message.collectAsState()
    if (message.isNotEmpty()) Text(message, color = MaterialTheme.colorScheme.error)
    when (val now = pairing) {
        null -> if (showNearby) Nearby()
        is SharePairing.Connecting -> {
            Text("Connecting to ${now.device}…")
            OutlinedButton(onClick = Sharing::cancelPairing, modifier = Modifier.fillMaxWidth()) { Text("Cancel") }
        }
        is SharePairing.Typing -> PinEntry(now.device, now.lastWasWrong, Sharing::typePin, Sharing::cancelPairing)
        is SharePairing.Showing -> {
            Text("Pair with ${now.device}")
            Text(now.pin.chunked(3).joinToString(" "), fontSize = 56.sp, lineHeight = 64.sp)
            Text("Type this PIN on ${now.device}. If you didn't start this, cancel it.")
            OutlinedButton(onClick = Sharing::cancelPairing, modifier = Modifier.fillMaxWidth()) { Text("Cancel") }
        }
    }
}

@Composable
private fun Nearby() {
    val context = LocalContext.current
    val lifecycle = LocalLifecycleOwner.current
    val found by produceState(emptyList<FoundReceiver>(), lifecycle) {
        // Stops looking while the app is in the background.
        lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) { Discovery.devices(context, CAN_TEXT).collect { value = it } }
    }
    val known = knownDevices().map { it.id }
    found.filter { it.id !in known }.forEach {
        OutlinedButton(onClick = { Sharing.pair(context, it.name, it.address) }, modifier = Modifier.fillMaxWidth()) {
            Text("Pair with ${it.name}")
        }
    }
    if (known.isEmpty() && found.isEmpty()) Text("Looking for computers. Open Isaac Utils on the computer, on the same network.")
    var address by rememberSaveable { mutableStateOf("") }
    AddressEntry(address, "Address of the computer", "Pair", onChange = { address = it }) {
        Address.parse(address)?.let { Sharing.pair(context, it.host, it) }
    }
}

@Composable
private fun ItemCard(item: ShareItem) {
    val context = LocalContext.current
    Card(Modifier.fillMaxWidth()) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(item.title, maxLines = 6, overflow = TextOverflow.Ellipsis)
            val size = if (item.text == null && item.size > 0) ", ${android.text.format.Formatter.formatFileSize(context, item.size)}" else ""
            Text(
                ShareService.describe(item) + size, style = MaterialTheme.typography.bodySmall,
                color = if (item.status == Status.Failed) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
            )
            if (item.size > 0 && (item.status == Status.Moving || item.status == Status.Paused)) {
                LinearProgressIndicator(progress = { item.done.toFloat() / item.size }, modifier = Modifier.fillMaxWidth())
            }
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                when {
                    item.status == Status.Asking -> {
                        OutlinedButton(onClick = { Sharing.accept(item.id) }) { Text("Accept") }
                        TextButton(onClick = { Sharing.cancel(item.id) }) { Text("Decline") }
                    }
                    !item.status.isFinal -> TextButton(onClick = { Sharing.cancel(item.id) }) { Text("Cancel") }
                    else -> {
                        item.text?.let { text ->
                            TextButton(onClick = { copy(context, text) }) { Text("Copy") }
                            link(text)?.let { TextButton(onClick = { open(context, Intent(Intent.ACTION_VIEW, it)) }) { Text("Open") } }
                        }
                        item.saved?.let { saved ->
                            val view = Intent(Intent.ACTION_VIEW).setDataAndType(saved, SharedFiles.type(context, saved))
                                .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                            TextButton(onClick = { open(context, view) }) { Text("Open") }
                        }
                        TextButton(onClick = { Sharing.remove(context, item.id) }) { Text("Remove") }
                    }
                }
            }
        }
    }
}

private fun copy(context: Context, text: String) =
    context.getSystemService(ClipboardManager::class.java).setPrimaryClip(ClipData.newPlainText(null, text))

/** Only websites, as other kinds of links can make apps do things. */
private fun link(text: String): Uri? = text.trim()
    .takeIf { (it.startsWith("https://") || it.startsWith("http://")) && it.none(Char::isWhitespace) }?.let(Uri::parse)

private fun open(context: Context, intent: Intent) {
    runCatching { context.startActivity(intent) }
        .onFailure { Toast.makeText(context, "No app can open this.", Toast.LENGTH_LONG).show() }
}
