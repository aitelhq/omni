# Capture reliability trial

Start with the worker-free baseline. The opt-in Rust test requires a
private temporary directory with at least 2 GiB free. It exercises the
encrypted client queue and server commit path on synthetic mono PCM
at 8 kHz. It never opens a microphone. Keep a native resource monitor
on the test process to record peak RSS and battery where applicable.

```sh
cargo test --locked -p omni-storage --test reliability -- --ignored --nocapture
OMNI_PACED_DAY=1 cargo test --locked -p omni-storage --test reliability -- --ignored --nocapture
```

The first invocation accelerates 24 hours of sample offsets. The second
paces input every 30 seconds for a wall-clock day. Every simulated hour
the harness suspends delivery for four blocks, checks queue saturation,
reopens the client and vault, and replays after a lost acknowledgement.
It requires the exact committed interval, expected byte and chunk counts,
and an empty pending queue. Commit latency excludes waiting in the spool.
This simulation does not use a network socket or reproduce physical
microphone, battery or operating system suspension behavior.

## Observed baseline

On macOS 27.2.1 ARM64 the accelerated debug build processed 2,880 blocks
(1,382,400,000 bytes) in 36.03 seconds. Peak RSS measured by the native
time utility was 22,282,240 bytes. Queue depth peaked at four packets.
The run included 24 retry attempts after lost acknowledgements. There
were zero missing frames, duplicate stored ranges or pending packets.
Commit p95 was 6.299 ms. Battery was not measured.

## Release evidence still required

For each Android, iPhone, macOS, Windows and Linux target, run a wall-clock
day on a consented test device with inference off. Record hardware, build,
OS restrictions, battery change, peak RSS, queue depth, latency percentiles,
interruptions and a source-offset ledger. Simulate actual link loss,
reconnect, low storage and restart. Count unavailable samples as explicit
gaps. Track a Raspberry Pi run independently. After baseline acceptance,
repeat with authorized workers and interrupt the worker process. Compare
job lease recovery and source intervals with the worker-free run.
