package io.aitelecom.omni

import android.Manifest
import android.app.Activity
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.media.AudioManager
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.text.InputType
import android.util.Base64
import android.view.WindowManager
import android.widget.*
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

internal class ConnectionRequest(val token: String, val endpoint: String, val ca: String)

internal object Profile {
    // Pass a single request within this process. Service intents never carry secrets.
    val pending = java.util.concurrent.atomic.AtomicReference<ConnectionRequest?>()

    fun resolve(ctx: Context, request: ConnectionRequest): String {
        if (request.token.isNotEmpty()) return request.token
        val profile = prefs(ctx)
        check(profile.getString("endpoint", null) == request.endpoint)
        check(profile.getString("ca", null) == request.ca)
        return load(ctx)
    }

    private const val ALIAS = "omni.upload"
    fun prefs(ctx: Context) = ctx.getSharedPreferences("capture", Context.MODE_PRIVATE)
    private fun key(): SecretKey {
        val store = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        (store.getKey(ALIAS, null) as? SecretKey)?.let { return it }
        val spec = KeyGenParameterSpec.Builder(ALIAS,
            KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE).build()
        return KeyGenerator.getInstance("AES", "AndroidKeyStore").apply { init(spec) }.generateKey()
    }
    fun save(ctx: Context, secret: String, url: String, pem: String) {
        val edit = prefs(ctx).edit()
        if (secret.isNotEmpty()) {
            val c = Cipher.getInstance("AES/GCM/NoPadding")
            c.init(Cipher.ENCRYPT_MODE, key())
            edit.putString("token", Base64.encodeToString(c.iv + c.doFinal(secret.toByteArray()), Base64.NO_WRAP))
        }
        check(edit.putString("endpoint",url).putString("ca",pem).commit())
    }
    fun load(ctx: Context): String {
        val bytes = Base64.decode(prefs(ctx).getString("token", "")!!, Base64.NO_WRAP)
        val c = Cipher.getInstance("AES/GCM/NoPadding")
        c.init(Cipher.DECRYPT_MODE,key(),GCMParameterSpec(128,bytes.copyOfRange(0,12)))
        return c.doFinal(bytes.copyOfRange(12,bytes.size)).decodeToString()
    }
}

class MainActivity : Activity() {
    private val handler = Handler(Looper.getMainLooper())
    private lateinit var status: TextView
    private val refresh = object : Runnable {
        override fun run() {
            status.text = RecorderService.message + Uploads.summary()
            handler.postDelayed(this,500)
        }
    }
    override fun onResume() { super.onResume(); if (::status.isInitialized) handler.post(refresh) }
    override fun onPause() { handler.removeCallbacks(refresh); super.onPause() }

    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        if (BuildConfig.DEBUG && java.io.File(filesDir, "fixture.json").exists()) {
            Thread { syntheticUpload(applicationContext) }.start()
            return
        }
        window.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        val panel = LinearLayout(this).apply {
            orientation=LinearLayout.VERTICAL
            setPadding(48,96,48,90)
        }
        fun field(label:String,value:String="") = EditText(this).apply {
            hint=label
            setText(value)
            panel.addView(this)
        }
        fun button(label:String, run:()->Unit) {
            panel.addView(Button(this).apply { text=label; setOnClickListener { run() } })
        }
        status=TextView(this).apply { textSize=20f }
        panel.addView(status)
        val prefs = Profile.prefs(this)
        val endpoint=field("wss://host/v1/upload",prefs.getString("endpoint","wss://")!!)
        val token=field("Device token · blank to reuse").apply {
            inputType=InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_PASSWORD
            isSaveEnabled=false
        }
        val ca=field("Trusted PEM certificate",prefs.getString("ca","")!!).apply { maxLines=4 }
        val picker=Spinner(this)
        panel.addView(picker)
        var ids = listOf<Int>()
        fun devices() {
            val list=getSystemService(AudioManager::class.java).getDevices(AudioManager.GET_DEVICES_INPUTS)
            ids=listOf(0)+list.map{it.id}
            picker.adapter=ArrayAdapter(this,android.R.layout.simple_spinner_dropdown_item,
                listOf("Current microphone")+list.map{"${it.productName} · ${it.id}"})
        }
        devices()
        button("Refresh audio inputs") { devices() }
        button("Start / Resume") {
            if (RecorderService.running) return@button
            val missing = mutableListOf(Manifest.permission.RECORD_AUDIO)
            if (Build.VERSION.SDK_INT>=33) missing.add(Manifest.permission.POST_NOTIFICATIONS)
            val requests=missing.filter { checkSelfPermission(it)!=PackageManager.PERMISSION_GRANTED }
            if (requests.isNotEmpty()) {
                requestPermissions(requests.toTypedArray(),1)
                RecorderService.message="Allow microphone and notifications, then tap Start."
                return@button
            }
            try {
                val request = ConnectionRequest(token.text.toString().trim(),
                    endpoint.text.toString().trim(), ca.text.toString())
                if (!Profile.pending.compareAndSet(null, request)) return@button
                token.text.clear()
                val input=ids[picker.selectedItemPosition]
                startForegroundService(Intent(this,RecorderService::class.java).setAction("start").putExtra("device",input))
            } catch (_:Exception) { Profile.pending.set(null); RecorderService.message="Failed to start. Check permissions and device credentials." }
        }
        button("Pause") { if(RecorderService.running) startService(Intent(this,RecorderService::class.java).setAction("pause")) }
        button("Stop") { stopService(Intent(this,RecorderService::class.java)) }
        button("Send pending audio · saved profile") {
            if (!RecorderService.running) Uploads.retry(applicationContext)
        }
        setContentView(ScrollView(this).apply {addView(panel)})
    }
}

// Debug runner reads only the private sandbox populated by scripts/mobile-smoke.py.
private fun syntheticUpload(ctx: Context) {
    val dir = ctx.filesDir
    val input = java.io.File(dir, "fixture.json")
    val config = org.json.JSONObject(input.readText())
    input.delete()
    val run = java.util.UUID.fromString(config.getString("run"))
    val isolated = object : android.content.ContextWrapper(ctx) {
        override fun getNoBackupFilesDir() = java.io.File(dir, "synthetic-$run")
        override fun getSharedPreferences(name: String, mode: Int) =
            ctx.getSharedPreferences("synthetic-$run-$name", mode)
    }
    val offline = config.getString("phase") == "offline"
    val client = if (offline) {
        Profile.save(isolated, config.getString("token"), config.getString("url"), config.getString("trusted"))
        uniffi.omni_capture.Capture(uniffi.omni_capture.Settings(
            isolated.noBackupFilesDir.absolutePath, config.getString("url"),
            config.getString("token"), config.getString("pem"), 1000000uL))
    } else {
        check(!config.has("token"))
        check(ctx.checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED)
        Uploads.resumeSaved(isolated)
    }
    try {
        if (offline) {
            val source = uniffi.omni_capture.Source("Fixture", 24000u, 1u, "PCM16")
            // The same monitor used by the recording service must reject a
            // late buffer even after the system reports healthy input again.
            val failures = listOf<Pair<String, (InputMonitor) -> String?>>(
                "permission" to { it.inspect(100, 1, false, true, false, true) },
                "changed" to { it.inspect(100, 2, true, true, false, true) },
                "silenced" to { it.inspect(100, 1, true, true, true, true) },
                "stopped" to { it.inspect(100, 1, true, false, false, false) },
                "three seconds" to { it.inspect(3050, 1, true, true, false, false) }
            )
            for ((reason, event) in failures) {
                val monitor = InputMonitor(1, 0)
                check(monitor.inspect(50, 1, true, true, false, true) == null)
                val failure = checkNotNull(event(monitor))
                check(reason in failure)
                check(monitor.inspect(3100, 1, true, true, false, true) == failure)
            }
            client.start(source)
            client.pause()
            check(runCatching { client.push(ByteArray(960)) }.isFailure)
            client.resume(source)
            repeat(12) { n -> client.push(ByteArray(960) { n.toByte() }) }
            client.stop()
            repeat(300) {
                val status = client.status()
                if (status.offline && status.queued == 0uL && status.pendingBytes == 11520uL && status.acknowledged == 0uL) {
                    client.shutdown()
                    java.io.File(dir, "receipt").writeText("offline")
                    return
                }
                Thread.sleep(50)
            }
            error("Expected encrypted backlog")
        }
        if (config.getString("phase") == "stranded") {
            repeat(200) {
                val s = client.status()
                if (s.offline && s.pendingBytes == 11520uL && s.acknowledged == 0uL && !s.active && s.lostUs == 0uL) {
                    java.io.File(dir, "receipt").writeText("stranded")
                    // Wait for the harness to force-stop the app before shutdown.
                    Thread.sleep(60000)
                    return
                }
                Thread.sleep(50)
            }
            error("Expected an offline queue after relaunch")
        }
        for (i in 0..200) {
            val status = client.status()
            if (status.acknowledged == 12uL && status.pendingBytes == 0uL && !status.active) {
                java.io.File(dir, "receipt").writeText(requireNotNull(status.recording))
                return
            }
            Thread.sleep(50)
        }
        error("Synthetic upload timed out")
    } finally {
        if (offline) {
            client.shutdown()
            client.close()
        } else {
            Profile.prefs(isolated).edit().clear().commit()
        }
    }
}
