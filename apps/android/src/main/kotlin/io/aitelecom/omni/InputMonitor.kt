package io.aitelecom.omni

/** One monitor per explicit Start. Once interrupted, late packets stay rejected. */
internal class InputMonitor(private val route: Int, started: Long) {
    private var lastBuffer = started
    private var failure: String? = null

    fun inspect(now: Long, input: Int?, permitted: Boolean, recording: Boolean,
                silenced: Boolean, received: Boolean): String? {
        failure?.let { return it }
        failure = when {
            !permitted -> "Microphone permission lost"
            !recording -> "Audio input stopped"
            input != route -> "Microphone changed"
            silenced -> "Android silenced the microphone"
            now - lastBuffer >= 3000 -> "No input buffers for three seconds"
            else -> null
        }
        if (failure == null && received) lastBuffer = now
        return failure
    }
}
