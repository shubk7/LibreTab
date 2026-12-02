package sh.libretab.app

import android.os.Bundle
import android.view.SurfaceHolder
import android.view.SurfaceView
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView

/**
 * Single-activity app: a status/pairing panel above the video surface.
 *
 * Video renders on a `SurfaceView` (ADR-0010), never in Compose: MediaCodec
 * needs a real `Surface` to decode onto with minimal copies.
 */
class MainActivity : ComponentActivity() {
    private lateinit var link: LinkController

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        link = LinkController(this)
        setContent {
            MaterialTheme {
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

    Column(modifier = Modifier.fillMaxSize()) {
        Column(modifier = Modifier.padding(16.dp)) {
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

            if (state.streaming) {
                Spacer(modifier = Modifier.height(8.dp))
                OutlinedButton(onClick = { link.disconnect() }) {
                    Text("Disconnect")
                }
            }

            // Recovery path for a half-finished pairing: the tablet stored the
            // host key but the host never stored this tablet (it died or the
            // confirmation was interrupted). Reconnect then fails every time,
            // so let the user start a fresh XX pairing without clearing app
            // data (B-009).
            if (!state.streaming && state.pairingCode == null) {
                Spacer(modifier = Modifier.height(8.dp))
                OutlinedButton(onClick = { link.pairNewHost() }) {
                    Text("Pair new host")
                }
            }
        }

        // The decoder draws here; Compose only owns the layout.
        AndroidView(
            modifier = Modifier
                .fillMaxWidth()
                .weight(1f),
            factory = { context ->
                SurfaceView(context).apply {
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
    }
}
