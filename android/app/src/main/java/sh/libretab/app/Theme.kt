package sh.libretab.app

import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier

/**
 * Dark app theme with its own opaque background.
 *
 * The activity uses the platform `Theme.Material.NoActionBar`, whose window
 * background is dark, while Compose's default `MaterialTheme` is the *light*
 * colour scheme: dark text on a dark window is invisible. The buttons still
 * showed because they paint their own container colour (B-011).
 *
 * The `Surface` also removes the dependency on the platform window colour, so
 * the panel looks the same whatever theme the manifest happens to use.
 */
@Composable
fun LibreTabTheme(content: @Composable () -> Unit) {
    MaterialTheme(colorScheme = darkColorScheme()) {
        Surface(
            modifier = Modifier.fillMaxSize(),
            color = MaterialTheme.colorScheme.background,
            content = content,
        )
    }
}
