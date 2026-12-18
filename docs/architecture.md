# Omni system architecture

**Design proposal for [Foundation](https://github.com/aitelhq/omni/milestone/1).** Rust is the selected core language. The workspace implements local startup, [authenticated audio ingest](ingest.md), encrypted storage and replay. The [worker and retention guide](deployment.md) describes the current job queue, scoped access and live deletion. The [timeline API](timeline.md) scopes reader sessions and transcript search to a single library.

A phone should be able to keep recording while a GPU server restarts. Replacing a Korean speech model should leave the original recording and any speaker corrections intact. Adding a camera should require a capture adapter and a processor, with no change to how a user grants access or deletes a recording.

## Rust workspace

Use a single Cargo workspace. Share protocol types, buffering and recovery logic across the server and capture clients. Keep audio callbacks free of blocking I/O and pass frames through bounded queues. Measure missed frames and queue pressure on each device.

| Component | Boundary | Status |
| --- | --- | --- |
| [omni-protocol](../crates/omni-protocol/src/lib.rs) | Serde wire types and stateless PCM validation, independent of platform APIs | Initial implementation |
| omni-core | Recording state, time ranges and retry rules | Planned |
| omni-capture | Audio adapters, local buffering and device uploads | Planned |
| omni-storage | Media and database interfaces | SQLite metadata, encrypted capture, replay, durable jobs and artifact lineage |
| omni-server | Ingest, access policy, queries and job dispatch | Local control, TLS ingest, scoped worker endpoints and retention sweeps |
| omni-cli | Configuration and process entry points | Lifecycle, device grants, snapshots, dispatch and deletion controls |

Keep dependencies directed toward the shared types. Capture must never depend on server storage or inherit server credentials. The server uses Tokio, Axum, rustls and rusqlite with SQLCipher. Evaluate CPAL for desktop audio.

Use Swift and Kotlin for device permissions and mobile audio sessions. Evaluate UniFFI for calling the shared Rust code. Keep unsafe platform bindings isolated from safe protocol code. Python workers communicate through the versioned job protocol so a worker can run on a separate host. A TypeScript client consumes the server API.

## Deployment

Keep one repository. Start with a capture app, a modular server and isolated worker processes. The server owns policy and durable state. Workers can run on the same Mac or on a separate GPU host. Each box inside the server is a code boundary and can share a process.

```mermaid
flowchart LR
    Phone["Capture device"] -->|Authenticated stream| Ingest
    UI["Timeline client"] -->|User session| API
    subgraph Server["Omni server"]
        Ingest["Ingest"] --> Records["Recordings and time ranges"]
        Records --> Jobs["Job dispatcher"]
        API["Query and playback API"] --> Records
        API --> People["People and corrections"]
        API --> Search["Search index"]
        Jobs --> Results["Result validation"]
        Results --> Search
        Results --> People
        Policy["Access and retention policy"] -.-> Ingest
        Policy -.-> API
        Policy -.-> Jobs
        Policy -.-> Results
    end
    Records --> Media["Encrypted media store"]
    Jobs -->|Scoped input| Workers["Replaceable processors"]
    Workers -->|Timed results| Results
```

Use a local directory for media. The standalone profile uses embedded SQLite for metadata and durable jobs. The managed profile can use PostgreSQL through the same server interfaces. Keep search behind a separate interface and test Korean and English queries on both profiles. Keep object storage behind the same media interface. A durable job table lets one server recover unfinished work after a restart. A separate message broker is optional. Only the server needs database credentials.

## Portable installation

**Proposed targets, pending device tests.** Install by role. A capture device should need neither a database service nor an inference runtime. A server should accept recordings before any models are installed.

| Role | Proposed implementation | Distribution target |
| --- | --- | --- |
| Server and CLI | Rust, embedded web assets and SQLite | Native archives for Linux, macOS and Windows on x86-64 and ARM64. Optional multi-architecture Linux container |
| Desktop and edge capture | Rust agent with platform audio adapters | Native packages for the same targets, with Raspberry Pi OS 64-bit on Zero 2 W as a separate exploratory test |
| Mobile capture | Swift on iOS and Kotlin on Android | Platform apps sharing the capture protocol and conformance fixtures |
| Inference | Python reference worker or another compatible executable | Separate versioned CPU, Apple Silicon or NVIDIA packages where supported by the model |
| Web client | TypeScript compiled to static assets | Served by the server without a Node.js runtime on the host |

### Installation contract

- Publish a server executable per OS and CPU architecture. Bundle the web client and database driver. Require no compiler, Docker, Python, Node.js or external database for standalone use. Keep mutable state outside the installation directory.
- Package native audio dependencies separately from the server. Document microphone permissions, system libraries and supported capture formats per OS. Never assume a successful cross-build proves microphone access.
- Bind to loopback on first launch. For remote capture, explicitly configure a private listener, establish TLS trust and pair the device. Run each role with the minimum OS privileges it needs.
- Ship signed release manifests with artifact checksums. Support offline installation from a verified bundle. Keep inference runtimes and model weights optional. Record model origin, license, digest, language coverage and hardware requirements. The [offline model installer](model-packs.md) checks compatibility and available storage before activating a pack on Apple Silicon. Preserve the previous working version on failure.
- Keep recognition languages independent of the host locale. A user can add Korean or English support on a compatible worker without reinstalling the capture app. Report unsupported language or hardware combinations explicitly. Never fall back to a cloud provider automatically.
- Keep SQLite on local storage with the server as its sole owner. Remote workers always use the job protocol. Test backup and restore before schema upgrades. Document migration between storage profiles before advertising it.

### Release criteria

Track build, clean installation, offline startup and hardware verification separately for each OS, architecture and role. Publish only tested combinations as supported. For the server, ingest and replay a fixture after a restart without internet access or an installed worker. For capture, test a real microphone, permission denial, disconnect recovery and bounded memory on the target device. On mobile, include screen lock and audio interruptions. For inference, test model installation and rollback on each advertised backend.

## Module boundaries

| Module | Responsibility | Access limit |
| --- | --- | --- |
| Capture | Read a sensor, show recording state, buffer and retry | Upload to its own session and read its acknowledgements |
| Ingest | Authenticate the device, validate frames, enforce quotas and commit chunks | Append to authorized streams. No history browsing |
| Records | Track source objects, sample ranges, gaps and derived artifacts | Mediate media reads. Never return storage credentials |
| Dispatcher | Schedule work, lease ranges and retry failures | Assign only permitted input types and time ranges |
| Processors | Produce transcripts, speaker turns, embeddings or other derived data | Read assigned input and submit a typed result for that job |
| People | Compare opted-in profiles, record uncertain groups and preserve human edits | Match within one library and its consent scope |
| Query API | Authorize search, playback, edits and deletion | Check each object and action, including previews and exports |
| Policy | Enforce device grants, consent, retention and revocation | Record decisions without copying media or transcript text into logs |

A library is an access boundary. A recording belongs to one library and contains one or more streams. The server derives the library from an authenticated grant. It rejects conflicting identifiers from a client.

## Audio capture

After Foundation, [Audio Capture](https://github.com/aitelhq/omni/milestone/4) delivers microphone audio to a self-hosted server before any inference worker is installed. Listening and People consume stored or live audio later. The first release excludes system audio loopback, images, video and screen recording. Future sources can share authentication, queueing, transport and deletion while defining their own descriptors.

### Platform targets

All five targets require physical device tests. Backend choices are candidates to validate.

| Target | Native adapter | Additional checks |
| --- | --- | --- |
| Android | Kotlin, AudioRecord and foreground recording controls | Screen lock, microphone contention, permission withdrawal and process restart |
| iOS on iPhone | Swift, AVAudioSession and AVAudioEngine | Screen lock, calls, route changes and session interruption |
| macOS | Rust with Core Audio | Permission prompts, input switches and sleep or wake |
| Windows | Rust with WASAPI | Default device changes, exclusive access conflicts and USB disconnect |
| Linux | Rust with PipeWire or ALSA | Device permissions, hotplug and audio service restart |

Raspberry Pi Zero 2 W is a separate Linux ARM64 feasibility test. Its results do not gate the five target platforms.

See the [current implementation and verification matrix](audio-capture.md) for supported builds and remaining hardware checks.

### Capture pipeline

1. **Native input.** Require permission and an explicit local start. Let the user choose an available built-in or external microphone. Show the actual route, recording state and any conversion. Keep start, pause, resume and stop accessible. Stop reading immediately on pause, stop or permission loss. Never silently switch to another microphone.
2. **Shared Rust client.** Pass frames through a bounded queue without blocking the audio callback. Track sequence, sample offsets and a monotonic clock anchored to server time. Report drift, dropped ranges and interruptions. Follow OS background restrictions. Require explicit resume after an interruption.
3. **Local recovery.** Pair each device with an upload-only grant. Use platform secure storage for secrets and an encrypted, size-limited spool for unacknowledged frames. Stop collecting on local stop even if earlier uploads are pending. Reconnect with TLS, reconcile durable ranges and resend only missing data.
4. **Server storage.** Stream interleaved s16le PCM in v1. Preserve the source rate and channel layout where possible. Disclose bit-depth conversion or reject unsupported input before streaming. A format or route change starts a new stream. Optional server-side FLAC must decode to the exact accepted PCM bytes and preserve source ranges. It cannot recover precision lost before ingest.
5. **Worker isolation.** Keep inference and model downloads off the collector. A missing or stalled worker must not interrupt capture or durable storage.

### Release evidence

For each OS, record the hardware, OS version, actual input format, external microphone results where supported, permission denial, controls, background behavior and interruption recovery. Run with no worker and simulate disconnect, restart, spool overflow and retransmission. Compare received sample ranges and decoded audio with the source fixture. Report gaps and duplicate counts. Keep build results separate from hardware evidence. Use synthetic or consented recordings and publish only redacted results.

## Capture contract

Use a versioned envelope for all sensors. Keep codec details in the stream descriptor. A capture client can use a TLS WebSocket over a LAN or Tailscale. Preserve the device sample rate and channels. Resample only the worker's input copy.

Example PCM chunk header followed by a binary payload of 100 ms of mono audio. The server issues the recording and stream IDs when capture starts.

```json
{
  "version": 1,
  "recording_id": "rec_42",
  "stream_id": "mic_1",
  "sequence": 12,
  "media_type": "audio/pcm",
  "encoding": "s16le",
  "sample_rate_hz": 48000,
  "channels": 1,
  "start_sample": 57600,
  "sample_count": 4800,
  "payload_bytes": 9600
}
```

1. Validate the negotiated format, size, sequence and time range before accepting bytes. Reject unsupported major versions. Establish a new stream on format changes.
2. Commit the media and its metadata before acknowledging durable receipt. Reconcile orphaned objects after a crash. A repeated stream ID and sequence with identical content is safe to acknowledge again. Reject conflicting content.
3. Return the contiguous acknowledged sequence and any missing ranges. The device keeps an encrypted, bounded buffer and resends missing chunks after reconnecting. Report buffer overflow as a visible gap. Never synthesize silence to hide loss.
4. Run transcription and diarization independently on overlapping windows. Show provisional text immediately and revise speaker assignments by source range. Finalize from durable audio after an interruption. A slow worker must never block capture.

Use sample offsets for audio alignment and an explicit mapping to the recording clock for other sensors. Images use capture timestamps and media references. They do not need PCM fields.

### PCM session v1

The [session decoder](../crates/omni-protocol/src/session.rs) operates on an ordered byte stream. Transport authentication and durable receipt belong to later ingest work. Prefix each JSON offer or PCM header with its UTF-8 byte length as an unsigned big-endian 32-bit integer. The decoder accepts 1 to 4,096 bytes of JSON. The explicit limit applies before reading the JSON body.

```json
{"version":1,"encoding":"s16le","sample_rate_hz":48000,"channels":1,"max_payload_bytes":1048576}
```

1. The server supplies the recording and stream IDs. Accept version 1 with interleaved signed 16-bit little-endian audio, 1–32 channels and 1–384000 Hz. The client's proposed maximum must fit at least one sample per channel. Return the serialized session with the assigned IDs, accepted format, payload limit capped at 1 MiB and initial counters set to zero.
2. Send one prefixed PCM header followed immediately by its declared raw bytes. Sequence and start sample both begin at zero. Increment sequence by one and start sample by the preceding per-channel sample count. The example above shows the thirteenth chunk.
3. Reject mismatched IDs, versions, lengths, sequences and ranges before allocating the PCM buffer. Discard a malformed or truncated connection. The live decoder advances only after receiving the entire frame.
4. For a sample rate, encoding or channel change, finish the current stream and negotiate a new stream ID with fresh counters. Preserve its mapping to the recording clock. Resumable upload and replay of committed ranges are separate ingest responsibilities.

### Local storage and process control

The server holds an exclusive file lock per profile. Status checks that lock and reports the bound address. Stop requests use a local file and require write access to the profile. No network shutdown route is exposed. Remote binds require explicit opt-in and TLS. Only paired native clients can upload.

SQLite migrations run in an immediate transaction using `user_version`. Newer schemas fail closed. Composite keys enforce library ownership. Each sequence identifies one half-open sample range within its stream. SQLite integers are signed 64-bit values. Out-of-range protocol counters fail persistence. The original metadata schema is separate from the [encrypted capture database](ingest.md#encryption-and-recovery-boundaries). Each device belongs to one library. Capture sessions refer to that device, and each chunk stores PCM and sample bounds together.

## Replaceable processing

The CLI assigns one leased range at a time. The [worker protocol](workers.md) matches live and backfill requests to a compatible adapter before granting access. A checksum worker verifies the full path without a model. Speech adapters remain development targets.

Each adapter declares its input types, output schema version, supported languages, streaming capability, hardware requirements and model revision. The server selects a compatible adapter by configuration. An offline adapter can backfill recordings. It cannot satisfy a live transcription request.

A job contains an opaque ID, source range, operation, model revision and a short-lived lease. The server streams the authorized bytes to the worker. The queue holds references only. Validate the lease, library, result type, source bounds and deletion state before committing any result.

- **Transcription** returns timestamped text revisions. Evaluate Korean CER, English WER and mixed-language examples separately with the [local replay benchmark](../benchmarks/asr/README.md).
- **Diarization** returns recording-local speaker IDs and possibly overlapping turns. Measure diarization error separately from transcription.
- **Voice matching** uses [embeddings from eligible single-speaker spans](embeddings.md). A recording-local speaker label never grants permission to keep a voice profile. Keep uncertain matches unlinked and [review recurring voice suggestions](voice-groups.md) within the library.
- **Future processors** can add OCR or summaries through new result types. An OCR worker has no reason to read audio or voice profiles.

Key derived outputs by source range, operation, model revision and configuration digest. Deduplicate retries and track the active revision. Keep user names, merges, splits and corrections separately from model output. Reprocessing must preserve those edits and flag ambiguous mappings for review.

## Security and data lifecycle

Assume a lost phone, an untrusted network peer and a compromised processor. The host running a worker can see the plaintext assigned to it. Run sensitive jobs only on hosts the operator trusts.

- Pair devices with individual revocable credentials in platform secure storage. Require authenticated TLS even on a private network. Revocation closes active streams and blocks replay. Keep user sessions separate from upload grants.
- Deny access by default. Scope worker credentials to one job, operation, range and expiry. Isolate adapters in separate processes with restricted filesystem access, no database access and outbound traffic limited to the server. Provision verified model files separately.
- Encrypt media, metadata volumes, indexes and backups at rest. Keep keys outside the data directory and repository. Exclude raw audio, voice vectors, tokens and transcript text from telemetry.
- Show a persistent recording indicator and provide immediate pause and stop. Do not retain cross-recording voice profiles by default. Require [participant opt-in](consent.md) before persisting a profile or matching across sessions. If eligibility is unclear, keep labels local to the recording.
- Maintain independent retention policies for audio, transcripts and profiles. Track source references for clips, embeddings, summaries and index entries. When audio expires, disable playback and show that the source expired on any separately retained transcript.
- For a full deletion, preview affected objects, revoke reads, cancel jobs and mark the source deleted before purging derived copies. Reject late writes. Rebuild shared profiles from remaining eligible sources or remove them. On consent withdrawal, remove the affected profile and matches. Expire backup copies on a documented schedule and reapply deletion records before serving a restore.

Design references include [NIST SP 800-207](https://csrc.nist.gov/pubs/sp/800/207/final) and the [OWASP Authorization Cheat Sheet](https://cheatsheetseries.owasp.org/cheatsheets/Authorization_Cheat_Sheet.html).

## Foundation acceptance checks

| Scenario | Expected evidence |
| --- | --- |
| Disconnect the phone, restart the server and replay chunks | Each range appears once. Missing audio is visible |
| Stop the GPU worker during capture | Durable receipt continues and processing resumes from the last committed range |
| Swap a live model on the same bilingual fixture | Compare error rates and p95 time to first text and final speaker assignment on the same hardware |
| Use a device credential for playback or a worker lease for another library | Both requests fail without leaking metadata |
| Revoke a device during an upload | The stream closes and reconnect fails |
| Process a conversation without profile consent | Speaker turns exist only within the recording. No persistent voice profile exists |
| Delete a recording while a job runs, then restore a backup | Late results are rejected and deleted content stays unavailable after restore |
