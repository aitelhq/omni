# Platform evidence

Use the [operator runbook](operations.md) to reproduce the server drill.
This snapshot covers [8ac8beb](https://github.com/aitelhq/omni/commit/8ac8beb63e1c521c2eda9eb7a8169ddb3ac92348).
See the [18 December verification pass](verification-2026-12-18.md) for additional device, simulator and screen checks.
See the [20 December fault tests](verification-2026-12-20.md) for interruption, mobile replay and package integrity results.
A build verifies compilation. A fixture exercises a data path. Only the macOS
row includes a physical microphone. No row establishes uninterrupted recording,
production capacity or a published installer.

## Capture

| Target | Input and operating constraints | Evidence and missing checks |
| --- | --- | --- |
| macOS | Allow microphone access for the launching app. Select an enumerated input and check the reported format. | [Bluetooth microphone on Mac15,9](https://github.com/aitelhq/omni/pull/60) at 24 kHz mono, pause and resume. A three-second run delivered 60,000 frames. Sleep, hotplug and extended capture remain open. |
| Windows | [Desktop input selection](../crates/omni-capture/src/desktop.rs) uses WASAPI on Windows. Check privacy permissions and exclusive use by other applications. | [Hosted build and tests](https://github.com/aitelhq/omni/actions/runs/50241735269/job/154955708462). No physical input, disconnect or contention check. |
| Linux | ALSA needs a working device and user access. Verify credentials after login changes. Restart explicitly after driver loss. | [Virtual 48 kHz stereo monitor and service interruption](audio-capture.md#linux-virtual-input) on Debian ARM64. [Ubuntu build](https://github.com/aitelhq/omni/actions/runs/50241735269/job/154955708434). Physical interfaces untested. |
| iPhone | [iOS 17+ build](audio-capture.md#mobile-builds). Grant access and start explicitly. [Preferred input](../apps/ios/Sources/Recorder.swift) depends on the audio session. Restart after interruption or route change. | [iOS 26.4 simulator and unsigned device build](audio-capture.md#verification-matrix). Synthetic buffers bypass the microphone. Calls, lock screen and route handoff need a device. |
| Android | [API 26+](../apps/android/build.gradle.kts). Start in foreground with microphone and notification permissions. The [service](../apps/android/src/main/kotlin/io/aitelecom/omni/RecorderService.kt) checks the actual route. OS suspension can interrupt uploads. | [ARM64 emulator and denied permissions](https://github.com/aitelhq/omni/pull/60). Synthetic audio only. Verify real inputs, notification, screen lock and contention. |
| Raspberry Pi Zero 2 W | Optional [Debian ARM64 build](audio-capture.md#desktop) requires ALSA and glibc. | [Board trial outstanding](https://github.com/aitelhq/omni/issues/26). No measured power, thermal, storage or microphone baseline. |

Treat built-in, USB, wired and Bluetooth microphones as candidates only when
the OS exposes them. The Mac Bluetooth test covers that single route. Check
the actual device, rate and channels on every start. Do not assume simultaneous
access with a call, unprocessed audio or automatic resume. A [route change](audio-capture.md#mobile-interruptions)
can end a recording. Report gaps and start a new recording after recovery.

### Audio limits

- The [capture core](../crates/omni-capture/src/lib.rs) accepts 1–32 channels
  and rates up to 384 kHz. These are validation bounds. Actual devices offer
  a subset. The wire format is interleaved signed 16-bit little-endian PCM.
  Conversion can lose precision. The [wire limits](ingest.md#wire-contract)
  apply to every packet.
- Budget rate × channels × 2 bytes per second before overhead. At 48 kHz
  stereo the [default 256 MiB queue](audio-capture.md) holds about 23 minutes.
  Overflow stops capture. Only committed packets survive a crash.
- [Server FLAC](../crates/omni-storage/src/capture/archive.rs) verifies decoded
  bytes before replacing each chunk. It requires 1–8 channels, at most 384 kHz
  and at least 16 frames per chunk. An unsupported chunk can stop the operation
  with earlier chunks already converted. Playback uses the original sample
  coordinates. Conversion cannot restore missing frames or reduce upload quota.

## Server

| Target and role | Evidence | Boundary |
| --- | --- | --- |
| Linux ARM64 standalone | [Clean container drill](operations.md#clean-install-drill) on Debian 13, [native package rehearsal](https://github.com/aitelhq/omni/pull/87) | Local TLS, playback and restore. No board or WAN trial. |
| Linux hosted runner | [Source build](https://github.com/aitelhq/omni/actions/runs/50241735269/job/154955708434) and [offline container replacement](https://github.com/aitelhq/omni/actions/runs/50241735269/job/154955708456) | Synthetic data, isolated worker. |
| macOS ARM64 | [Hosted tests](https://github.com/aitelhq/omni/actions/runs/50241735269/job/154955708445), [local drill](operations.md#clean-install-drill) and [package rehearsal](https://github.com/aitelhq/omni/pull/87) | Ephemeral signing key only. |
| Windows hosted runner | [CLI build, lifecycle and TLS recovery tests](https://github.com/aitelhq/omni/actions/runs/50241735269/job/154955708462) | No verified Windows installer or physical-device trial. |
| Experimental managed storage | [PostgreSQL 18 parity and rollback](https://github.com/aitelhq/omni/pull/88) on a private Unix socket | [Each operation materializes the encrypted image](managed.md). Test small vaults only. |

Other OS and architecture pairs remain unverified. See [release packaging](https://github.com/aitelhq/omni/issues/45)
and [accelerated reliability results](https://github.com/aitelhq/omni/pull/90).
The synthetic day ran faster than real time without workers. The
[24-hour trial](https://github.com/aitelhq/omni/issues/48) remains open.

## Inference

| Workload | Tested path and evidence | Limits |
| --- | --- | --- |
| Korean, English and mixed speech | Apple Silicon Metal, [Nemotron 3.5 ASR Streaming 0.6B Q8_0](transcription.md) and [language benchmark](https://github.com/aitelhq/omni/pull/62) | [Live revisions](https://github.com/aitelhq/omni/pull/63) operate on committed ranges. Kanana is a benchmark candidate. No continuous end-to-end latency guarantee. |
| Speaker turns | Apple Silicon, [Nemotron 3 Diarization Q8_0](diarization.md), [overlap evaluation](https://github.com/aitelhq/omni/pull/64) | Slots are local to one recording. They cannot establish identity. |
| Voice matching | [TitaNet CPU extraction](https://github.com/aitelhq/omni/pull/68) with [explicit participant consent](consent.md) | Synthetic speech checks do not establish recognition accuracy. Review matches. |
| Archive search and answers | [Multilingual E5 CPU fixture](https://github.com/aitelhq/omni/pull/78), [extractive answers](https://github.com/aitelhq/omni/pull/79) | Limited indexed passages. Inspect the source before relying on an answer. |
| OCR | [Isolated Tesseract container](https://github.com/aitelhq/omni/pull/85) with English and Korean text | Synthetic image crop. [Physical capture permissions](https://github.com/aitelhq/omni/issues/42) remain open. |

Capture, storage and playback require no inference worker. CUDA, Windows GPU,
mobile inference and sustained concurrent model capacity remain unverified.
