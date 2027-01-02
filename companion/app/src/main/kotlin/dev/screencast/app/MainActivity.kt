package dev.screencast.app

import android.Manifest
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.media.projection.MediaProjectionConfig
import android.media.projection.MediaProjectionManager
import android.os.Build
import android.os.Bundle
import android.view.Gravity
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.WindowManager
import android.widget.FrameLayout
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts.RequestPermission
import androidx.activity.result.contract.ActivityResultContracts.StartActivityForResult
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import dev.screencast.core.Address
import dev.screencast.core.Quality
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.webrtc.EglBase
import org.webrtc.RendererCommon
import org.webrtc.SurfaceViewRenderer

class MainActivity : ComponentActivity() {
    private var openReceive by mutableStateOf(false)
    private var openSharing by mutableStateOf(false)

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        openReceive = intent.getBooleanExtra(EXTRA_RECEIVE, false)
        openSharing = intent.getBooleanExtra(EXTRA_SHARING, false)
    }

    // Others can reach this device while the app is on the screen.
    override fun onStart() {
        super.onStart()
        if (isTv(this)) return
        Sharing.hold(this)
        Pictures.sendWaiting(this)
        ListenService.startIfOn(this)
    }

    override fun onStop() {
        if (!isTv(this)) Sharing.release()
        super.onStop()
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val bars = SystemBarStyle.dark(android.graphics.Color.TRANSPARENT) // The app is always dark.
        enableEdgeToEdge(bars, bars)
        CastService.restore(this)
        if (savedInstanceState == null) {
            openReceive = intent.getBooleanExtra(EXTRA_RECEIVE, false)
            openSharing = intent.getBooleanExtra(EXTRA_SHARING, false)
        }
        val isTv = isTv(this)
        setContent {
            AppTheme {
                var receiving by rememberSaveable { mutableStateOf(isTv) }
                LaunchedEffect(openReceive) {
                    if (openReceive) receiving = true
                    openReceive = false
                }
                var sharing by rememberSaveable { mutableStateOf(false) }
                val news by Sharing.news.collectAsState()
                LaunchedEffect(openSharing, news) {
                    // Not over a cast that is playing.
                    val playing = receiving && Receiving.receiver(this@MainActivity).state.value.sender != null
                    if (openSharing || news && !playing) {
                        sharing = true
                        receiving = false
                    }
                    openSharing = false
                    Sharing.news.value = false
                }
                if (sharing && !receiving) {
                    BackHandler { sharing = false }
                    Surface(Modifier.fillMaxSize()) { SharingScreen() }
                } else if (receiving) {
                    BackHandler(enabled = !isTv) { receiving = false }
                    ReceiveScreen()
                } else {
                    Surface(Modifier.fillMaxSize()) { SendScreen(onShare = { sharing = true }, onReceive = { receiving = true }) }
                }
            }
        }
    }

    companion object {
        /** Opens the app on its receive screen. */
        const val EXTRA_RECEIVE = "receive"

        /** Opens the app on its page for text and files. */
        const val EXTRA_SHARING = "sharing"
    }
}

@Composable
private fun SendScreen(onShare: () -> Unit, onReceive: () -> Unit) {
    val context = LocalContext.current
    val settings = remember { settings(context) }
    var address by rememberSaveable { mutableStateOf(settings.getString("address", "").orEmpty()) }
    val state by CastService.state.collectAsState()
    var target by rememberSaveable { mutableStateOf("") }

    val askToCapture = rememberLauncherForActivityResult(StartActivityForResult()) { result ->
        result.data?.let { permission ->
            Address.parse(target)?.let { CastService.start(context, it, permission) }
        }
    }
    fun capture() = askToCapture.launch(captureIntent(context))
    // Casting works without notifications, so the answer doesn't matter.
    val askToNotify = rememberLauncherForActivityResult(RequestPermission()) { capture() }
    fun cast(to: String) {
        target = to
        if (Build.VERSION.SDK_INT >= 33) askToNotify.launch(Manifest.permission.POST_NOTIFICATIONS) else capture()
    }

    Column(
        Modifier.fillMaxSize().safeDrawingPadding().verticalScroll(rememberScrollState()).padding(24.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        Text(stringResource(R.string.app_name), style = MaterialTheme.typography.headlineMedium)
        when (val current = state) {
            is CastState.Idle -> {
                current.message?.let { Text(it, color = MaterialTheme.colorScheme.error) }
                OutlinedButton(onClick = onShare, modifier = Modifier.fillMaxWidth()) { Text("Text and files") }
                OutlinedButton(
                    onClick = { context.startActivity(Intent(context, PictureActivity::class.java)) },
                    modifier = Modifier.fillMaxWidth(),
                ) { Text("Picture to a computer") }
                NearbyReceivers(onPick = { cast("${it.address.host}:${it.address.port}") })
                AddressEntry(address, "TV address", "Cast to this address", onChange = { address = it }) {
                    settings.edit().putString("address", address).apply()
                    cast(address)
                }
                SoundSwitch()
                QualityChoice()
                OutlinedButton(onClick = onReceive, modifier = Modifier.fillMaxWidth()) {
                    Text("Receive on this device")
                }
                TileOffer()
            }
            is CastState.Connecting -> {
                Text("Connecting…")
                StopButton()
            }
            is CastState.Pairing -> PinEntry(
                current.receiver, current.lastWasWrong,
                onPin = { CastService.pins.trySend(it) },
                onCancel = { context.startService(CastService.stopIntent(context)) },
            )
            is CastState.Casting -> {
                val paused by CastService.paused.collectAsState()
                if (current.reconnecting) {
                    Text("Lost the connection to ${current.receiver}. Reconnecting…", color = MaterialTheme.colorScheme.error)
                } else {
                    Text("Casting to ${current.receiver}. Everything on your screen is visible there, including notifications.")
                }
                Text(
                    "Sending up to ${current.quality.resolution} at ${current.quality.fps} fps" +
                        current.reducedBy?.let { ", $it" }.orEmpty() + ".",
                )
                SoundSwitch()
                QualityChoice()
                OutlinedButton(onClick = { CastService.paused.value = !paused }, modifier = Modifier.fillMaxWidth()) {
                    Text(if (paused) "Resume" else "Pause")
                }
                StopButton()
            }
        }
    }
}

@Composable
private fun NearbyReceivers(onPick: (FoundReceiver) -> Unit) {
    val context = LocalContext.current
    val lifecycle = LocalLifecycleOwner.current
    val found by produceState(emptyList<FoundReceiver>(), lifecycle) {
        // Stops looking while the app is in the background.
        lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) { Discovery.receivers(context).collect { value = it } }
    }
    if (found.isEmpty()) {
        Row(horizontalArrangement = Arrangement.spacedBy(16.dp), verticalAlignment = Alignment.CenterVertically) {
            CircularProgressIndicator(Modifier.size(24.dp), strokeWidth = 3.dp)
            Text("Looking for TVs. Open this app on the TV, on the same Wi-Fi.")
        }
    } else {
        Text("Cast my screen to")
        found.forEach { BrandButton(onClick = { onPick(it) }) { Text(it.name) } }
    }
}

/** For networks that keep devices from finding each other. Stays open for people who have needed it before. */
@Composable
internal fun AddressEntry(address: String, label: String, action: String, onChange: (String) -> Unit, onDone: () -> Unit) {
    var open by rememberSaveable { mutableStateOf(address.isNotEmpty()) }
    if (!open) {
        TextButton(onClick = { open = true }) { Text("Type an address instead") }
        return
    }
    OutlinedTextField(
        value = address,
        onValueChange = onChange,
        label = { Text(label) },
        placeholder = { Text("192.168.1.20") },
        singleLine = true,
        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri),
        modifier = Modifier.fillMaxWidth(),
    )
    BrandButton(enabled = Address.parse(address) != null, onClick = onDone) { Text(action) }
}

@Composable
internal fun PinEntry(device: String, lastWasWrong: Boolean, onPin: (String) -> Unit, onCancel: () -> Unit) {
    var pin by rememberSaveable { mutableStateOf("") }
    Text("Type the PIN shown on $device. You only need to do this once.")
    OutlinedTextField(
        value = pin,
        onValueChange = { typed -> pin = typed.filter { it in '0'..'9' }.take(6) },
        label = { Text("PIN") },
        singleLine = true,
        isError = lastWasWrong,
        supportingText = if (lastWasWrong) ({ Text("That PIN was wrong. Type the new one.") }) else null,
        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.NumberPassword),
        modifier = Modifier.fillMaxWidth(),
    )
    BrandButton(enabled = pin.length == 6, onClick = {
        onPin(pin)
        pin = ""
    }) { Text("Pair") }
    OutlinedButton(onClick = onCancel, modifier = Modifier.fillMaxWidth()) {
        Text("Cancel")
    }
}

@Composable
private fun SoundSwitch() {
    if (!SoundSender.supported) return
    val context = LocalContext.current
    val on by CastService.sound.collectAsState()
    var denied by remember { mutableStateOf(false) }
    val askForSound = rememberLauncherForActivityResult(RequestPermission()) { granted ->
        denied = !granted
        if (granted) CastService.setSound(context, true)
    }
    fun change(turnOn: Boolean) {
        if (turnOn && !SoundSender.canSendSound(context)) askForSound.launch(Manifest.permission.RECORD_AUDIO)
        else CastService.setSound(context, turnOn)
    }

    Row(
        Modifier.fillMaxWidth().toggleable(value = on, role = Role.Switch, onValueChange = ::change),
        horizontalArrangement = Arrangement.spacedBy(16.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f)) {
            Text("Play sound on the TV")
            Text(
                if (denied) "Android needs the microphone permission for this. The microphone itself is never used."
                else "Mutes this phone while casting. Some apps don't allow it.",
                style = MaterialTheme.typography.bodySmall,
                color = if (denied) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        Switch(checked = on, onCheckedChange = null)
    }
}

@Composable
private fun QualityChoice() {
    val context = LocalContext.current
    val wanted by CastService.quality.collectAsState()
    Choice("Resolution", DeviceLimits.RESOLUTIONS, wanted.longSide, { Quality(it, 0).resolution }) {
        CastService.setQuality(context, wanted.copy(longSide = it))
    }
    Choice("Frames per second", DeviceLimits.FRAME_RATES, wanted.fps, Int::toString) {
        CastService.setQuality(context, wanted.copy(fps = it))
    }
    Text(
        "Goes lower if either device can't keep up.",
        style = MaterialTheme.typography.bodySmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
    )
}

@Composable
internal fun Choice(title: String, options: List<Int>, selected: Int, label: (Int) -> String, onSelect: (Int) -> Unit) {
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Text(title)
        SingleChoiceSegmentedButtonRow(Modifier.fillMaxWidth()) {
            options.forEachIndexed { index, option ->
                SegmentedButton(
                    selected = option == selected,
                    onClick = { onSelect(option) },
                    shape = SegmentedButtonDefaults.itemShape(index, options.size),
                ) { Text(label(option)) }
            }
        }
    }
}

@Composable
private fun TileOffer() {
    val context = LocalContext.current
    var offered by remember { mutableStateOf(CastTile.canOffer(context)) }
    if (offered && Build.VERSION.SDK_INT >= 33) {
        TextButton(onClick = { CastTile.offer(context, onAdded = { offered = false }) }) {
            Text("Add a button to Quick Settings")
        }
    }
}

@Composable
private fun StopButton() {
    val context = LocalContext.current
    BrandButton(onClick = { context.startService(CastService.stopIntent(context)) }) {
        Text("Stop")
    }
}

/** Asks for the whole screen, skipping Android 14's "one app or everything" choice. */
fun captureIntent(context: Context): Intent {
    val manager = context.getSystemService(MediaProjectionManager::class.java)
    return if (Build.VERSION.SDK_INT >= 34) {
        manager.createScreenCaptureIntent(MediaProjectionConfig.createConfigForDefaultDisplay())
    } else {
        manager.createScreenCaptureIntent()
    }
}

@Composable
private fun ReceiveScreen() {
    val context = LocalContext.current
    val renderer = remember {
        SurfaceViewRenderer(context).apply {
            init(Rtc.egl.eglBaseContext, null, EglBase.CONFIG_PLAIN, videoDrawer())
        }
    }
    val receiver = remember { Receiving.receiver(context) }
    val state by receiver.state.collectAsState()
    val showsPicture = state.sender != null && !state.soundOnly
    var addresses by remember { mutableStateOf(emptyList<String>()) }
    val settings = remember { settings(context) }
    var showStats by remember { mutableStateOf(settings.getBoolean("stats", true)) }
    var fill by remember { mutableStateOf(settings.getBoolean("fill", true)) }
    var menuOpen by remember { mutableStateOf(false) }
    var showHint by remember { mutableStateOf(false) }
    val picture = remember { FocusRequester() }
    val scope = rememberCoroutineScope()

    LaunchedEffect(state.sender) {
        menuOpen = false
        showHint = state.sender != null
        delay(6000)
        showHint = false
    }
    // Lets the remote's OK button open the menu.
    LaunchedEffect(showsPicture, menuOpen) { if (showsPicture && !menuOpen) picture.requestFocus() }

    LaunchedEffect(fill) {
        // Only fills while both are sideways or both upright. Otherwise most of the picture would be cut off.
        renderer.setScalingType(
            if (fill) RendererCommon.ScalingType.SCALE_ASPECT_FILL else RendererCommon.ScalingType.SCALE_ASPECT_FIT,
            RendererCommon.ScalingType.SCALE_ASPECT_FIT,
        )
        renderer.requestLayout()
    }

    LaunchedEffect(Unit) {
        while (true) {
            addresses = Receiver.localAddresses()
            delay(3000)
        }
    }
    DisposableEffect(Unit) {
        receiver.screen = renderer
        Receiving.hold(context)
        onDispose {
            Receiving.release()
            if (receiver.screen === renderer) receiver.screen = null
            renderer.release()
        }
    }
    val window = (context as ComponentActivity).window
    DisposableEffect(state.playsSound) {
        if (!state.playsSound) window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        onDispose { window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON) }
    }
    DisposableEffect(showsPicture) {
        val bars = WindowCompat.getInsetsController(window, window.decorView)
        if (showsPicture) {
            bars.systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
            bars.hide(WindowInsetsCompat.Type.systemBars())
        }
        onDispose { bars.show(WindowInsetsCompat.Type.systemBars()) }
    }

    Box(Modifier.fillMaxSize().background(Color.Black)) {
        // The renderer always crops to fill a fixed size, so let it pick its own size.
        AndroidView(
            factory = {
                FrameLayout(it).apply {
                    addView(renderer, FrameLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT, Gravity.CENTER))
                }
            },
            modifier = Modifier.fillMaxSize(),
        )
        if (state.sender == null) {
            Column(
                Modifier.fillMaxSize().background(Brand.Dark).padding(48.dp),
                verticalArrangement = Arrangement.spacedBy(16.dp, Alignment.CenterVertically),
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                Image(painterResource(R.drawable.icon_foreground), contentDescription = null, Modifier.size(144.dp))
                state.pairing?.let {
                    Text("Pair with ${it.sender}", color = Brand.Cream, fontSize = 32.sp)
                    Text(it.pin.chunked(3).joinToString(" "), color = Brand.Cream, fontSize = 72.sp, lineHeight = 80.sp)
                    Text("Type this PIN on ${it.sender}. If you didn't start this, ignore it.", color = Brand.Cream, fontSize = 20.sp)
                    return@Column
                }
                Text(if (state.error == null) "Ready to receive" else "Not ready yet", color = Brand.Cream, fontSize = 32.sp)
                Text(
                    state.error ?: addresses.joinToString("\n").ifEmpty { "Not connected to a network" },
                    color = Brand.Cream, fontSize = 48.sp, lineHeight = 56.sp,
                )
                if (state.error == null) {
                    Text(
                        "Open ${stringResource(R.string.app_name)} on the other device and pick ${deviceName(context)}, or type this address",
                        color = Brand.Cream, fontSize = 20.sp, textAlign = TextAlign.Center,
                    )
                    ForgetPhones()
                }
            }
        } else if (state.soundOnly) {
            SoundScreen(state, showStats, onPause = { scope.launch { receiver.setPaused(it) } }, onStop = receiver::stopCast)
        } else {
            Box(
                Modifier.fillMaxSize().focusRequester(picture)
                    .onKeyEvent {
                        (it.key == Key.Menu && it.type == KeyEventType.KeyUp).also { pressed -> if (pressed) menuOpen = true }
                    }
                    .clickable(interactionSource = null, indication = null) { menuOpen = true }
                    .then(if (state.paused) Modifier.background(Color.Black) else Modifier),
                contentAlignment = Alignment.Center,
            ) {
                if (state.lost) {
                    Text(
                        "Reconnecting to ${state.sender}…", color = Color.White, fontSize = 32.sp,
                        modifier = Modifier.background(Color(0x99000000)).padding(16.dp),
                    )
                } else if (state.paused) {
                    Text("Paused", color = Color.White, fontSize = 32.sp)
                }
            }
            if (showStats && !state.paused && !state.lost && state.stats.isNotEmpty()) Text(
                state.stats, color = Color.White, fontSize = 12.sp,
                modifier = Modifier.align(Alignment.TopStart).background(Color(0x99000000)).padding(6.dp),
            )
            if (menuOpen) {
                ReceiverMenu(
                    state, showStats, fill,
                    onPause = { scope.launch { receiver.setPaused(it) } },
                    onShowStats = {
                        showStats = it
                        settings.edit().putBoolean("stats", it).apply()
                    },
                    onFill = {
                        fill = it
                        settings.edit().putBoolean("fill", it).apply()
                    },
                    onStop = receiver::stopCast,
                    onClose = { menuOpen = false },
                    modifier = Modifier.align(Alignment.CenterEnd).padding(32.dp),
                )
            } else if (showHint) {
                Text(
                    "Press OK or tap for options", color = Color.White, fontSize = 16.sp,
                    modifier = Modifier.align(Alignment.BottomCenter).padding(24.dp)
                        .background(Color(0x99000000)).padding(8.dp),
                )
            }
        }
    }
}

@Composable
private fun SoundScreen(state: ReceiverState, showStats: Boolean, onPause: (Boolean) -> Unit, onStop: () -> Unit) {
    val context = LocalContext.current
    // Without it the sound still plays, but there is no notification to stop it from.
    val askToNotify = rememberLauncherForActivityResult(RequestPermission()) {}
    LaunchedEffect(Unit) {
        val missing = Build.VERSION.SDK_INT >= 33 &&
            context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        if (missing) askToNotify.launch(Manifest.permission.POST_NOTIFICATIONS)
    }
    Column(
        Modifier.fillMaxSize().background(Brand.Dark).verticalScroll(rememberScrollState()).padding(24.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp, Alignment.CenterVertically),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Image(painterResource(R.drawable.icon_foreground), contentDescription = null, Modifier.size(96.dp))
        Text(SoundService.soundTitle(state), color = Brand.Cream, fontSize = 28.sp, lineHeight = 36.sp, textAlign = TextAlign.Center)
        Text(
            "Keeps playing while this device is locked or you use other apps.",
            color = Brand.Cream, fontSize = 16.sp, textAlign = TextAlign.Center,
        )
        if (!state.lost) MenuButton(if (state.paused) "Resume" else "Pause", Modifier.width(240.dp)) { onPause(!state.paused) }
        MenuButton("Stop", Modifier.width(240.dp), onClick = onStop)
        if (showStats && !state.paused && !state.lost) {
            Text(state.stats, color = Brand.Cream, fontSize = 12.sp, textAlign = TextAlign.Center)
        }
    }
}

/** Asks twice, as every phone then has to pair again. */
@Composable
private fun ForgetPhones() {
    val store = PairingStore(LocalContext.current)
    var count by remember { mutableIntStateOf(store.count()) }
    var sure by remember { mutableStateOf(false) }
    if (count == 0) return
    val phones = if (count == 1) "1 paired device" else "$count paired devices"
    MenuButton(if (sure) "Press again to forget $phones" else "Forget $phones") {
        if (sure) {
            store.forgetAll()
            count = 0
        }
        sure = !sure
    }
}
