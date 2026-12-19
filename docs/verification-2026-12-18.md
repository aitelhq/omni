# Capture verification · 18–19 December 2026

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
| Built-in | 48 kHz mono Float32 to PCM16 | 117,248 / 117,760 | 229 + 230 | 470,016 |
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
With the source tab left open, pressing Chrome's own **Stop sharing**
control produced the interruption state, cleared the live stream, disabled
saving and generated zero upload requests. The first attempts timed out
because the test launcher hid the sharing bar. The manual drill now
enables it. This measures browser withdrawal, not a change to macOS
privacy settings.

In a separate run, Chromium selected an AppKit window and reported
`displaySurface=window`. A blue window overlapped the selected area and
each of the other two displays had a blue decoy. The saved crop again
contained 40,000 green pixels within tolerance. No personal windows or
entire displays were selected.

## Package and container checks for issue 45

The [native rehearsal](https://github.com/aitelhq/omni/actions/runs/50256862927)
uses a fresh Ed25519 key on each runner. It signs the manifest, verifies
the digest, rejects an altered archive, restores and extracts the candidate
and runs lifecycle and upload tests against the extracted executable.
Cargo runs offline after dependency fetch. The hosted VM still has network
access. These keys and hashes do not authorize production distribution.

All six jobs passed at `c404068`. These digests identify the disposable
archives tested in that run. No release was published.

| Runner target | Candidate SHA-256 |
| --- | --- |
| [linux-arm64](https://github.com/aitelhq/omni/actions/runs/50256862927/job/155005534965) | `9e1a7a6ddff87dc02873a23d0fad1ce6449a616000e1d4efab10b00ddd6e8ebc` |
| [linux-x86_64](https://github.com/aitelhq/omni/actions/runs/50256862927/job/155005534939) | `498b4c7ff3cd35402fdf141f86f921328ba18c9fdd9a241a23fa198c020ad7d6` |
| [macos-arm64](https://github.com/aitelhq/omni/actions/runs/50256862927/job/155005534683) | `cb84533abb6c545a14cab1004d43c05655c57b8723b848476c6aad58c6247728` |
| [macos-x86_64](https://github.com/aitelhq/omni/actions/runs/50256862927/job/155005535398) | `5c52342d086bc9af0bb4825aa2d6dab9b5360d4d5d351f604378944ae677a698` |
| [windows-arm64](https://github.com/aitelhq/omni/actions/runs/50256862927/job/155005534954) | `4d69f9a5e37cd478cf062a5b3be73ab30c990a8bc0c86e20f5d1e452e91e6ac9` |
| [windows-x86_64](https://github.com/aitelhq/omni/actions/runs/50256862927/job/155005535047) | `3232b28431cc5cda73a76f6e12421ade6351f71b56dba74979c27d6ac4308579` |

The [container checks](https://github.com/aitelhq/omni/actions/runs/50258504546)
passed on both AMD64 and ARM64 Linux runners. These jobs exercise recovery
and worker isolation. They do not publish images.

## Paced storage trial for issue 48

The [synthetic day](../crates/omni-storage/tests/reliability.rs) started at
08:19:33 UTC on 18 December and passed on 19 December after 86,400.696
seconds on macOS ARM64. The test used one 30-second 8 kHz mono PCM16
packet every 30 seconds. Every hour it delayed delivery, tested a full
spool, reopened the encrypted queue and vault and repeated a commit
after a simulated lost acknowledgement.

| Measurement | Result |
| --- | ---: |
| Committed packets | 2,880 |
| Contiguous frame range | [0, 691200000) |
| PCM bytes | 1,382,400,000 |
| Retried acknowledgements | 24 |
| Peak / final pending packets | 4 / 0 |
| Missing frames / duplicate ranges | 0 / 0 |
| Local commit p95 | 20.206 ms |
| Maximum resident set reported by macOS time | 18,333,696 bytes |

The host used both AC and battery power. Across 1,434 samples roughly
one minute apart, charge ranged from 36% to 100% and 149 samples showed
battery power. Other applications shared the host, so these readings
cannot isolate the test's energy cost. The temporary data directory was
empty after exit. This trial covers storage and replay. Live microphones,
transport latency, actual network loss and worker restarts require
separate measurements.

To repeat the paced run, allow more than 1.38 GB for audio and database
overhead and keep the host awake.

```sh
OMNI_PACED_DAY=1 cargo test --locked -p omni-storage --test reliability -- --ignored --nocapture --exact synthetic_day
```
