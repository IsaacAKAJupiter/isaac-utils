package dev.screencast.app

import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color

/** The colours of isaacs-simple-media. */
object Brand {
    val Rust = Color(0xFF88351E)
    val Dark = Color(0xFF1B1310)
    val Brown = Color(0xFF2B211E)
    val Cream = Color(0xFFF1DFDA)
}

private val colours = darkColorScheme(
    // A lighter rust, because the real one is too dark to read as text on brown.
    primary = Color(0xFFFFB5A1),
    onPrimary = Color(0xFF561F10),
    primaryContainer = Brand.Rust,
    onPrimaryContainer = Color.White,
    secondary = Color(0xFFE7BDB2),
    onSecondary = Color(0xFF442A23),
    secondaryContainer = Brand.Rust,
    onSecondaryContainer = Color.White,
    background = Brand.Dark,
    onBackground = Brand.Cream,
    surface = Brand.Dark,
    onSurface = Brand.Cream,
    surfaceVariant = Brand.Brown,
    onSurfaceVariant = Color(0xFFD8C2BC),
    surfaceContainerHighest = Color(0xFF3D3230),
    outline = Color(0xFFA08C88),
    outlineVariant = Color(0xFF53433F),
    error = Color(0xFFFFB4AB),
    onError = Color(0xFF690005),
)

@Composable
fun AppTheme(content: @Composable () -> Unit) = MaterialTheme(colours, content = content)

/** The main action on a screen. */
@Composable
fun BrandButton(enabled: Boolean = true, onClick: () -> Unit, content: @Composable () -> Unit) = Button(
    onClick = onClick,
    enabled = enabled,
    colors = ButtonDefaults.buttonColors(containerColor = Brand.Rust, contentColor = Color.White),
    modifier = Modifier.fillMaxWidth(),
) { content() }
