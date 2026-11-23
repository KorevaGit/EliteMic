# EliteMic

Filter for Linux (Mint 20+, Debian 11+) and Windows 10/11 x64 that keeps the headset wearer's
speech and drops noise and nearby voices, for a speech trainer that records the default microphone.
Linux: same approach as NoiseTorch, a LADSPA plugin loaded into PulseAudio/PipeWire through `pactl`.
Windows: an APO (audio processing object, like Equalizer APO) registered on the headset microphone.
Product context: `PRODUCT.md`. UI language: Russian only.

## Layout

- `crates/elitemic-dsp` - RNNoise (`nnnoiseless`) + level gate that learns the near speaker (`gate.rs`);
  `device.rs` adapts any device rate/channel count to the 48 kHz mono filter (Windows).
- `crates/elitemic-host` - shared by everything else:
  - `link.rs` - shared memory `$XDG_RUNTIME_DIR/elitemic.link` between the plugin (inside the sound
    server) and the window/CLI: levels, 10 s history, live params, bypass, "forget the voice",
    and the learned voice level so the next plugin instance can restore it (PipeWire destroys
    the filter whenever nobody records).
  - `virtual_mic.rs` / `pactl.rs` - create/remove the virtual mic. PulseAudio: null sink +
    ladspa sink + loopback + remap source. PipeWire: `module-ladspa-source`.
  - `settings.rs` - `~/.config/elitemic/settings` (`%APPDATA%\EliteMic\settings`).
  - `mic` - platform facade: `virtual_mic` on Linux, `win` on Windows.
  - `win/` - Windows: capture endpoints (MMDevice), APO install into
    `HKLM\...\MMDevices\Audio\Capture\{guid}\FxProperties` with a backup under
    `HKLM\SOFTWARE\EliteMic\Backup`, audio service restart, UAC (`run_elevated`), default
    device (IPolicyConfig), `Recorder` that keeps the filter running for the meter.
    Link file: `%ProgramData%\EliteMic\elitemic.link`, APO log next to it (`apo.log`).
  - `apo_plan.rs` - which FxProperties values are written (testable on any OS).
- `crates/elitemic-apo` - `elitemic_apo.dll`, COM APO (`windows` crate `#[implement]`). CLSID in
  `apo_plan::APO_CLSID`. Default slot LFX (pre-mix), `--mode sfx` as fallback.
- `crates/elitemic-ladspa` - `libelitemic_ladspa.so`, label `elitemic_mono`, 48 kHz mono.
- `crates/elitemic-cli` - `elitemic sources|status|on|off|default|reset|monitor|process`.
- `crates/elitemic-gui` - `elitemic-gui`, egui/eframe (glow). EliteSIP "Graphite" look
  (`theme.rs`: palette from the Windows client's `Palette.*.xaml`), brand mark in `brand.rs`.
  Window auto-fits its height; width 360. Settings card under "Настройки": theme (Авто/Светлая/Тёмная,
  `theme` in settings) and the login switch.
  - `tray.rs` (Linux) - `elitemic-gui --tray`: StatusNotifierItem via `ksni` (pure D-Bus, no GTK, ~7 MB),
    creates the virtual mic at login, menu: open window / filter switch / quit. The window starts it
    with `--tray --no-mic` if it is not running, so closing the window leaves EliteMic in the tray.
  - `instance.rs` (Linux) - one window and one tray per user via abstract unix sockets
    `elitemic-{window,tray}-<uid>`; messages `show`, `quit`.
- `crates/elitemic-host/src/autostart.rs` - login start: `/etc/xdg/autostart/elitemic-autostart.desktop`
  (`elitemic-gui --tray`), switched off per user by a same-named `Hidden=true` file in `~/.config/autostart`.
  Windows: `HKCU\...\Run\EliteMic` (code present, switch hidden until Windows has a tray).
- `packaging/` - .desktop files and icons; `scripts/package-deb.py` builds the .deb without dpkg.
  `packaging/windows/` - NSIS installer script, .ico, version resource.

## Commands

- Tests: `cargo test`
- Offline filter check: `cargo run --release -p elitemic-cli -- process testdata/classroom_n20.wav out/clean.wav && python3 scripts/analyze.py testdata/classroom_n20.wav out/clean.wav`
- Window preview on macOS (no sound server needed): `cargo run -p elitemic-gui -- --demo testdata/classroom_n20.wav`
  Flags: `--light|--dark`, `--tuning`, `--screenshot out.ppm --after SECONDS` (then `ffmpeg -i out.ppm out.png`).
- Icons: `elitemic-gui --icon packaging/icons/elitemic.svg`, `elitemic-gui --icon x.pam 128`.
- Linux build (cross, glibc 2.31): `scripts/build-linux.sh` (one-time setup in its header; needs the `stable`
  toolchain; on a Linux host without pip, fetch the wheels with `docker run python:3.12-slim pip install --target`
  and symlink `cargo-zigbuild` and `ziglang/zig` into `/tmp/elitemic-zig/bin`), then `python3 scripts/package-deb.py` -> `dist/elitemic_<ver>_amd64.deb`.
- End-to-end in Docker (real sound server, installs the .deb, plays the mix into a fake mic):
  `scripts/container-test.sh ubuntu:20.04 pulseaudio`, `scripts/container-test.sh ubuntu:24.04 pipewire`,
  Slow CPU: `DOCKER_ARGS="--cpus=0.35" scripts/container-test.sh ubuntu:20.04 pulseaudio`.
  then `python3 scripts/align.py testdata/classroom_n20.wav out/container-<tag>.wav /tmp/a.wav && python3 scripts/analyze.py testdata/classroom_n20.wav /tmp/a.wav`.
  Window on Xvfb: `scripts/container-gui.sh ubuntu:20.04` -> `out/linux-<tag>.ppm`.
- Windows build (cross, zig + NSIS): `scripts/build-windows.sh` -> `dist/windows-x86_64/` and
  `dist/EliteMic-<ver>-setup.exe`. `python3 scripts/pe-info.py <exe|dll>` lists imports/exports
  (the APO must export only DllGetClassObject/DllCanUnloadNow).
- Windows CLI (run elevated for on/off): `elitemic sources|status|on [--source ID] [--mode lfx|sfx]|off [--unregister]|default|reset|monitor`.
- `scripts/make-test-audio.sh` regenerates `testdata/` (macOS only: `say` + sox).

## Verified (container, synthetic mix)

Ubuntu 20.04 (PulseAudio 13.99), 22.04 (PulseAudio 15.99), 24.04 (PipeWire 1.0.5), Debian 13
(PipeWire 1.4.2): neighbour -75 dB, own voice unchanged, also after recording stops and restarts.
Debian 12 (PipeWire 0.3.65): module loads, audio path not testable in a container (WirePlumber
needs logind). Window runs on Ubuntu 20.04 under Xvfb with llvmpipe. Not yet tested on real
hardware, real headsets or real classroom recordings.

Real hardware: Mint 22.3 (PipeWire 1.0.5), JBL Quantum350 USB headset - filter runs, voice clean.
Slow CPU (container `--cpus=0.35`, PulseAudio 13.99): neighbour -75 dB, 19 of 972 speech frames lost, mostly while
learning the voice in the first 5 s.

Windows: cross-built only, not yet run on a real Windows machine.

## Conventions

- Dependencies: pin versions published at least 7 days ago (`clap`, `eframe` are pinned exactly).
- `pactl` always runs with `LC_ALL=C`; its output is localized otherwise.
- The plugin lives in `/usr/lib/ladspa`; PipeWire 1.6+ rejects plugins under `/tmp`.
- Do not set `panic = "abort"`: the `ladspa` crate catches panics so they do not kill the sound server.
- PulseAudio loopback runs with `latency_msec=30`: with 1 ms the loopback underruns, `module-ladspa-sink`
  re-activates the plugin on every rewind (45 times per 30 s even at full speed, 130+ on a slow CPU)
  and the start of speech is lost.
- A native build on a new distro needs glibc 2.34+; ship only `scripts/build-linux.sh` output.
- Gate (`gate.rs`): a frame opens the gate only at `speaker - margin`; after that the same phrase stays
  open down to 10 dB lower for up to 800 ms past the last loud frame (`KEEP_*`). Real speech spans
  20+ dB; without this, soft syllables after a loud one were cut (first real-headset recording).
  The level is learned at 10 dB/s only for the first 3 s of the speaker's speech, then rises at
  1.5 dB/s: a loud phrase used to raise the threshold and cut the normal voice for many seconds.
  Exception (`RELEARN_*`): 0.7 s of speech more than `margin` above the learned level switches back to
  fast learning - otherwise a neighbour who spoke first stayed learned for good (`out/dyn/neighbour_first.wav`).
  Real recordings `out/raw1.wav`, `out/raw2.wav` (JBL headset, raw mic; raw2 has loud/quiet phrases):
  own speech frames lost 181 -> 7 of 1722 on raw2. Known cost: a neighbour only ~20 dB below a
  speaker who varies their loudness by 16+ dB passes (synthetic `out/dyn/dyn_n20.wav`).
  Sound that passes below the threshold (hold, rest of a phrase) is turned down 6 dB per dB beyond
  the first 2 dB (`SOFT_*`), so a neighbour heard in the pauses between the speaker's words is less
  intelligible to a transcriber. `python3 out/dyn/leak.py v5` measures it (needs
  `out/dyn/<mix>.v5.{wav,csv}` from `elitemic process --trace`).
- ASR check: `scripts/asr-check.py` (Whisper `base` via faster-whisper in the `elitemic-whisper` Docker
  image, usage in its header). Result on synthetic mixes: Whisper never transcribes a neighbour 20+ dB
  quieter, filtered or not; a neighbour as loud as the speaker's quiet phrases is transcribed either way
  (level cannot tell them apart). The filter costs a few own words: first consonant after a pause
  ("Понял" -> "Онил") and quiet phrases - a 10-20 ms look-ahead on the gate is the next thing to try.
- `out/dyn/sim.py` replays `elitemic process --trace` CSVs through gate variants in Python (own speech
  lost % vs neighbour passed %) - try gate changes there first.
- `activate()` must not forget the learned voice (servers re-activate filters on suspend/resume).
- Never `pkill -f elitemic-gui` from a shell whose command line contains that name: it kills the shell.
  Use `pgrep -x elitemic-gui` / the `quit` message.
- Disk on the dev Mac is nearly full: delete `target/debug` and `target/*/release/deps` after builds.
- Windows: zig ignores rustc's .def file, so `crates/elitemic-apo/exports.def` is passed by build.rs.
- Windows: the APO runs inside audiodg.exe; never allocate or log in `APOProcess` (panics are
  caught and switch the filter to pass-through).
- Disk: a clean Windows build needs ~1.3 GB in `target/x86_64-pc-windows-gnu`; build with
  `CARGO_BUILD_JOBS=2` when space is short.
