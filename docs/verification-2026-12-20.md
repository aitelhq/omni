# Capture interruption and recovery · 20 December 2026

This pass builds on the [24-hour storage trial](verification-2026-12-18.md).
It uses short fault injections. The [native build matrix](https://github.com/aitelhq/omni/actions/runs/50540978186)
uses disposable keys. No release was published.

## Results and remaining work

| Issue | Verified in this pass | Still open |
| --- | --- | --- |
| [#48](https://github.com/aitelhq/omni/issues/48) | A real loopback WSS connection broke after three acknowledgements. Five packets accumulated offline. Replacing the server allowed all 12 packets to commit. A separate trial suspended the listener beyond the read timeout and recovered all 12 packets with the same server process. Killing a checksum worker after input read required a replacement lease. The expired credential failed. | Sustained device trials, physical network transitions and worker performance on the five target systems. |
| [#52](https://github.com/aitelhq/omni/issues/52) | Physical built-in microphone on Mac15,9, macOS 27.2.1 ARM64. A one-byte queue stopped capture, acknowledged nothing and reported 21,332 µs lost. A 3.4-second process suspension interrupted the stream and required a manual restart. | OS sleep and wake, withdrawal during live recording and physical input changes. |
| [#28](https://github.com/aitelhq/omni/issues/28) | iPhone 17 simulator on iOS 27.2. Repeated with microphone permission revoked. Cold restart and termination with a backlog passed. | Real iPhone calls, lock, audio focus, microphone routes and live interruptions. |
| [#29](https://github.com/aitelhq/omni/issues/29) | Android 36.1 ARM64 emulator with host audio disabled. Backgrounded the offline app, put the emulator to sleep, revoked microphone access, woke it and force-stopped it. Restart replay passed with permission denied. | Real locked-screen recording, live permission loss, input competition and physical network changes. |
| [#54](https://github.com/aitelhq/omni/issues/54) | Debian ARM64 ALSA with a virtual PulseAudio monitor. Denying the socket prevented capture. Queue exhaustion reported 10,666 µs lost. Pause and resume delivered 244 packets. Service failure interrupted after eight packets. A new request used a replacement monitor and acknowledged 94 packets. | Physical Linux input, USB hotplug, device permissions and sleep. |
| [#45](https://github.com/aitelhq/omni/issues/45) | macOS ARM64 extracted archive passed offline Cargo lifecycle and TLS replay tests. Separate tests rejected changes to the archive, signed manifest and checksum list. | Trusted release signing, release publication and offline deployment on clean hosts. |
| [#25](https://github.com/aitelhq/omni/issues/25) | Shared desktop conversion tests preserve stereo order and little-endian PCM across seven input formats. A simulated switch from 24 kHz mono to 48 kHz stereo started a new stream at sequence and frame zero. | Physical input switches and unplug checks across desktop platforms, including Windows. |
| [#57](https://github.com/aitelhq/omni/issues/57) | Each mobile replay acknowledged 12 packets. All 11,520 PCM bytes and overlapping FLAC ranges matched Rust. The operator drill matched the same bytes after backup and restore. | The full worker-free hardware matrix still requires physical phones and desktop devices. |

## Regression tests

- A sender with one outstanding packet accepted a future acknowledgement.
  The [TLS test](../crates/omni-capture/src/reconnect.rs) injects an
  impossible sequence both during transfer and on reconnect. Only the
  pending packet can be acknowledged. A genuine lost reply still resumes.
- The first Mac suspension trial advanced from 48,128 to 48,640 frames
  before the watchdog stopped capture. With the callback guard, both
  readings were 48,640. Both runs used offline temporary queues with a
  visible recording indicator. All temporary microphone data was removed.
  The guard also stops on a forward wall-clock jump exceeding three
  seconds between callbacks. A process pause cannot prove OS sleep behavior.
- SQLite page growth was capped inside a temporary database. The failed
  insert left the original packet and byte counter intact after reopening.
- The bundle verifier previously accepted a changed SHA256SUMS file.
  The checksum list must now match the signed digest and archive name.

## Reproduce

Use the repository toolchain and OpenSSL 3. Run the operator drill on
Linux or macOS. It terminates only temporary child processes. The checksum
worker reads synthetic audio and does not load a speech model.

```sh
cargo test --workspace --locked
cargo test --locked -p omni-capture --features desktop
cargo build --locked -p omni-cli
cargo build --locked -p omni-capture --example fixture
python3 scripts/operator-smoke.py
python3 -m unittest deploy.test_bundle
docker build -f deploy/Dockerfile.capture --target virtual-input -t omni-alsa:check .
docker run --rm -i --network none --cap-drop ALL --read-only \
  --tmpfs /tmp:rw,mode=1777 omni-alsa:check bash < scripts/linux-virtual.sh
```

Follow the [mobile build steps](audio-capture.md#local-synthetic-checks).
Use disposable virtual devices. The debug fixtures generate samples
without opening a microphone. For the Android permission test use a
fresh emulator launched with `-no-audio` and no screen credential.
This option briefly grants and revokes microphone access for the test
package and sleeps and wakes the emulator.

```sh
python3 scripts/mobile-smoke.py ios "$SIMULATOR_UUID"
OMNI_AVD_REVOCATION=1 python3 scripts/mobile-smoke.py android "$EMULATOR_SERIAL"
```
