package dev.freeborn.mesh.ui

import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color

private val FreebornColorScheme = darkColorScheme(
    primary = Color(0xFF7DD3FC),
    onPrimary = Color(0xFF082F49),
    secondary = Color(0xFF34D399),
    background = Color(0xFF0B0F14),
    surface = Color(0xFF121821),
    onBackground = Color(0xFFE6EDF3),
    onSurface = Color(0xFFE6EDF3),
)

@Composable
fun FreebornMeshTheme(content: @Composable () -> Unit) {
    MaterialTheme(
        colorScheme = FreebornColorScheme,
        content = content,
    )
}
