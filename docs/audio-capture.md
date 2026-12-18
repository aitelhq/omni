# Audio Capture v0.2.0 development builds

Use only with permission from everyone being recorded. Start with the synthetic tests below. Keep the private server key on the server. Give each client its own upload-only token and the PEM trust anchor for the server. The TLS certificate must match the endpoint hostname or IP. LAN and Tailscale use the same authenticated WSS endpoint.

## Desktop

Install stable Rust and, on Debian, pkg-config and libasound2-dev. Build from the repository root.

```sh
cargo build --locked -p omni-capture --features desktop --bin omni-capture
target/debug/omni-capture inputs
target/debug/omni-capture pair --profile desk --token-file /private/device.token
target/debug/omni-capture record --profile desk --ca /private/server.pem \
  --endpoint wss://server.example/v1/upload --directory ./desk-queue
```

The last command starts the microphone. Type `pause`, `resume` or `stop`. Use `--device ID` to select an input and `--seconds N` to limit a run. Pair uses the OS credential store. Linux kernel keyrings may expire across logins. For headless use, pass a protected token file directly to record. Restrict Unix permissions to 0600 and Windows ACLs to the recording user.

For Debian 13 ARM64 run `docker build --platform linux/arm64 -f deploy/Dockerfile.capture --output type=local,dest=target/pi .`. The exported binary requires glibc and ALSA. Measure power, CPU, memory, network recovery and SD card usage on the Pi before relying on it.

## Mobile builds

Use rustup and run scripts from the repository root. Generated Swift and Kotlin bindings, native libraries and IDE projects stay local. Keep the token, server URL and certificate together. Reuse the same configuration to resume a queue.

* For iPhone use Xcode, XcodeGen, Apple Silicon and iOS 17 or newer. Run `rustup target add aarch64-apple-ios aarch64-apple-ios-sim` then `scripts/mobile.sh ios`. Open apps/ios/OmniRecorder.xcodeproj. Select a signing team for physical devices. Configure the client to enable uploads. Tap Start recording separately. The token uses Keychain.
* For Android use JDK 17, Gradle 8.14, SDK 36 and NDK r28. Set ANDROID_HOME and ANDROID_NDK_HOME. Run `rustup target add aarch64-linux-android x86_64-linux-android`, `scripts/mobile.sh android` and `gradle -p apps/android assembleDebug`. Start from the foreground. Allow microphone and notification access and tap Start again. Android Keystore protects the saved token. The foreground service owns capture. Pause and Stop release the microphone. Previously queued audio can still upload while the process lives. After process termination, use **Send pending audio · saved profile** to resume transfers with the saved server and credential. This action works without microphone or notification permission. Android can suspend or terminate the app in the background. Restart the app before changing a connected profile.

### Mobile interruptions

Both adapters require an explicit restart after a route change, a loss of microphone permission, a stopped audio engine or three seconds without input buffers. Silent PCM still counts as input. Android checks for system silencing on API 29 and above and checks for stalls independently of the blocking read. iOS stops on the beginning of an audio interruption or loss of audio services. An interruption end notification neither starts a stopped session nor cancels a later manual start.

The debug smoke tests inject route, permission, engine and stall conditions. The Swift test also injects interruption notifications into the recorder and checks that a retired tap cannot enqueue audio. The Kotlin test injects system silencing into the input monitor and verifies that a late packet cannot clear its failure. These checks exercise application logic. Physical calls, OS permission revocation, screen locking and Bluetooth handoff still require hardware tests.

### Local synthetic checks

Use disposable, booted emulators. Install OpenSSL with support for req -not_before. Put adb on PATH. Supply an iOS simulator UUID and an Android emulator serial. The script installs the debug app and uses an ephemeral local server. Android uses adb reverse. No microphone permission or worker is required.

```sh
cargo build --locked -p omni-cli
cargo build --locked -p omni-capture --example fixture
cargo test --workspace --locked
xcodebuild -project apps/ios/OmniRecorder.xcodeproj -scheme OmniRecorder \
  -destination "id=$SIMULATOR_UUID" -derivedDataPath target/xcode build
python3 scripts/mobile-smoke.py ios "$SIMULATOR_UUID"
python3 scripts/mobile-smoke.py android "$EMULATOR_SERIAL"
```

## Data path and limits

The callback submits interleaved signed 16-bit little-endian PCM to a 64-packet channel. Only packets committed to SQLite survive a crash. AES-GCM protects packet contents and stream bindings using a key derived from the token and endpoint. Row counts and sizes remain visible. The default 256 MiB budget covers pending PCM. Allow extra space for metadata, encryption and the SQLite journal. Changing the token or endpoint requires a separate directory. Preserve the old profile until it drains.

Capture stops on overflow and reports lost duration in the core. An idle uploader drops its socket after one second and waits for a committed packet. The uploader sends one packet per acknowledgement, so high round-trip latency can grow the queue. A reconnect uses the durable contiguous server cursor. Resume opens a new recording. Sample offsets stay independent of wall time. The initial handshake estimates server time from half the round trip and the local clock. A wall jump before the first connection can bias offline timestamps. The stored uncertainty includes callback drift. A positive gap is cumulative timing skew and can include startup latency.

Run `omni archive --library LIBRARY RECORDING_ID` on the server. Each supported chunk is decoded and compared byte for byte before transactional replacement. Unsupported chunks stay PCM. Retry after interruption. Worker ranges, quotas and retention use original PCM coordinates and sizes.

## Verification matrix

| Target | Observed | Still required |
| --- | --- | --- |
| macOS | Mac15,9 running macOS 27.2.1, Bluetooth route, 24 kHz mono Float32 to PCM16. A three-second run delivered 60,000 frames in 125 acknowledged packets. Zero pending bytes. Verified FLAC round trip of 120,000 bytes. Temporary data removed. | Permission denial, hotplug, sleep, longer runs |
| iPhone | iPhone 17 simulator, iOS 26.4, Swift synthetic upload. Unsigned ARM64 device build. | Physical input, screen lock, calls and route changes |
| Android | ARM64 emulator API 36.1, Kotlin synthetic upload, stopped startup and denied microphone and notification permissions with no running service | Physical input, foreground notification, contention, lock and revoke |
| Linux | Debian 13 ARM64 container, virtual ALSA input via PulseAudio, 48 kHz stereo Float32 to PCM16, pause, resume and stop | ALSA hardware, hotplug, service restart and Pi measurements |
| Windows | Windows hosted runner compiled the WASAPI adapter and passed the software suite | Hardware, exclusive access, input changes and disconnect |

Both app fixtures reject input while paused, resume and stop. An unrelated TLS trust anchor leaves 11,520 pending PCM bytes at 24 kHz mono and no acknowledgements. After a process restart with the correct certificate, each app drains the original queue without adding samples. The script verifies 12 chunks and compares every byte against the same deterministic source sent from Rust. Scoped read grants cover the complete PCM stream, samples [479, 481) across a packet boundary, and overlapping first, interior and last ranges after FLAC conversion. Android reopens the saved Keystore-backed profile on restart without receiving a token in the replay request. Use a fresh emulator with microphone permission denied. The iOS fixture feeds Float32 buffers through the production conversion code and invokes retired callbacks to verify that late audio stays out of the resumed stream. Fixtures bypass physical input and the operating system recording sessions. The first Mac test rejected a CA certificate presented as a server leaf. The repeat used a valid leaf. No raw audio or credentials belong in reports.

A separate Rust restart test ran the fixture against a stopped local server. The first process left 11,520 bytes pending. A fresh process reused the same queue with the server online and acknowledged all 24 packets across both runs, leaving zero pending bytes. The offline container check also recovered recordings after server replacement, archived them and read a range spanning two FLAC chunks.

The reconnect test disconnects a TLS peer after receiving sequence zero but before sending its acknowledgement. The peer reports that commit during resume and advances its clock by 90 seconds. Only sequence one is transmitted on the second connection. Its start sample remains 480 and its clock anchor is unchanged. After an idle interval, sequence two wakes the uploader and resumes at sample 960.

### Linux virtual input

This optional test starts a PulseAudio null sink inside an isolated container, without a host sound device or outside network access. ALSA reads its monitor through the same desktop adapter used for a microphone. The script verifies recording on both sides of a pause, explicit stop, server acknowledgements, zero pending bytes and zero reported loss. One Debian ARM64 run accepted 153,600 frames in 300 packets. PulseAudio startup delays mean the frame count can vary.

The second phase terminates PulseAudio during a read. Linux invalidates the callback before closing the stream. If the driver fails to close within two seconds, the CLI reports interruption, drains pending packets within its normal shutdown budget, then exits with an error. The test requires an explicit restart after PulseAudio returns. Physical hotplug remains a separate check.

```sh
docker build -f deploy/Dockerfile.capture --target virtual-input -t omni-alsa:dev .
docker run --rm -i --network none --cap-drop ALL --read-only --tmpfs /tmp:rw,mode=1777 omni-alsa:dev bash < scripts/linux-virtual.sh
```
