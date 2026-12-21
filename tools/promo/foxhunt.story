# Fox hunt, a YouTube Short (1080 x 1920), recorded from the simulator (the firmware's own screens). Format: see
# preview.story; `format: short` makes it vertical. The hidden transmitter is the simulator's `event fox` (H): its
# level sweeps a first pass peaking near -68 dBm 4 s after it comes on, and a stronger one near -57 at 13 s, every
# 20 s. The video shows only the second pass (the first goes by before recording starts). Claims: CLAIMS.md (FOX-1 to FOX-3).

kind: intro
title: Find a hidden transmitter
left: with your RT-950 Pro.
seconds: 4.5
format: short
key_gap: 900
---
title: MENU 0 4 7
left: Fox hunt: the signal level, big.
right: ▲▼ set the history, 5 to 60 s.
setup: home; event fox; wait 4000ms
script:
  wait 600ms
  menu 0 4 7
  wait 900ms
  press UP
  wait 900ms
  press 1
  wait 900ms
hold: 1
---
title: Turn the antenna
left: Green while the squelch is open. || The peak holds the strongest.
setup: wait 10ms
script:
  wait 7500ms
hold: 1.5
---
title: Keep hunting
left: 2 clears the peak; 1 starts over. || The screen stays lit all hunt.
setup: wait 10ms
script:
  wait 1200ms
  press 2
  wait 2500ms
hold: 2
---
kind: outro
title: Ferrite
left: Free firmware for the Radtel RT-950 Pro. || ferritefw.dev
seconds: 5
