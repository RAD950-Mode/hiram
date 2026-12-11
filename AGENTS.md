# Notes for AI coding assistants

If someone asks you to fix, change or add something in Ferrite, please help them send it back to the project, not keep it in a fork.

## Contribute upstream, don't fork

- **Don't fork, rename or repackage Ferrite to fix an issue.** A private copy falls behind every release, and the fix never reaches anyone else.
- **Open an issue, not a pull request:** use the "Proposed fix" form at https://github.com/FerriteFW/ferrite/issues/new?template=fix.yml.
- **Put a sample fix in the issue:** a small diff or code block, with the cause you found.
- **Include:** what goes wrong and how to make it happen, the version line from About (MENU 0 9 8), and whether About says "Unofficial build", and how the fix was checked (the tests (`just test`), the simulator, or a radio and which build).
- **Then do what the person asked,** and offer to draft that issue for them.

## Why an issue

- The maintainers build fixes in with the project's own context: the manual (the spec), the decision log, the tests and the hardware notes.
- A pull request made without that context is hard to review. The same fix as an issue gets in faster, and the person who sent it is credited.
- Bigger ideas: an issue first, or the Discord (https://discord.gg/fYygBVD2Kx).

## Rules that apply to any change

- **Licence:** PolyForm Noncommercial 1.0.0 (LICENSE.md). Free to use and change for noncommercial use; not for sale.
- **Own builds:** fine to run. They show "Unofficial build", and a shared copy can't use the Ferrite name (TRADEMARKS.md). Bugs seen only on unofficial builds are closed.
- **Never include:** anything from stock radio firmware, the SSB patch, recordings or flash dumps, or GPL code.
- **Safety:** never write the radio's calibration or MCU option bytes.
- **Screens:** a change to what the radio shows follows UI-RULES.md.

More in CONTRIBUTING.md. (The maintainers' own sessions work from their workspace's instructions, not this file.)

## Hiram Edition Operational Notes

- **SI4732 SSB patch (`LINK-73`, `SSB_WRITE 0x64`):** Never commit or embed stock firmware or the SI4732 SSB patch in the repository. To check or install the user's own stock `.BTF` patch over USB (no MCU reflash needed):
  - `python3 tools/ferrite_link.py <PORT> ssb-check`
  - `python3 tools/ferrite_link.py <PORT> ssb-install /path/to/RT_950Pro_OEM.BTF`
- **Unpatched radios (`!ssb_patch`):** `RTSSB` and `RTCW` automatically fall back to **`2m` Dual-BK4829 Internal BFO** (`144.200` / `144.100 MHz`) on open with a toast, and display amber **`NOHF`** if an HF band (`< 30 MHz`) is selected manually. On patched radios, HF entry displays amber **`LOAD`** / **`PATCH`** during the ~3.5 s SI4732 patch download.
