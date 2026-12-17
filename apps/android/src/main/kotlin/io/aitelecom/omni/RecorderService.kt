package io.aitelecom.omni

import android.Manifest
import android.content.pm.PackageManager
import android.os.SystemClock
import android.app.*
import android.content.Intent
import android.media.*
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.Build
import uniffi.omni_capture.Capture
import uniffi.omni_capture.Source

class RecorderService : Service() {
    companion object {
        @Volatile var message="Stopped"
        @Volatile var running=false
    }

    private val main = Handler(Looper.getMainLooper())
    private val inputLock = Any()
    @Volatile private var audio:AudioRecord?=null
    @Volatile private var capturing=false
    @Volatile private var paused=false
    @Volatile private var interrupted=false
    private var monitor: InputMonitor? = null

    // Both the watchdog and the read loop check under inputLock so that
    // a route change cannot be undone by the last pending read.
    private fun inputFailure(device: AudioRecord, received: Boolean): String? {
        val permitted = checkSelfPermission(Manifest.permission.RECORD_AUDIO) ==
            PackageManager.PERMISSION_GRANTED
        if (!permitted) return "Microphone permission lost"
        return monitor?.inspect(
            SystemClock.elapsedRealtime(), device.routedDevice?.id, permitted,
            device.recordingState == AudioRecord.RECORDSTATE_RECORDING,
            Build.VERSION.SDK_INT >= 29 && device.activeRecordingConfiguration?.isClientSilenced == true,
            received
        )
    }

    private fun interruptInput(reason: String) {
        if (!capturing) return
        capturing = false
        interrupted = true
        message = "$reason. Check input and resume manually."
        main.post { stopSelf() }
    }

    private val watchdog = object : Runnable {
        override fun run() {
            synchronized(inputLock) {
                val device = audio ?: return
                if (!capturing || monitor == null) return
                val failure = runCatching { inputFailure(device, false) }
                    .getOrElse { "Audio input unavailable" }
                if (failure != null) interruptInput(failure)
                else main.postDelayed(this, 500)
            }
        }
    }

    override fun onBind(intent:Intent?):IBinder?=null

    private fun notification(text:String): Notification {
        val manager=getSystemService(NotificationManager::class.java)
        manager.createNotificationChannel(NotificationChannel("audio","Microphone",NotificationManager.IMPORTANCE_LOW))
        fun action(name:String)=PendingIntent.getService(this,0,Intent(this,RecorderService::class.java)
            .setAction(name),PendingIntent.FLAG_IMMUTABLE)
        val open=PendingIntent.getActivity(this,0,Intent(this,MainActivity::class.java),PendingIntent.FLAG_IMMUTABLE)
        return Notification.Builder(this,"audio").setContentTitle("Omni · Microphone")
            .setContentText(text).setContentIntent(open).setSmallIcon(android.R.drawable.ic_btn_speak_now)
            .setOngoing(true).addAction(Notification.Action.Builder(null,"Pause",action("pause")).build())
            .addAction(Notification.Action.Builder(null,"Stop",action("stop")).build()).build()
    }

    override fun onStartCommand(intent:Intent?, flags:Int, id:Int):Int {
        if (intent?.action!="start") {
            paused=intent?.action=="pause"
            stopSelf()
            return START_NOT_STICKY
        }
        val request = Profile.pending.getAndSet(null) ?: run {
            stopSelf()
            return START_NOT_STICKY
        }
        if (running) return START_NOT_STICKY
        running=true
        capturing=true
        message="Starting microphone"
        startForeground(1,notification(message))
        val selected=intent.getIntExtra("device",0)
        Uploads.executor.execute { if (capturing) record(selected, request) }
        return START_NOT_STICKY
    }

    private fun record(selected:Int, request:ConnectionRequest) {
        var client:Capture?=null
        var recorder:AudioRecord?=null
        try {
            val capture = Uploads.open(applicationContext, request)
            client = capture
            if (!capturing) return
            val manager=getSystemService(AudioManager::class.java)
            val preferred=manager.getDevices(AudioManager.GET_DEVICES_INPUTS).firstOrNull{it.id==selected}
            check(selected==0 || preferred!=null)
            val input=if(manager.getProperty(AudioManager.PROPERTY_SUPPORT_AUDIO_SOURCE_UNPROCESSED)=="true")
                MediaRecorder.AudioSource.UNPROCESSED else MediaRecorder.AudioSource.VOICE_RECOGNITION
            val device=AudioRecord.Builder().setAudioSource(input)
                .setAudioFormat(AudioFormat.Builder().setEncoding(AudioFormat.ENCODING_PCM_16BIT).build()).build()
            recorder=device
            if(preferred!=null) check(device.setPreferredDevice(preferred))
            synchronized(inputLock) {
                if (!capturing) return
                audio = device
                device.startRecording()
            }
            check(device.recordingState==AudioRecord.RECORDSTATE_RECORDING)
            val route=checkNotNull(device.routedDevice)
            check(selected==0 || selected==route.id)
            val info="${route.productName} · ${device.sampleRate} Hz · ${device.channelCount} ch · s16le"
            capture.start(Source(route.productName.toString(),device.sampleRate.toUInt(),device.channelCount.toUShort(),"Android PCM16"))
            synchronized(inputLock) {
                if (!capturing) return
                monitor = InputMonitor(route.id, SystemClock.elapsedRealtime())
                main.postDelayed(watchdog, 500)
            }
            main.post { if(capturing) startForeground(1,notification("Recording · $info")) }
            val bytes=ByteArray((device.sampleRate/20)*2*device.channelCount)
            while(capturing) {
                val size=device.read(bytes,0,bytes.size,AudioRecord.READ_BLOCKING)
                if(!capturing) break
                check(size > 0)
                val packet = bytes.copyOf(size)
                synchronized(inputLock) {
                    if (!capturing) return
                    val failure = inputFailure(device, true)
                    if (failure != null) {
                        interruptInput(failure)
                        return
                    }
                    capture.push(packet)
                    message="● Recording · $info"
                }
            }
        } catch (_:Exception) {
            synchronized(inputLock) {
                interruptInput("Interrupted. Check profile, queue and permissions")
            }
        } finally {
            synchronized(inputLock) {
                monitor = null
                main.removeCallbacks(watchdog)
                audio = null
                runCatching { recorder?.stop() }
                recorder?.release()
            }
            if (paused) client?.pause() else client?.stop()
        }
    }

    override fun onDestroy() {
        synchronized(inputLock) {
            capturing = false
            main.removeCallbacks(watchdog)
            runCatching { audio?.stop() }
        }
        running = false
        if (!interrupted) message=if(paused) "Paused · Tap Resume" else "Stopped"
        stopForeground(STOP_FOREGROUND_REMOVE)
        super.onDestroy()
    }
}
