# Ferrite on the Radtel RM-08 (the mobile), recorded from the simulator built for it (`radio: rm08`: its 320 x 240
# landscape screen, its UI). Format: see the top of preview.story. Silent, paced to be read. Sources for every
# caption: CLAIMS.md's rm08.story table. The RM-08 isn't released yet: the captions say it's coming.

kind: intro
title: Ferrite on the Radtel RM-08
left: The free firmware for the RT-950 Pro, coming to Radtel's RM-08 mobile radio. The same features, drawn for its landscape screen.
seconds: 6
radio: rm08
key_gap: 900
---
title: Home, drawn for a mobile
hold: 2.5
layout: right
left: Two slots as large rows, each with its frequency or channel name, mode, power and tones; the third along the bottom.
right: Larger text throughout. On a fixed supply the status bar shows the supply in the battery's place, and its volts only when they run low.
setup: wait 1s
script:
  wait 2000ms
  press SLOT
  wait 2000ms
  press SLOT
  wait 2500ms
---
title: Drive view
hold: 2.5
layout: left
left: MENU 0 7 3 5: home as one big card, for a glance from the driver's seat, the whole card green while it receives.
right: On Auto it comes up by itself while the GPS says the car is moving, and goes when it stops. A passenger hides it with MENU and EXIT held together.
setup: home
script:
  menu 0 7 3 5
  wait 1500ms
  knob 1
  wait 1200ms
  home
  wait 3000ms
  press SLOT
  wait 2500ms
  press SLOT
  wait 2500ms
---
title: Menus you can read
hold: 2.5
layout: right
left: Large rows, the help line and the menu number under them.
right: The same menu numbers as on the RT-950 Pro, so the manual and Ferrite Console say the same thing on both radios.
setup: menu 0 7 3 5; knob -1; home
script:
  wait 800ms
  menu 0 6
  wait 1500ms
  press DOWN
  wait 900ms
  press DOWN
  wait 900ms
  press DOWN
  wait 1500ms
---
title: Band scope
hold: 2.5
layout: left
left: Hold 1 to see what's on the air around you, live, across the wide screen.
right: The knob moves the marker; the strongest signal is named, and OK tunes to it.
setup: home
script:
  hold 1
  wait 3000ms
  knob 3
  wait 2500ms
---
title: Shortwave and SSB
hold: 2.5
layout: right
left: The RM-08 has the same broadcast receiver chip: HF mode (MENU 0 3 3) gives AM on long, medium and short wave.
right: And USB, LSB and CW with the SSB patch, imported from the radio's own stock firmware.
setup: press BACK; home; menu 0 3 3; wait 3s; type 9580; press OK; wait 2500ms
script:
  wait 900ms
  type 7074
  press OK
  wait 1500ms
  press SIDE2
  wait 3500ms
  knob 3
  wait 2000ms
---
title: APRS
hold: 2.5
layout: left
left: APRS mode (MENU 0 5 3) puts APRS on slot C, along the bottom: the last station and the count.
right: The heard list with each station's symbol, its distance and direction; messages, beacons and the rest, as on the RT-950 Pro.
setup: press BACK; press BACK; home
script:
  wait 800ms
  menu 0 5 3
  wait 900ms
  knob 2
  wait 900ms
  home
  wait 3500ms
  menu 0 5 1
  wait 3500ms
---
title: A message to you
hold: 2.5
layout: right
left: A message to you shows as a card on home: who sent it, how far away and which way, and the whole text.
right: Push replies.
setup: press BACK; home
script:
  wait 800ms
  event message
  wait 4000ms
---
title: Bluetooth audio
hold: 2.5
layout: right
left: The RM-08's own Bluetooth module is an audio one: MENU 0 3 9 searches for devices, connects one and sets its volume.
right: A menu of its own, at a number the RT-950 Pro shows greyed, so every number means the same thing on both.
setup: press BACK; press BACK; home
script:
  menu 0 3 9
  wait 3500ms
---
kind: images
title: Sneak peek: Ferrite Touch
left: A 7" touch panel as a remote head for an RM-08 running Ferrite, on one USB cable.
right: Slots A, B and C as cards, a keypad for frequencies, the radio's own screen, its audio, and a web page for your phone. The theme follows the radio's. || touch.ferritefw.dev
images: img/touch-dark.png; img/touch-entry.png; img/touch-night.png
seconds: 4
footer: FERRITE TOUCH · SNEAK PEEK · DRAWN BY ITS FIRMWARE'S OWN CODE AT 1024 × 600
---
kind: outro
title: ferritefw.dev
left: Free firmware, source public. The RM-08 build is coming soon; Ferrite Touch at touch.ferritefw.dev.
seconds: 6
