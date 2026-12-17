package io.aitelecom.omni

import android.content.Context
import java.util.concurrent.Executors
import uniffi.omni_capture.Capture
import uniffi.omni_capture.Settings

// Only the recorder owns AudioRecord. A process can finish a backlog without
// starting a microphone service or retaining an Activity.
internal object Uploads {
    // Serialize teardown of the previous input with the next start.
    val executor = Executors.newSingleThreadExecutor()
    @Volatile private var current: Capture? = null

    fun open(ctx: Context, request: ConnectionRequest): Capture {
        val secret = Profile.resolve(ctx, request)
        current?.let { active ->
            val saved = Profile.prefs(ctx)
            check(request.endpoint == saved.getString("endpoint", null) &&
                request.ca == saved.getString("ca", null) && secret == Profile.load(ctx)) {
                "Stop the app before switching profiles"
            }
            return active
        }
        val client = Capture(Settings(ctx.noBackupFilesDir.absolutePath, request.endpoint,
            secret, request.ca, 268435456uL))
        try {
            Profile.save(ctx, request.token, request.endpoint, request.ca)
            current = client
            return client
        } catch (error: Exception) {
            client.shutdown()
            client.close()
            throw error
        }
    }

    fun resumeSaved(ctx: Context): Capture {
        val saved = Profile.prefs(ctx)
        return open(ctx, ConnectionRequest("", checkNotNull(saved.getString("endpoint", null)),
            checkNotNull(saved.getString("ca", null))))
    }

    fun retry(ctx: Context) {
        executor.execute {
            if (RecorderService.running) return@execute
            try {
                resumeSaved(ctx)
                if (!RecorderService.running) RecorderService.message = "Stopped · Uploads enabled"
            } catch (_: Exception) {
                if (!RecorderService.running) RecorderService.message = "Cannot open the saved upload profile"
            }
        }
    }

    fun summary(): String {
        val status = current?.status() ?: return ""
        val state = when {
            status.failure != null -> " · Queue error"
            status.offline -> " · Offline"
            status.queued > 0uL -> " · Saving"
            else -> ""
        }
        return "\n${status.pendingBytes} bytes pending · ${status.acknowledged} stored · ${status.lostUs} µs lost$state"
    }
}
