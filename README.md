# AITel Omni

**Capture everything. Remember anything.**

Omni is a self-hosted project for finding your way back to a moment through the people, words, and files you remember. It starts with conversations. The same timeline can bring together a recording, a whiteboard photo, and the document you were discussing.

> **Project status**
> Omni is in the design stage. This repository describes the system. There is no runnable app or server yet.

## System architecture

Omni separates capture, storage, processing and access. The capture device can upload audio without browsing past recordings. The server manages permissions and retention. Workers on a Mac or GPU host receive only the input assigned to their job. You can switch speech models without changing the capture app.

See the [system architecture](docs/architecture.md) for module boundaries, the streaming protocol, security controls and recovery tests.

### Installation goals

The plan is to distribute a standalone Go server with an embedded web client and SQLite for Linux, macOS and Windows. A Raspberry Pi can run just the capture agent. Install speech models on a compatible worker separately. See [portable installation](docs/architecture.md#portable-installation) for proposed platforms and release criteria. No installers are available yet.

## Find the moment

> “When did Mina say we could ship?”

You remember the conversation but not the date or the filename. Search for Mina and “ship,” then jump to the matching words in the recording. Play a few seconds on either side to hear whether the team agreed on a date or just floated an idea.

That’s the experience we’re designing for. Every search result should lead back to its source.

## From microphone to timeline

The phone handles capture. A Mac or GPU server you control runs speech recognition and speaker identification. The design keeps audio and inference on your own infrastructure, with no external AI APIs required.

```mermaid
flowchart LR
    A["Phone microphone"] -->|Encrypted audio stream| B["Audio receiver"]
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
- **Recovery** — Buffer audio on the phone during a connection loss. When the phone reconnects, send only the missing intervals.
- **Transcription** — Show Korean and English speech as it arrives, with timestamps and speaker labels.

## Group voices now, add names later

Think of how a photo library groups familiar faces. Omni applies the same idea to voices across recordings, without asking everyone to read a script before the conversation begins.

Within a recording, speaker diarization tracks who spoke when. Across recordings, the system compares voice patterns from clear passages where only one person is speaking. Uncertain matches stay separate until you review them.

Listen to a few sample clips before naming a group. The name carries back to earlier conversations. If one person appears in two groups, merge them. If a clip belongs to someone else, move it without relabeling the whole conversation.

## Control over recording and retention

- Make recording visible to participants and easy to stop.
- Keep recording and long-term voice matching separate. Retain voice profiles only for participants who opt in.
- Set independent retention periods for audio, transcripts, and voice profiles.
- Show which clips, voice data, and search entries a deletion will affect before you confirm it.
