Synthetic, license-free fixtures for `e2e/inline-media-playback.spec.ts` (#2327).

- `clip.webm`: 2 s, 64x48 VP8 ball test pattern, video track only. An audio track
  is left out on purpose: with no audio sink (headless CI/worker hosts) Chromium
  stalls the media clock of a clip that has one, so `currentTime` never advances.
- `voice.ogg`: 3 s, 440 Hz Opus tone in Ogg (played through `<audio>`).

Regenerate with GStreamer (`vp8enc`, `opusenc`, `webmmux`, `oggmux`):

    gst-launch-1.0 -q videotestsrc num-buffers=30 pattern=ball ! video/x-raw,width=64,height=48,framerate=15/1 \
      ! vp8enc deadline=1 target-bitrate=50000 keyframe-max-dist=15 ! webmmux ! filesink location=clip.webm
    gst-launch-1.0 -q audiotestsrc num-buffers=150 samplesperbuffer=960 freq=440 ! audio/x-raw,rate=48000,channels=1 \
      ! opusenc bitrate=16000 ! oggmux ! filesink location=voice.ogg
