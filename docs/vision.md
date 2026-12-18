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
