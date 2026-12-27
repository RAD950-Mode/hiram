# HIRAM-SAT

## Two stock handhelds in orbit

**Mission concept · 26 December 2026 · HIRAM-0 ground demonstrator → HIRAM-1 orbital payload**

Could two ordinary Radtel RT-950 Pros carry a message around the Earth, measure how their own RF circuits change in space, and learn a new experiment after launch? HIRAM-SAT proposes flying the same radios that an amateur can put on a workbench. A ground operator could reproduce a flight experiment with two handhelds, decode the spacecraft with a third, and compare measurements from orbit with measurements from home.

The first mission would be a **hosted low Earth orbit payload**. A host spacecraft supplies power, thermal interfaces, launch inhibits, time, a command and recovery path, and a way to turn either radio off independently. A dedicated CubeSat is a second packaging option once the two complete handhelds, cables, antenna clearances, power and heat have been measured. No particular spacecraft size or launch is assumed.

The minimum success case is deliberately small. Receive a permitted amateur message on Radio A, transfer it to Radio B using Hiram's short FSK link, and deliver it to a different ground station on a later pass. Return enough telemetry to prove which radio did each step. Then upload a small signed experiment, run it once and verify automatic return to the original schedule. **No Raspberry Pi is required for this mission.**

### What stays stock

Use two complete RT-950 Pro radios running a dedicated **HIRAM-SAT** mode (compiled as a flight-trimmed Hiram build with speaker output disabled and the LCD showing a mission-state panel only, with backlight off in orbit to save power and heat). Keep their original RF boards, processors, bootloaders, cases and connectors. Use external mounting cradles, strain-relieved, positively locked flight mating blocks on the stock side accessory/UART pads, antenna ports and approved battery-bay power interfaces. **The wired UART/accessory bridge is the primary inter-radio link** (enabling real-time regenerative SSB/CW and FM voice relay, fast mailbox handoff and host bootloader recovery), while **the onboard FSK link, Voice Parrot and internal flea-power FM bridge remain built in both as orbital experiments and as automatic fault-tolerant fallbacks** if a side contact ever degrades under vibration or thermal cycling. The stock handsets should still work as handhelds after removal from the ground fixture. No PCB cuts, soldered test leads, internal oscillator taps or replacement RF stages are assumed. Never write either radio's factory calibration, MCU option bytes or bootloader.

Battery configuration is a flight integration decision. Start by testing a removable regulated battery eliminator on the stock battery-bay contacts. Confirm that each unit starts unattended after complete power loss, including the mechanical power-switch setting. Keep charging disabled unless the host has qualified the exact pack and charging arrangement. If the host requires substantial radio modifications, revisit the host or packaging before changing the stock-radio premise.

## Architecture

```text
                Ground uplink                     Ground downlink
                     |                                   ^
              VHF antenna                         UHF antenna
                     |                                   |
              VHF preselector                    UHF output filter
                     |                                   |
             +---------------+  wired UART/audio +---------------+
             | RT-950 Pro A  | <== (primary) ==> | RT-950 Pro B  |
             | receive/store | <- FSK / flea-FM ->| store/forward |
             | LCD: Mission  |  (exp / fallback) | LCD: Mission  |
             +---------------+                   +---------------+
                    |    |                              |    |
            power A |    +--- UART / bootloader bus ----+    | power B
                    |                  |                     |
              +--------------------------------------------------+
              | Spacecraft supervisor and protected image storage |
              | Separate power switches, watchdog, TX inhibit     |
              +--------------------------------------------------+
                         |                     |
              Independent ground control   Optional BLE sensor node
                                            or ground-only Pi
```

Each radio contributes two BK4829s, an SI4732, a microcontroller and a GNSS receiver. Four BKs give the mission flexibility, but they share front ends, audio paths and processing time within each radio. The two radios have independent frequency references. The design does not depend on RF phase coherence between them or on the consumer GNSS receivers working at orbital speed.

| Function | Radio A | Radio B | Host spacecraft |
|---|---|---|---|
| Default assignment | Receive and validate uplinks | Schedule and transmit downlinks | Grant time, power, UART mux and RF permissions |
| Local communication | Primary: wired UART/audio bridge. Fallback/exp: FSK bursts & flea-power FM | Acknowledge, relay real-time voice or store-and-forward packets | Log failures, arbitrate UART bus and prevent backfeeding |
| Science | Generate a known stimulus or observe B | Observe A or generate a known stimulus | Timestamp and associate bus/thermal sensor data |
| Updates (Levels 1–3) | Receive signed Level 1/2 jobs via RF; keep listening while B updates | Execute signed jobs, or enter bootloader recovery via supervisor UART | Stage, verify, program and recover one radio at a time |
| Loss of a radio or cable | Fall back to FSK link or single-radio Voice Parrot / receive | Fall back to FSK link, Voice Parrot or approved beacon | Isolate failed unit by opening its power rail |

The default antenna filters are directional in function. A software role swap cannot turn a VHF-only antenna path into a UHF path. Full redundancy requires separately qualified dual-band paths or a suitable external switching network. A partial mission with one surviving radio is a valid outcome.

## A pass from the operator's perspective

1. The ground client predicts a pass, tunes for Doppler and listens for a short public status beacon. The beacon carries spacecraft ID, time quality, sequence number, operating mode, queue space and the next receive window.
2. A ground operator sends a short addressed amateur message. A checks framing, destination, size, expiry and duplicate ID. It stores the message only if the queue has room.
3. During a reserved internal slot, A wakes B and sends the message in fragments. B verifies the reassembled record and acknowledges durable storage. A keeps its copy until it receives that acknowledgment. A reset or a lost acknowledgment must not cause duplicate deliveries.
4. On the next permitted downlink window, B broadcasts the message ID, origin, destination and payload. A compatible receiver logs the message. The satellite reports delivery attempts separately from confirmed reception.
5. Between passes, both radios sleep or run a short scheduled experiment. The host can cancel any window for power, temperature, attitude or command-priority reasons.

For HIRAM-0, replay one simulated California pass and a later Japan pass with no network connection between the two ground clients. Interrupt power to B halfway through transfer. Success means the second client recovers the exact original message once, even after retransmission. Use synthetic public test messages until the service and operating rules are settled.

## The onboard FSK link

The [existing companion protocol](crates/ferrite-core/src/sat/companion.rs) and [satellite radio task](firmware/src/tasks/radio/sat_hiram.rs) already implement 32-byte, 2,400 bit/s hardware FSK frames for a terrestrial master and follower. A frame alone takes 107 ms. The existing design budgets roughly 145 ms including overhead and receiver interruption. The follower listens while unkeyed. This is a useful starting point for a scheduled link between the two spacecraft radios.

**Flight work needed.** Introduce a distinct protocol version with source and destination IDs, boot epoch, sequence, message ID, fragment index and count, type, length and error detection. Define heartbeat, offer, fragment, acknowledgment bitmap, queue reconciliation and experiment-result records. Take turns in host-timed slots with a guard interval measured on hardware. Bound retries and expire stale requests. A missing heartbeat never authorizes a transmitter. Keep the public mailbox and privileged flight commands on separate parsers. A callsign, UID hash or CRC cannot authenticate a command.

The current terrestrial synchronization channel is **433.920 MHz**. Do not inherit this as a flight channel. Disabling the external PA still leaves the BK driver and measurable RF coupling. Test the complete enclosed assembly, antennas attached, for emissions and interference. Agree with the host and spectrum coordinator on containment and any radiated operation. With the wired UART bridge serving as the primary high-rate inter-radio bus, the onboard FSK link acts both as a **demonstrable wire-free orbital experiment** and as an **automatic fallback** if a side contact degrades.

A strong external filter may attenuate antenna-port coupling, so HIRAM-0A/0B must still verify whether direct case-to-case / PCB-to-PCB near-field leakage inside the cradle closes the FSK link cleanly with the final filters, enclosure, thermal straps and board spacing installed. Test both directions with the other receiver scanning, sleeping, rebooting and busy. Schedule local bursts outside downlink and weak-signal reception. A live 6 ksample/s, 8-bit audio stream needs 48 kbit/s before framing, twenty times the raw companion FSK rate — which is why real-time SSB/CW and FM voice relay runs over the **wired UART bridge** (115.2–230.4 kbit/s), while compressed store-and-forward voice (700–1,200 bit/s) or Voice Parrot can still operate without the wire.

## RF design and the first experiments

Start with separate VHF and UHF antennas on the two stock SMA ports. Compare physical separation, orthogonal orientation and cable routing on the actual chassis. Characterize both deployed and stowed configurations. Do not transmit into an unverified antenna state.

| External component | Purpose | Measurement that decides |
|---|---|---|
| VHF low-pass filter on A (preferred over narrow band-pass if HF RX is enabled) | Reduce UHF energy entering Radio A while passing 3–30 MHz HF to the SI4732 | Change in weak-signal VHF packet sensitivity with B transmitting, plus HF noise-floor survival |
| UHF band-pass filter or high-pass filter on B | Reject VHF pickup and constrain the selected operating band | Insertion loss, rejection at the other channel and receiver overload |
| Low-pass or band-pass filtering at each transmitting port | Suppress harmonics before antenna coupling | Conducted spectrum and radiated emissions across allowed powers |
| Optional sampled path with directional coupler, isolation and attenuation | Compare final PA output against internal leakage | Worst-case receiver input level, linearity and agreement with an external reference |

For a VHF transmitter near 145 MHz, its third harmonic can land near a 435 MHz receiver. A UHF receive filter cannot remove an interferer already inside its passband. Favor source filtering, channel planning and time separation. Begin with alternating receive and transmit. Enable simultaneous operation only after a wanted weak signal survives at the intended error rate. A quiet RSSI indication alone is insufficient.

**Illustrative downlink.** At 435 MHz and 1,000 km, free-space loss is approximately 145.2 dB. A 250 mW transmitter would deliver about −121.2 dBm between ideal unity-gain antennas before other losses. This is a sizing example, not a measured power setting. Close the budget at the worst intended range using measured radio output, cable and filter loss, tumbling antenna patterns, polarization, Doppler tracking, ground antenna gain, noise and packet sensitivity. Start with ground-side Doppler correction. Use host time and orbit data until onboard GNSS has been demonstrated under orbital conditions.

### Payload modes in priority order

1. **Public health beacon and store-and-forward.** Start with short, openly documented packets. Evaluate [RAD950](docs/rad950-spec.md) against a simpler beacon under changing Doppler. Publish test vectors, a decoder and a pass schedule.
2. **An RF laboratory in orbit.** Repeat a small fixed-gain coupling sweep, a REG_40 deviation measurement and selected Lab diagnostics. Reverse the roles on a later orbit. Compare the same units before launch, in sunlight and in eclipse with a ground pair. Report raw counts, gain settings, temperature, supply rail and firmware hash. A difference between two radios measures relative change. An external reference is needed to attribute drift to one unit.
3. **Cross-radio calibration.** Compare the spare BK's internal fundamental and harmonic measurements with a protected sample of the other radio's final output. Ground-validate before allowing any correction. Test experimental coefficients in RAM, log them and revert on timeout. Preserve factory data.
4. **Real-time regenerative SSB, CW and FM voice relay (wired UART primary) + wire-free voice fallbacks.**
   - **Wired UART voice bridge (primary):** Radio A dedicates both BKs to AM/SSB/CW reception (internal BFO) or FM reception and streams digitized audio frames over the wired UART link (`115.2–230.4 kbit/s`) to Radio B, which synthesizes real-time Polar SSB, CW or FM downlink (`REG_40` phase + `DAC2` envelope + optional coherent blanking). Qualify latency, gain, RF isolation, spectral purity and lost-link behavior in HIRAM-0B.
   - **Voice Parrot (simplex fallback & experiment):** Record a 5–10 second uplink FM/SSB voice clip to SPI flash and replay it immediately on the downlink — works with zero inter-radio wiring and even if only one radio survives.
   - **Internal flea-power FM audio bridge (wireless fallback & experiment):** Radio A receives uplink FM on `BK0`, bridges audio to `BK1` transmitting flea-power FM (PA off) inside the cradle; Radio B receives that internal FM on `BK0` and retransmits UHF FM downlink on `BK1` — a zero-wire full-duplex FM repeater experiment.
   - **Compressed store-and-forward voice over FSK (experiment):** Low-bitrate speech coding (~700–1,200 bit/s) carried across the 2,400 bit/s FSK link when wired UART is intentionally disabled for testing.
5. **Topside HF & ionospheric iris science (SI4732 RX + optional 10m Mode A TX).** Because LEO (~450–550 km) sits above the F2 ionospheric peak (~250–350 km), Radio A's SI4732 (150 kHz–30 MHz) can step across HF around the orbit to map the local vertical cutoff frequency ($f_oF_2$) — observing terrestrial silence and Milky Way galactic noise below $f_oF_2$, sudden band openings across the day/night terminator, and continental breakthrough on 20m/15m/10m. Hiram's onboard FT8 and WSPR decoders can log which ground Maidenhead grids punch through the ionospheric iris at known elevation angles (a high-value open dataset for HamSCI and amateur propagation researchers). Because HF background noise far exceeds receiver thermal noise, HF receive works well even on an electrically short VHF whip provided Radio A uses a VHF low-pass filter (passing HF) rather than a narrow VHF band-pass filter. Optional 10-meter transmit (classic Mode A, 29.400–29.510 MHz satellite sub-band) is feasible electrically on the RT-950 Pro, but requires a host-approved deployable 10m antenna element (~2.5 m quarter-wave) and separate coordination.
6. **Guest experiments.** Compare coding, modulation or timing using approved waveform families and bounded observation windows. An example is to repeat a modulation sweep at two temperatures, or an HF iris sweep across an eclipse boundary, and upload only the changed frequency list. This is the principal reason to make the payload programmable after launch.

## Sensors without a Raspberry Pi

The preferred configuration uses the host's existing electrical and thermal telemetry plus small BLE sensor nodes. Keep safety-critical measurements wired to the host. A missing BLE temperature packet must never be interpreted as permission to transmit.

The radio currently exposes its Bluetooth module as a [serial port](firmware/src/hal/uart.rs) to the [Ferrite Link protocol](crates/ferrite-app/src/link.rs). The [existing BLE bridge](tools/hiram_ble_bridge.py) puts the client on an external computer. There is no demonstrated generic BLE central on the handheld that can scan arbitrary commercial sensors.

| Option | How a reading reaches Hiram | What has to be proven |
|---|---|---|
| **Direct, Pi-free** | A programmable sensor node acts as a BLE central, connects to the stock radio's existing service and submits a small sensor record to a new, restricted Link command. Start with a single multifunction node. | Verify service discovery, pairing, unattended reconnect after power loss, access control and RF silence during launch inhibit. Confirm that a sensor credential cannot operate PTT or change settings. |
| **Host-telemetry only, Pi-free** | The host spacecraft records bus voltage, current and carrier-plate temperature on its own telemetry downlink; no sensor interface connects to the radios at all. | Correlate host timestamps with payload downlink telemetry on the ground. Simplest possible mechanical and RF baseline. |
| **Optional Raspberry Pi Zero 2 W (ground / host-side only)** | Useful on the ground (`HIRAM-0`) to collect heterogeneous sensors and log bench runs, or as a host-side BLE collector if the host has no BLE. Never wired to the radio's pogo pins in flight. | Confirm full flight operation with the Pi physically absent. |

The [Zero 2 W includes BLE](https://www.raspberrypi.com/products/raspberry-pi-zero-2-w/). Leave Wi-Fi disabled unless separately needed and approved. Duty-cycle BLE collection and measure interference with the weakest receive modes. Any radiating sensor or hub belongs in the spacecraft RF assessment. A removable Pi is useful on the ground even if it never flies.

**First sensor & imaging set (Seeed XIAO ESP32-S3 Sense BLE Central hub).** A single ~3 g `Seeed XIAO ESP32-S3 Sense` mounted in the spine's nadir bay acts as a BLE Central (zero wires to the radios' pogo pins) and streams restricted `0x3E kind=10` sensor records and `kind=11` Earth-horizon camera thumbnails (`OV2640` 160×120 JPEG, auto-skipping dark eclipse frames for SSTV/FSK downlink) — see [tools/hiramsat_sensor_hub/hiramsat_sensor_hub.ino](tools/hiramsat_sensor_hub/hiramsat_sensor_hub.ino). Sensors include `2× TMP117` contact probes (PA heat paths + carrier plate, feeding the `>60°C` TX thermal cutoff), `2× VEML7700` opposing sun/eclipse light sensors, `INA3221` 3-channel bus voltage/current monitor, `LSM6DS3` 6-axis IMU tumble sensor, `MMC5603` 3-axis magnetometer (away from PA traces), and optional `BG51` radiation pulse counter. A hardware `LAUNCH_INHIBIT_PIN` silences BLE and camera during launch. Track resets separately from radiation measurements.

A record should carry a node ID, sequence, sample time, clock uncertainty, quantity, scaled integer value, units, sensor status and age. For example, six 16-byte records per minute produce about 135 KiB/day before headers. Keep detailed logs in a host-managed circular store. Downlink per-orbit minimum, mean, maximum and sample count first, followed by selected raw intervals. Expose dropped and stale counts. Correlate these records with oscillator drift, board identity, TX duty and the Lab configuration.

## Sending experiments and firmware from Earth

**The spacecraft should remain useful even if it never receives a full image.** Give operators three levels of change, prioritizing Levels 1 and 2 over RF/FSK while retaining Level 3 through the wired supervisor UART when mechanical qualification of the side mating block permits. Each uses authenticated ground control with explicit target, version, expiration and a recorded result. A public mailbox message, an FSK peer ID or a BLE sensor record has no authority to install code.

| Level | Upload | Activation and recovery |
|---|---|---|
| 1. Parameters | Pass schedule, permitted mode selection (wired vs. FSK/wireless fallback), measurement cadence, thresholds within prequalified bounds | Verify cryptographic signature before activation, retain flight defaults, expire temporary changes automatically. |
| 2. Experiment programs | Short signed sequences of preinstalled operations such as sample, sweep, compare, aggregate and report | Validate signature, every instruction and the total resource budget before scheduling. Cancel on deadline, watchdog or power cycle. |
| 3. Firmware (optional, wired supervisor UART) | Complete signed application for one radio and hardware revision | Stage on supervisor, verify signature, isolate UART lines to prevent backfeeding, program through the stock bootloader, trial boot and restore last known-good image if required. If side-connector bootloader recovery is not qualified, freeze executable firmware and retain Levels 1 and 2. |

### Flight build flash headroom & mission UI

The terrestrial Hiram build currently uses ~946 of 948 KiB mainly because of interactive terrestrial menus, fonts, splash art and 15 terrestrial modes. Compiling a flight-trimmed `hiram-sat` build — keeping the **HIRAM-SAT mission-state LCD panel** (speaker muted, backlight controllable), FSK v2, Hiram Lab, RAD950 and cryptographic command verification while omitting terrestrial-only modes — frees hundreds of kilobytes of flash for store-and-forward queues and the bounded experiment interpreter. On the ground, the same `HIRAM-SAT` mode runs on any stock handheld so amateurs can watch the live mission-state panel on their workbench.

### The first upload should be a tiny program

For example, a ground team investigating temperature drift could upload the following signed experiment over the RF uplink. This is illustrative syntax for a proposed interpreter.

```text
experiment 17
target A
expires after 2 orbits
when power_and_temp_ok
    sample case_temp_A
    run MODSCOPE approved_profile_03
    record gain, amplitude_1f, amplitude_3f, missed_ticks
    queue summary
end
```

Each profile fixes permitted frequencies, routing, power, maximum run time and required peer state. Restrict the instruction set to bounded operations with no arbitrary memory access, register writes, native execution, recursion or unbounded loops. Validate time, energy, flash wear, RF duty and output size. A stuck experiment times out and reverts cleanly on the next watchdog or host power cycle. Start with a fixed table of jobs if an interpreter is unnecessary. The same program runs on the ground pair before approval.

**Transfer budget.** At an illustrative net 1,200 bit/s of useful ground-link throughput, a 4 KiB signed experiment recipe takes about 27 seconds — easily fitting inside a single pass with zero risk to flight firmware integrity. Ground-only firmware updates before launch continue to use the stock pogo-pin cable ([tools/flash.py](tools/flash.py)), signed package checks ([tools/ffw.py](tools/ffw.py)) and [flash layout protections](crates/ferrite-core/src/layout.rs).

## Spacecraft operations and qualification

The independent supervisor may be part of the host bus. It must remain able to receive a ground cease command, remove power from both radios and inhibit restart even if both applications hang. Include sensor transmitters and the optional hub in the silence plan. Make inhibit persistent across brownouts. Separate command credentials from public telemetry and sensor identities. Authenticate privileged commands with maintained libraries, protect against replay through resets, rehearse key replacement and keep an auditable ground record.

| State | Permitted behavior | Exit condition |
|---|---|---|
| Launch / inhibited | Payload transmitters physically disabled, including autonomous Bluetooth startup | Host confirms deployment, required delays, antenna state and explicit permission |
| Commissioning | Power one radio at a time, inspect current, temperature and unintended emissions, then allow a brief beacon | Ground confirms health and reception |
| Nominal | Time-limited receive, transfer, beacon and experiment windows | Energy, thermal or command limits preempt any job |
| Degraded | Isolate the affected unit, retain only validated functions of the surviving path | Ground authorizes recovery or return to service |
| Experiment trial | Signed Level 1/2 parameter or experiment script active with bounded timeout | Complete run, accept summary, or revert to frozen flight defaults on expiry/power cycle |
| Safe / end of mission | All payload RF silent, retries disabled, host remains in control | Explicit authorized recovery if still in service |

Measure sleep, cold boot, receive, FSK burst, beacon and continuous TX current at the spacecraft supply (with speaker muted and LCD backlight off vs. on). Compute energy per orbit as the sum of input watts times hours in each state, including conversion losses and optional sensors. Check peak bus sag separately. Set duty limits using hot-case measurements and the minimum eclipse energy reserve. Provide a conductive heat path from each case to the host plate. Check battery-eliminator contact retention, antenna cable torque, vibration, thermal vacuum, radiation upset recovery and early-boot BLE silence in the integrated assembly.

### Ground campaign and decisions

| Stage | Demonstration | Evidence required before proceeding |
|---|---|---|
| HIRAM-0A | Two stock units on a bench, no Pi, wired UART bridge + FSK fallback, conducted or shielded RF setup | Cold-start logs into HIRAM-SAT mode (speaker off, mission-state LCD), zero UART backfeeding across power cuts, real-time wired UART SSB/CW/FM voice relay, FSK fallback packet loss/latency and Voice Parrot end-to-end delivery |
| HIRAM-0B | Flight-like cradles, strain-relieved side mating blocks, external VHF/UHF filters, antennas and optional BLE sensors | Real-time voice isolation & spectral purity, FSK & flea-power internal FM link margins with final filters installed, sensor reconnection across resets, Doppler replay, receiver sensitivity with each neighboring source on and off |
| HIRAM-0C | Signed Level 1/2 jobs, wired-link fault injection and (if enabled) Level 3 recovery | Reject invalid, replayed and over-budget jobs. Open the wired UART link mid-pass and confirm automatic fallback to FSK / Voice Parrot. Interrupt power mid-transfer and verify clean cold-boot recovery and protected regions unchanged. |
| HIRAM-0D | Proposed 30-day unattended ground run | Survive missed passes, stale clocks, stuck BLE nodes, loss of either radio, storage exhaustion and repeated power cycles. Demonstrate independent RF shutdown via power rail in every state. |
| HIRAM-1 | Hosted payload acceptance and commissioning | Host-approved mechanical, environmental, RF, power, safety, command and mission-disposal reviews. Release modes incrementally using measured margins. |

Preserve firmware hashes, configuration, test scripts, gain settings, timing errors, sensor calibration and raw RF captures with every qualification result. Keep a matching ground pair through the mission. Publish an accessible ground-station guide, receiver reference files and telemetry schema. Keep private keys, unit backups and privileged command tooling out of the public dataset.

### Coordination and partners

Engage a host spacecraft team, an amateur satellite organization and the [IARU satellite coordination team](https://www.iaru.org/reference/satellites/) before committing to a channel plan or filters. Resolve the responsible administration, licensing, mission eligibility, permitted traffic, station identification, command stations, international filings, launch approvals, debris mitigation and disposal with the host. Coordination alone does not authorize operation.

For a U.S. amateur-satellite mission, [47 CFR §97.207](https://www.law.cornell.edu/cfr/text/47/97.207) covers space-station transmissions, cessation by telecommand, notifications and orbital debris. [§97.211](https://www.law.cornell.edu/cfr/text/47/97.211) addresses designated telecommand stations. The existing 433.920 MHz companion setting lies outside the 435–438 MHz space-station segment in §97.207. Review onboard BLE emissions separately. No frequency in this document is a flight assignment.

**First decision for HIRAM-0.** Can two complete stock radios in the intended enclosure exchange a message reliably through the local FSK path while the spacecraft can independently silence, cold-start and recover each one? Demonstrating that with the Pi absent establishes the foundation for every later mode.
