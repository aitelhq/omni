package io.aitelecom.omni

import android.app.*
import android.content.Intent
import android.media.*
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.Build
import uniffi.omni_capture.Capture
import uniffi.omni_capture.Settings
import uniffi.omni_capture.Source

class RecorderService : Service() {
    companion object {
        @Volatile var message="Stopped"
        @Volatile var running=false
    }

    private val main = Handler(Looper.getMainLooper())
    private var task:Thread?=null
    @Volatile private var audio:AudioRecord?=null
    @Volatile private var capturing=false
    @Volatile private var paused=false
    private var interrupted=false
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
        task=Thread { record(selected, request) }.also {it.start()}
        return START_NOT_STICKY
    }

    private fun record(selected:Int, request:ConnectionRequest) {
        var client:Capture?=null
        var recorder:AudioRecord?=null
        try {
            val secret = Profile.resolve(this, request)
            val capture=Capture(Settings(noBackupFilesDir.absolutePath,request.endpoint,
                secret,request.ca,268435456uL))
            client=capture
            // Never replace the working credentials after a failed spool unlock.
            Profile.save(this,request.token,request.endpoint,request.ca)
            val manager=getSystemService(AudioManager::class.java)
            val preferred=manager.getDevices(AudioManager.GET_DEVICES_INPUTS).firstOrNull{it.id==selected}
            check(selected==0 || preferred!=null)
            val input=if(manager.getProperty(AudioManager.PROPERTY_SUPPORT_AUDIO_SOURCE_UNPROCESSED)=="true")
                MediaRecorder.AudioSource.UNPROCESSED else MediaRecorder.AudioSource.VOICE_RECOGNITION
            val device=AudioRecord.Builder().setAudioSource(input)
                .setAudioFormat(AudioFormat.Builder().setEncoding(AudioFormat.ENCODING_PCM_16BIT).build()).build()
            recorder=device
            if(preferred!=null) check(device.setPreferredDevice(preferred))
            if (!capturing) return
            audio=device
            device.startRecording()
            check(device.recordingState==AudioRecord.RECORDSTATE_RECORDING)
            val route=checkNotNull(device.routedDevice)
            check(selected==0 || selected==route.id)
            val info="${route.productName} · ${device.sampleRate} Hz · ${device.channelCount} ch · s16le"
            capture.start(Source(route.productName.toString(),device.sampleRate.toUInt(),device.channelCount.toUShort(),"Android PCM16"))
            main.post { if(capturing) startForeground(1,notification("Recording · $info")) }
            val bytes=ByteArray((device.sampleRate/20)*2*device.channelCount)
            while(capturing) {
                val size=device.read(bytes,0,bytes.size,AudioRecord.READ_BLOCKING)
                if(!capturing) break
                check(size>0 && device.routedDevice?.id==route.id)
                if(Build.VERSION.SDK_INT>=29) check(device.activeRecordingConfiguration?.isClientSilenced!=true)
                capture.push(bytes.copyOf(size))
                val status=capture.status()
                check(status.failure==null)
                message="● Recording · $info\n${status.pendingBytes} bytes pending · ${status.acknowledged} stored" +
                    if(status.offline) " · Offline" else ""
            }
        } catch (_:Exception) {
            if(capturing) {
                interrupted=true
                message="Interrupted. Check the route, certificate, queue and permissions before restarting."
            }
        } finally {
            audio=null
            runCatching{recorder?.stop()}
            recorder?.release()
            if (paused) client?.pause() else client?.stop()
            client?.shutdown()
            client?.close()
            if (capturing) main.post{stopSelf()}
        }
    }

    override fun onDestroy() {
        capturing=false
        running=false
        runCatching{audio?.stop()}
        if (!interrupted) message=if(paused) "Paused · Tap Resume" else "Stopped"
        stopForeground(STOP_FOREGROUND_REMOVE)
        super.onDestroy()
    }
}
