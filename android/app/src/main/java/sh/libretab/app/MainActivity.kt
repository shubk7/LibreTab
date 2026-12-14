package sh.libretab.app

import android.app.Activity
import android.os.Bundle
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.systemBarsPadding
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat

/**
 * Single-activity app: a status/pairing panel above the video surface.
 *
 * Video renders on a `SurfaceView` (ADR-0010), never in Compose: MediaCodec
 * needs a real `Surface` to decode onto with minimal copies.
 *
 * While streaming, the surface takes the whole panel and the system bars are
 * hidden, so a stream at the tablet's native mode maps 1:1 to the display. Any
 * chrome (status bar, nav bar, our own header) would otherwise make the video
 * a scaled-down copy of the host desktop.
 */
class MainActivity : ComponentActivity() {
    private lateinit var link: LinkController

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        link = LinkController(this)
        setContent {
            LibreTabTheme {
                MainScreen(link)
            }
        }
        link.startListening()
    }

    override fun onDestroy() {
        link.stop()
        super.onDestroy()
    }
}

@Composable
fun MainScreen(link: LinkController) {
    val state = link.state.value
    val view = LocalView.current
    val context = LocalContext.current

    // Hide the system bars while streaming; swipe still reveals them briefly.
    // While streaming, also keep the screen on: the mirror displays passive
    // desktop content, so Android's inactivity timeout would otherwise turn
    // the panel off mid-session (B-015). The flag is window-scoped and needs
    // no permission; clearing it lets the screen sleep normally again.
    LaunchedEffect(state.streaming) {
        val window = (context as? Activity)?.window ?: return@LaunchedEffect
        val controller = WindowCompat.getInsetsController(window, view)
        if (state.streaming) {
            window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
            controller.systemBarsBehavior =
                WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
            controller.hide(WindowInsetsCompat.Type.systemBars())
        } else {
            window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
            controller.show(WindowInsetsCompat.Type.systemBars())
        }
    }

    // Back while streaming means "stop the stream", not "leave the app".
    BackHandler(enabled = state.streaming) { link.disconnect() }

    Box(modifier = Modifier.fillMaxSize()) {
        // The decoder draws here; Compose only owns the layout. It stays
        // mounted for the activity's lifetime so the surface (and decoder)
        // is not recreated when the session state changes.
        AndroidView(
            modifier = Modifier.fillMaxSize(),
            factory = { context ->
                SurfaceView(context).apply {
                    // Forward tablet input to the host (ADR-0036). The video
                    // fills the surface, so a view coordinate divided by the
                    // view size is the normalized position the host maps onto
                    // the virtual output.
                    setOnTouchListener { view, event ->
                        link.sendInput(event, view.width, view.height)
                    }
                    setOnHoverListener { view, event ->
                        link.sendInput(event, view.width, view.height)
                    }
                    holder.addCallback(object : SurfaceHolder.Callback {
                        override fun surfaceCreated(holder: SurfaceHolder) {
                            link.attachSurface(holder)
                        }

                        override fun surfaceChanged(
                            holder: SurfaceHolder,
                            format: Int,
                            width: Int,
                            height: Int,
                        ) = Unit

                        override fun surfaceDestroyed(holder: SurfaceHolder) {
                            link.detachSurface()
                        }
                    })
                }
            },
        )

        if (state.streaming) {
            // Small enough not to hide the desktop, but the user needs a way
            // out without the keyboard.
            OutlinedButton(
                onClick = { link.disconnect() },
                modifier = Modifier
                    .align(Alignment.TopStart)
                    .padding(8.dp)
                    .alpha(0.7f),
            ) {
                Text("Disconnect")
            }
            return@Box
        }

        Column(
            modifier = Modifier
                .fillMaxSize()
                // The surface keeps the last decoded frame when a session ends,
                // and Compose draws above it. Without an opaque backdrop the
                // frozen desktop shows through and a disconnected tablet looks
                // like a live (stalled) stream (B-062).
                .background(MaterialTheme.colorScheme.background)
                // targetSdk 35 draws edge-to-edge, so the header would sit
                // under the clock without the status-bar inset (B-011).
                .systemBarsPadding()
                .padding(16.dp),
        ) {
            Text("LibreTab", style = MaterialTheme.typography.titleLarge)
            Spacer(modifier = Modifier.height(8.dp))
            Text(state.status, style = MaterialTheme.typography.bodyMedium)
            state.detail?.let { Text(it, style = MaterialTheme.typography.bodySmall) }

            state.pairingCode?.let { code ->
                Spacer(modifier = Modifier.height(16.dp))
                Text("Compare this code with the host:", style = MaterialTheme.typography.bodyMedium)
                Text(code, style = MaterialTheme.typography.headlineLarge)
                Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                    Button(onClick = { link.resolvePairing(accept = true) }) {
                        Text("Codes match")
                    }
                    OutlinedButton(onClick = { link.resolvePairing(accept = false) }) {
                        Text("Reject")
                    }
                }
            }

            // Recovery path for a half-finished pairing: the tablet stored the
            // host key but the host never stored this tablet (it died or the
            // confirmation was interrupted). Reconnect then fails every time,
            // so let the user start a fresh XX pairing without clearing app
            // data (B-009).
            if (state.pairingCode == null) {
                Spacer(modifier = Modifier.height(8.dp))
                OutlinedButton(onClick = { link.pairNewHost() }) {
                    Text("Pair new host")
                }
            }
        }
    }
}
