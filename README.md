# AITel Omni

**Capture everything. Remember anything.**

Omni is a self-hosted project for finding your way back to a moment through the people, words, and files you remember. It starts with conversations. The same timeline can bring together a recording, a whiteboard photo, and the document you were discussing.

> **Project status**
> Omni is in early development. The CLI and server support upload-only device grants, TLS WebSocket ingest, encrypted PCM storage, replay, scoped worker jobs and retention controls. Source builds of the capture clients are available for testing. The local timeline supports authenticated playback. Optional workers process committed recordings.

Start with the [platform evidence](docs/platforms.md) and [operator runbook](docs/operations.md) for an offline recording, playback and recovery drill.

## Audio capture comes first

The first collector targets microphone audio on **Android, iOS (iPhone), macOS, Windows and Linux**. See [build instructions and verification results](docs/audio-capture.md) before testing.

Select a built-in or external microphone, check the active input and recording indicator, and pause or stop locally. The Rust client streams PCM over TLS, keeps a bounded encrypted buffer while offline and retries missing ranges. Background recording depends on the OS and device. Interruptions must be visible.

The server stores recordings with optional lossless FLAC compression. The collector runs without AI models. Separate workers handle transcription and speaker analysis. Images, video and screen capture are outside the first collector's scope.

See the [capture design and device checks](docs/architecture.md#audio-capture) and [Audio Capture milestone](https://github.com/aitelhq/omni/milestone/4).

## System architecture

Rust is the core language for capture, the streaming protocol, storage, the server and the CLI. The design keeps Python inference workers and the TypeScript web client independent of the Rust core. The capture device can upload audio without browsing past recordings. The server manages permissions and retention. Workers on a Mac or GPU host receive only the input assigned to their job. You can switch speech models without changing the capture app.

See the [system architecture](docs/architecture.md) for module boundaries, the streaming protocol, security controls and recovery tests.

### Installation goals

The plan is to distribute a standalone Rust server with an embedded web client and SQLite for Linux, macOS and Windows. Raspberry Pi Zero 2 W is an additional Linux ARM64 test target. Install speech models on a compatible worker separately. See [portable installation](docs/architecture.md#portable-installation) for proposed platforms and release criteria. No installers are available yet.

### Run locally

Build with stable Rust, a native C toolchain, Perl and Make for bundled SQLCipher and vendored OpenSSL. On Windows use the MSVC toolchain and a native Perl installation. The resulting executable runs without a separate database, Python or Docker.

```sh
cargo build --locked -p omni-cli
./target/debug/omni init
./target/debug/omni server
```

In another terminal, run the following from the same checkout.

```sh
./target/debug/omni status
curl http://127.0.0.1:8787/health
./target/debug/omni stop
```

On Windows use `target\debug\omni.exe`. The default data directory is `~/.omni`. Set `OMNI_HOME` or pass `--home PATH` consistently for all commands to isolate a profile. Use a private, writable local directory. Startup creates missing directories and migrates `data/omni.db`. Change `listen` in `config.json` while stopped to choose a different loopback port. Only the health endpoint is exposed by default. See [encrypted audio ingest](docs/ingest.md) for device pairing, TLS configuration, backup and recovery. Keep real recordings and personal data out of this development build.

### Workers and deployment

The [deployment guide](docs/deployment.md) covers native builds, non-root containers, short-lived worker grants and deletion previews. Run the offline check to test capture, container replacement and an isolated checksum worker without a GPU or model.

### Development

With a current stable Rust toolchain, run these commands from the repository root.

```sh
cargo test --workspace --locked
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
```

The [protocol crate](crates/omni-protocol/src/lib.rs) checks the PCM example in the architecture document. No microphone, GPU or Python installation is required for these tests.

Follow the [Omni Roadmap](https://github.com/orgs/aitelhq/projects/1) for planned work.

## Find the moment

> “When did Mina say we could ship?”

You remember the conversation but not the date or the filename. Search for Mina and “ship,” then jump to the matching words in the recording. Play a few seconds on either side to hear whether the team agreed on a date or just floated an idea.

That’s the experience we’re designing for. Every search result should lead back to its source.

## From microphone to timeline

A mobile or desktop client handles capture. A Mac or GPU server you control runs speech recognition and speaker identification. The design keeps audio and inference on your own infrastructure, with no external AI APIs required.

```mermaid
flowchart LR
    A["Mobile or desktop microphone"] -->|Encrypted audio stream| B["Audio receiver"]
    subgraph localnet ["Your infrastructure"]
        B --> C["Transcription"]
        B --> D["Speaker diarization"]
        D -->|With opt-in| E["Voice matching"]
        D --> F["Conversation timeline"]
        C --> F
        E --> F
        F --> G["Search and playback"]
    end
```

- **Capture** — Preserve the microphone’s native audio quality where the device allows it. Stream PCM over a local network or Tailscale.
- **Recovery** — Buffer encrypted audio on the device during a connection loss. On reconnect, send only the missing intervals.
- **Transcription** — Show Korean and English speech as it arrives, with timestamps and speaker labels.

## Group voices now, add names later

Think of how a photo library groups familiar faces. Omni applies the same idea to voices across recordings, without asking everyone to read a script before the conversation begins.

Within a recording, speaker diarization tracks who spoke when. Across recordings, the system compares voice patterns from clear passages where only one person is speaking. Uncertain matches stay separate until you review them.

Run `omni review --library demo` to [review suggested voices locally](docs/voice-review.md). Listen to the permitted clips before confirming a name. The decision applies to the listed spans across earlier recordings. Use **Edit group** to move one clip, split out a new speaker or merge into a confirmed group. A rerun keeps names on exact source spans. Overlapping spans with changed boundaries appear under **Needs review**.

## Control over recording and retention

- Make recording visible to participants and easy to stop.
- Keep recording and long-term voice matching separate. Retain voice profiles only for participants who opt in.
- Set independent retention periods for audio, transcripts, and voice profiles.
- Show which clips, voice data, and search entries a deletion will affect before you confirm it.

See [Local timeline](docs/timeline.md) for reader accounts, recording queries and time-limited playback.

See [Local memory](docs/memory.md) for source-linked summaries.

See [Visual sources](docs/vision.md) for optional image attachment, offline OCR and timeline navigation.

The optional [PostgreSQL profile](docs/managed.md) stores encrypted pages for small-vault migration and parity testing.
