package dev.screencast.app

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsFocusedAsState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

/** Shown over a cast. Works with a remote's arrows and OK button, or by touch. */
@Composable
fun ReceiverMenu(
    state: ReceiverState,
    showStats: Boolean,
    fill: Boolean,
    onPause: (Boolean) -> Unit,
    onShowStats: (Boolean) -> Unit,
    onFill: (Boolean) -> Unit,
    onStop: () -> Unit,
    onClose: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val first = remember { FocusRequester() }
    LaunchedEffect(state.lost) { first.requestFocus() }
    BackHandler(onBack = onClose)

    Column(
        modifier.width(320.dp).background(Brand.Dark.copy(alpha = 0.92f), RoundedCornerShape(16.dp)).padding(20.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Text("Cast from ${state.sender}", color = Brand.Cream, fontSize = 18.sp)
        // The phone has to be connected to pause it.
        if (!state.lost) {
            MenuButton(if (state.paused) "Resume" else "Pause", Modifier.fillMaxWidth().focusRequester(first)) { onPause(!state.paused) }
        }
        val statsFocus = if (state.lost) Modifier.focusRequester(first) else Modifier
        MenuButton(if (showStats) "Hide stats" else "Show stats", Modifier.fillMaxWidth().then(statsFocus)) { onShowStats(!showStats) }
        MenuButton(if (fill) "Show whole picture" else "Fill the screen", Modifier.fillMaxWidth()) { onFill(!fill) }
        MenuButton("Stop cast", Modifier.fillMaxWidth(), onClick = onStop)
        MenuButton("Close", Modifier.fillMaxWidth(), onClick = onClose)
    }
}

/** The one the remote is on is bright, as the standard highlight is hard to see across a room. */
@Composable
fun MenuButton(label: String, modifier: Modifier = Modifier, onClick: () -> Unit) {
    val interactions = remember { MutableInteractionSource() }
    val focused by interactions.collectIsFocusedAsState()
    Button(
        onClick = onClick,
        interactionSource = interactions,
        colors = ButtonDefaults.buttonColors(
            containerColor = if (focused) Brand.Cream else Color(0xFF3D3230),
            contentColor = if (focused) Brand.Dark else Brand.Cream,
        ),
        modifier = modifier,
    ) { Text(label) }
}
