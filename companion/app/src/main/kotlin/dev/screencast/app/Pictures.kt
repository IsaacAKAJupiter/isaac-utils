package dev.screencast.app

import android.Manifest
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Bitmap
import android.graphics.Matrix
import android.os.Bundle
import android.service.quicksettings.TileService
import android.util.Log
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts.RequestPermission
import androidx.camera.core.ImageCapture
import androidx.camera.core.ImageCaptureException
import androidx.camera.core.ImageProxy
import androidx.camera.view.CameraController
import androidx.camera.view.LifecycleCameraController
import androidx.camera.view.PreviewView
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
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
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import dev.screencast.core.CAN_PICTURES
import dev.screencast.core.Listed
import dev.screencast.core.Outgoing
import dev.screencast.core.randomHex
import java.io.File
import java.util.concurrent.Executors
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.update

/** Pictures for the clipboard of a computer. They wait in the app's private storage until they arrive. */
object Pictures {
    private const val QUALITY = 90
    private const val LONG_SIDE = "pictureLongSide"
    private const val COMPUTER = "pictureComputer"

    /** Pixels along the long side. 0 keeps all of them. */
    val SIZES = listOf(1600, 2560, 4096, 0)

    fun longSide(context: Context) = settings(context).getInt(LONG_SIDE, 2560)
    fun setLongSide(context: Context, pixels: Int) = settings(context).edit().putInt(LONG_SIDE, pixels).apply()

    fun computers(context: Context) = PairingStore(context).sharers().filter { CAN_PICTURES in it.can }

    /** The one used last comes first. */
    fun lastComputer(context: Context): KnownDevice? {
        val last = settings(context).getString(COMPUTER, null)
        return computers(context).let { all -> all.find { it.id == last } ?: all.firstOrNull() }
    }

    fun setComputer(context: Context, id: String) = settings(context).edit().putString(COMPUTER, id).apply()

    private fun folder(context: Context) = File(context.filesDir, "pictures").apply { mkdirs() }

    /** Turns it upright and makes it smaller, and then sends it. The new file has no details such as the place. */
    fun send(context: Context, to: KnownDevice, taken: Bitmap, turn: Int) {
        val most = longSide(context)
        val scale = if (most == 0) 1f else minOf(1f, most.toFloat() / maxOf(taken.width, taken.height))
        val change = Matrix().apply {
            postScale(scale, scale)
            postRotate(turn.toFloat())
        }
        val upright = Bitmap.createBitmap(taken, 0, 0, taken.width, taken.height, change, true)
        val id = randomHex(8)
        val file = File(folder(context), "${to.id}-$id.jpg")
        // Renamed when it's complete, so that half a picture is never sent.
        val unfinished = File(folder(context), "$id.new")
        unfinished.outputStream().use { upright.compress(Bitmap.CompressFormat.JPEG, QUALITY, it) }
        if (!unfinished.renameTo(file)) throw java.io.IOException("Could not keep the picture")
        send(context, to, id, file)
    }

    private fun send(context: Context, to: KnownDevice, id: String, file: File) {
        val name = "Picture ${java.text.SimpleDateFormat("yyyy-MM-dd HH.mm.ss", java.util.Locale.ROOT).format(file.lastModified())}.jpg"
        Sharing.send(
            context, to, id = id, picture = file,
            files = { listOf(Outgoing(Listed(name, file.length(), file.lastModified())) { file.inputStream() }) },
        )
        ShareService.start(context)
    }

    /** Tries again with the ones that haven't arrived. */
    fun sendWaiting(context: Context) {
        val active = Sharing.items.value.filter { !it.status.isFinal }.map { it.id }
        folder(context).listFiles()?.filter { it.extension == "jpg" }?.sortedBy { it.lastModified() }?.forEach { file ->
            val (device, id) = file.nameWithoutExtension.split('-').takeIf { it.size == 2 } ?: return@forEach
            if (id in active) return@forEach
            // After forgetting the computer, nobody can have it any more.
            val to = PairingStore(context).device(device) ?: return@forEach file.delete().let {}
            send(context, to, id, file)
        }
    }
}

/** The Quick Settings button that opens the camera. */
class PictureTile : TileService() {
    override fun onClick() {
        if (isLocked) unlockAndRun { open(PictureActivity::class.java) } else open(PictureActivity::class.java)
    }
}

/** A camera that sends each picture to a computer. */
class PictureActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val bars = SystemBarStyle.dark(android.graphics.Color.TRANSPARENT) // The app is always dark.
        enableEdgeToEdge(bars, bars)
        Pictures.sendWaiting(this)
        if (savedInstanceState == null) useComputer(intent)
        setContent { AppTheme { PictureScreen() } }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        useComputer(intent)
    }

    /** The one that asked for a picture, if that's why this opens. */
    private fun useComputer(intent: Intent) {
        val id = intent.getStringExtra(EXTRA_COMPUTER) ?: return
        Pictures.setComputer(this, id)
        Sharing.devicesChanged.update { it + 1 }
    }

    companion object {
        const val EXTRA_COMPUTER = "computer"
    }
}

@Composable
private fun PictureScreen() {
    val context = LocalContext.current
    fun allowed() = context.checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED
    var mayUse by remember { mutableStateOf(allowed()) }
    val ask = rememberLauncherForActivityResult(RequestPermission()) { mayUse = it }
    LaunchedEffect(Unit) { if (!mayUse) ask.launch(Manifest.permission.CAMERA) }
    val changes by Sharing.devicesChanged.collectAsState()
    var computer by remember(changes) { mutableStateOf(Pictures.lastComputer(context)) }

    Box(Modifier.fillMaxSize().background(Color.Black)) {
        val to = computer
        if (to == null) {
            Message("Pair with a computer first, under Text and files in the app.")
        } else if (!mayUse) {
            Message("Taking pictures needs the camera. You can allow it in Android's settings for this app.")
        } else {
            Camera(to, onSwitch = {
                val all = Pictures.computers(context)
                val next = all.getOrNull((all.indexOfFirst { it.id == to.id } + 1) % all.size) ?: to
                Pictures.setComputer(context, next.id)
                computer = next
            })
        }
    }
}

@Composable
private fun Message(text: String) = Box(Modifier.fillMaxSize().padding(48.dp), contentAlignment = Alignment.Center) {
    Text(text, color = Brand.Cream, fontSize = 20.sp, textAlign = TextAlign.Center)
}

@Composable
private fun Camera(to: KnownDevice, onSwitch: () -> Unit) {
    val context = LocalContext.current
    val lifecycle = LocalLifecycleOwner.current
    val camera = remember {
        LifecycleCameraController(context).apply {
            setEnabledUseCases(CameraController.IMAGE_CAPTURE)
            bindToLifecycle(lifecycle)
        }
    }
    val worker = remember { Executors.newSingleThreadExecutor() }
    DisposableEffect(Unit) {
        onDispose {
            camera.unbind()
            worker.shutdown() // Finishes what was taken already.
        }
    }
    var busy by remember { mutableStateOf(false) }
    var problem by remember { mutableStateOf("") }
    var longSide by remember { mutableIntStateOf(Pictures.longSide(context)) }
    var choosing by remember { mutableStateOf(false) }
    // Checked before a picture is taken, so that nobody waits for one that can't arrive yet.
    val there by produceState<Boolean?>(null, to.id) {
        value = null
        lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            while (true) {
                value = Sharing.isThere(context, to)
                delay(10_000)
            }
        }
    }
    val items by Sharing.items.collectAsState()
    val last = items.firstOrNull { it.picture != null }

    fun take() {
        busy = true
        problem = ""
        camera.takePicture(worker, object : ImageCapture.OnImageCapturedCallback() {
            override fun onCaptureSuccess(image: ImageProxy) {
                runCatching { image.use { Pictures.send(context, to, it.toBitmap(), it.imageInfo.rotationDegrees) } }
                    .onFailure {
                        Log.w("Screencast", "Could not use the picture", it)
                        problem = "The picture could not be used. Try again."
                    }
                busy = false
            }

            override fun onError(e: ImageCaptureException) {
                Log.w("Screencast", "Could not take a picture", e)
                problem = "The camera didn't take a picture. Try again."
                busy = false
            }
        })
    }

    Box(Modifier.fillMaxSize()) {
        AndroidView({ PreviewView(it).apply { controller = camera } }, Modifier.fillMaxSize())
        Column(
            Modifier.fillMaxWidth().background(Color(0x99000000)).safeDrawingPadding().padding(16.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            Text(
                to.name, color = Color.White, fontSize = 22.sp,
                modifier = Modifier.clickable(enabled = Pictures.computers(context).size > 1, onClick = onSwitch).padding(8.dp),
            )
            Text(
                when (there) {
                    null -> "Connecting…"
                    true -> "Ready. Pictures go to its clipboard."
                    false -> "Can't be reached now. Pictures wait until it's back and this app is open."
                },
                color = Color.White, fontSize = 14.sp, textAlign = TextAlign.Center,
            )
        }
        Column(
            Modifier.align(Alignment.BottomCenter).fillMaxWidth().background(Color(0x99000000)).safeDrawingPadding().padding(16.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            val status = problem.ifEmpty { last?.let { if (it.status == Status.Done) "It's on the clipboard of ${it.deviceName}." else ShareService.describe(it) } }
            Text(status.orEmpty(), color = Color.White, fontSize = 14.sp, textAlign = TextAlign.Center)
            Box(
                Modifier.size(72.dp).border(4.dp, Color.White, CircleShape).padding(8.dp)
                    .background(if (busy) Color.Gray else Color.White, CircleShape)
                    .clickable(enabled = !busy, onClickLabel = "Take a picture", role = Role.Button, onClick = ::take),
            )
            if (choosing) {
                Choice("Pixels on the long side", Pictures.SIZES, longSide, { if (it == 0) "All" else "$it" }) {
                    longSide = it
                    Pictures.setLongSide(context, it)
                    choosing = false
                }
            } else {
                TextButton(onClick = { choosing = true }) { Text(if (longSide == 0) "Full size" else "$longSide pixels") }
            }
        }
    }
}
