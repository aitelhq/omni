# Capture verification · 18 December 2026

The [source baseline](https://github.com/aitelhq/omni/commit/d5aca2c1aff4b168f0aae484f514e4e5ba145b48)
was built without an inference worker in the recording path. See
[platform limitations](platforms.md) and the [operator drill](operations.md).
All credentials, microphone data and test images were temporary. The counts
below exclude previous runs.

## Audio evidence for issues 25 and 57

| Target | Observed in this pass | Still unverified |
| --- | --- | --- |
| [macOS #52](https://github.com/aitelhq/omni/issues/52) | Mac15,9, macOS 27.2.1 ARM64. Two physical inputs selected by ID. Local WSS, pause, resume, stop and FLAC verification. | Live permission withdrawal, real sleep/wake, switching or unplugging during a stream. |
| [iOS #28](https://github.com/aitelhq/omni/issues/28) | Disposable iPhone 17 simulator, iOS 26.4. Synthetic Float32 buffers through the Swift converter. Interruption and late callback checks. | Physical microphone, external routes, lock, calls, competing sessions and real network transitions. |
| [Android #29](https://github.com/aitelhq/omni/issues/29) | Disposable ARM64 API 36 emulator with host audio disabled. Synthetic PCM16, saved credentials, denial of notification and microphone permissions. No recording service after denial. | Real microphone and routing, screen lock, contention, permission loss during live capture and physical network loss. |
| [Linux #54](https://github.com/aitelhq/omni/issues/54) | Debian 13 ARM64 container with a virtual ALSA monitor. Audio service termination interrupted capture. Explicit restart worked. | Hardware, permissions, USB hotplug and sleep. |
| [Windows #53](https://github.com/aitelhq/omni/issues/53) | [Hosted build and software checks](https://github.com/aitelhq/omni/actions/runs/50253363225) only. | WASAPI devices, permission changes, exclusive mode and disconnect on a physical PC. |

### Mac microphone observations

A visible local panel indicated capture, pause and stop. Each input used a
separate invocation of the desktop CLI and a temporary TLS server. The
database did not advance during the pause. Each resume created a separate
recording beginning at frame and sequence zero. Each range had contiguous
sequence numbers and its frame count matched the sum of its chunks.

| Input | Native to wire | Frames before / after pause | Acknowledged packets | PCM bytes checked after archive |
| --- | --- | --- | ---: | ---: |
| Built-in | 48 kHz mono Float32 to PCM16 | 117,248 / 117,760 | 229 + 230 | 469,504 |
| Bluetooth | 24 kHz mono Float32 to PCM16 | 47,040 / 59,040 | 98 + 123 | 212,160 |

Both clients exited with zero pending bytes and zero reported lost
microseconds. These counters start at delivered callbacks. They cannot
measure initial device startup delay or missing audio before the first
callback. The [archiver](../crates/omni-storage/src/capture/archive.rs)
checked each decoded chunk against the original bytes. Both temporary
profiles, keys and queues were removed. No live device switch was induced.

### Mobile replay

Both [mobile fixtures](../scripts/mobile-smoke.py) used 24 kHz mono
synthetic input. Each rejected an unrelated certificate, kept 12 packets
queued, then acknowledged all 12 on cold restart. Full PCM and overlapping
FLAC ranges matched the Rust reference. The test ran separately on each
virtual device. The Android replay used the saved profile. See the
[build and reproduction steps](audio-capture.md#local-synthetic-checks).

### Linux audio service interruption

The local Docker storage pool had insufficient space for a fresh build.
We rebuilt the CLI and desktop client from the baseline on a temporary
mounted workspace in a Debian ARM64 test container. The offline run used
the rebuilt binaries with no host sound device. The [virtual input
test](../scripts/linux-virtual.sh) read 48 kHz stereo Float32 and sent PCM16.
Start, pause, resume and stop delivered 155,136 frames in 303 packets.
After service loss the next run reported interruption and exited with code
1 after 6,144 frames. The driver did not close within the shutdown budget.
The client did not reopen it automatically. A fresh start after recovery
delivered 48,128 frames in 94 packets. All three runs drained their queues.
A separate [hosted Linux check](https://github.com/aitelhq/omni/actions/runs/50257139906/job/155006471042)
built the corrected Dockerfile and passed the same script.

## Visual capture for issue 42

The [headed Chromium drill](vision.md#rehearse-tab-capture-and-photo-attachment)
used real browser tab sharing with a uniquely named test source. The browser
selected the tab automatically. Closing the source and separately pressing
Stop and discard each prevented an upload. The selected crop contained
40,000 green pixels within tolerance and no red or blue contamination.
A separate explicitly saved 64 × 64 blue photo also matched on readback.
The test used no personal windows. It does not exercise macOS permission
revocation or native window isolation across physical displays.
