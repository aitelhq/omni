# Visual sources

The [visual v1 descriptor](../crates/omni-protocol/src/visual.rs) is
independent of the PCM stream header. Reference one PNG by its lowercase
SHA-256 digest. Accepted objects contain at most 8 MiB and 16,777,216
pixels, with neither dimension above 8192. Validate the actual bytes,
dimensions and library access before persistence.

The source kind is `photo`, `screen_region` or `video_frame`. A sampled
video frame additionally records presentation time in microseconds.
Map capture time to source frames using the recording's negotiated rate
and a clock anchor. The anchor is valid from `anchor_us` inclusive to
`until_us` exclusive. Start another mapping after a clock jump, device
change or discontinuity. Never extrapolate across a recording gap.

## Explicit capture

Run `omni review --library demo --manage` and open the private link.
Under **Privacy and retention**, select a recording, expand **Attach an
image** and specify an existing recording frame. Choose an image file or
request one browser tab or window. Entire displays are rejected. Inspect
the live preview and set pixel coordinates for the desired rectangle.
**Preview region and stop sharing** ends the stream. Only the frozen
preview is sent when you choose **Save preview**. Closing the panel,
stopping the track or losing permission during sharing discards it.

A manual attachment anchors the preview time to the chosen frame.
The vault validates and re-encodes PNG pixels and rejects missing frames.
Images follow the earlier audio or text deadline and recording deletion.
The browser can see the entire selected surface before cropping. Avoid
sensitive windows, embedded content and notifications.

### Rehearse tab capture and photo attachment

Run this opt-in drill in a graphical desktop session with Python 3.10+,
OpenSSL 3 and the Rust toolchain. Use a private virtual environment.
The test launches a separate Chromium profile and selects only a uniquely
named synthetic tab. If a picker appears, cancel it. Never select a personal
window or an entire display. To use an existing trusted test build, set
`OMNI_TEST_CHROMIUM` to its executable instead of installing Chromium.

```sh
cargo build --locked -p omni-cli
python -m pip install playwright "websockets>=15"
python -m playwright install chromium
python -m deploy.test_tab_capture
```

The [test](../deploy/test_tab_capture.py) closes a live source and separately
uses Stop and discard. Neither may upload an image. It checks the live
red and green source, selects only green, then explicitly attaches a
separate blue fixture as a photo. It reads both saved images back through
the authenticated timeline and checks every pixel. Closing a tab exercises
the browser's end-of-track behavior.

On macOS, repeat with an AppKit source and overlapping blue windows on
every attached display. This still captures only the named test window.
The operating system may require screen capture permission.

```sh
fixture=$(mktemp -d)
swiftc scripts/window-fixture.swift -o "$fixture/show"
OMNI_TEST_WINDOW="$fixture/show" python -B -m deploy.test_tab_capture
rm "$fixture/show"
rmdir "$fixture"
```

Set `OMNI_MANUAL_REVOKE=1` for an additional trial. When prompted, use
the browser's **Stop sharing** control within two minutes and leave the
source open. The drill checks for an interruption, a detached stream,
disabled saving and zero uploads. If the browser hides its sharing
controls, the check times out. A timeout does not establish revocation.

## Offline OCR

Build the optional Tesseract image on the local Docker daemon. Review the
image and use only a trusted local daemon. During processing the worker has
no network, host mounts, database key, device credentials or Docker socket.

```sh
docker build -t omni-ocr:local deploy/ocr
omni ocr --library demo
```

Each invocation processes one pending PNG, returning the frame number,
capture time and text boxes in source pixels with a top-left origin.
Run again until it returns `null`. Keep stdout private. A failed job can be
retried. The server validates coordinates and checks the source again
before committing. Removal and expiry of the image invalidate all regions.

## Timeline playback

[Timeline readers](timeline.md) can search OCR text alongside speech.
An image result opens the recording at the mapped frame. Use a speaker
filter to restrict results to voice transcripts. The image strip fetches
previews with the current session and releases them when the view changes.
The archive integration API does not include images. OCR is approximate.
