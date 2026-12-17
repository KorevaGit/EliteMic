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
- `crates/elitemic-host/src/calls.rs` - "a call is on" signal `%ProgramData%\EliteMic\calls` (16 bytes: `EMCL`,
  version 1, u64 deadline in Unix ms). Win EliteSIP (`EliteMicCallSignal.cs`) extends it to now+3 s every second
  while a line holds the microphone; the APO passes audio through until the deadline. Streams opened in
  communications or RAW processing mode are passed through too (`Initialize` reads `APOInitSystemEffects2`).
- `crates/elitemic-apo` - `elitemic_apo.dll`, COM APO (`windows` crate `#[implement]`). CLSID in
  `apo_plan::APO_CLSID`. Default slot LFX (pre-mix), `--mode sfx` as fallback.
- `crates/elitemic-ladspa` - `libelitemic_ladspa.so`, label `elitemic_mono`, 48 kHz mono.
- `crates/elitemic-cli` - `elitemic sources|status|on|off|default|reset|monitor|process`.
- `crates/elitemic-gui` - `elitemic-gui`, egui/eframe (glow). EliteSIP "Graphite" look
  (`theme.rs`: palette from the Windows client's `Palette.*.xaml`), brand mark in `brand.rs`.
  Window auto-fits its height; width 360. Settings card under "Настройки": theme (Авто/Светлая/Тёмная,
  `theme` in settings) and the login switch.
  - `tray.rs` (Linux) - `elitemic-gui --tray`: creates the virtual mic at login, icon = the mark
    without a tile, green (#00FF00) working / red (#FF0000) off, like the EliteSIP tray. The window
    starts it with `--tray --no-mic`, so closing the window leaves EliteMic in the tray.
  - `sni.rs` - icon transport ported from Linux EliteSIP (`Shell/StatusNotifierIcon*.cs`): XApp
    `org.x.StatusIcon` on Cinnamon (icon = PNG file), StatusNotifierItem elsewhere, via `zbus` 5
    (blocking API; zbus 6 has none, `cargo audit` flags zbus 5 parts as unmaintained, no vulnerability).
    No DBusMenu: right click -> `elitemic-gui --menu X Y` (`menu.rs`), a borderless egui popup in the
    window's theme, closes on focus loss / Escape / second right click.
  - `instance.rs` (Linux) - one window, tray and menu per user via abstract unix sockets
    `elitemic-{window,tray,menu}-<uid>`; messages `show`, `quit`, `close`; only the same uid or root
    (SO_PEERCRED) is listened to.
  - Window caption is drawn by the app (`app.rs::caption`, like EliteSIP `Theme/DrawnCaption.cs`):
    crown, name, minimize, close (red on hover). `ELITEMIC_SYSTEM_FRAME=1` gives the WM frame back.
- `crates/elitemic-updater` - `/usr/lib/elitemic/elitemic-updater`, port of EliteRec's updater: signed
  manifest (Ed25519 envelope, same format as EliteSIP/EliteRec, own key) at
  `releases/elitemic/linux/current.json`, package only from the same host and directory, sha256 and
  size from the manifest, installs via `systemd-run ... apt-get`, then checks dpkg's version, closes and
  restarts the tray of every user. systemd units in `packaging/systemd` (timer 4 h, `.path` on
  `/var/lib/elitemic/updates/update-requested`), status line in `/var/lib/elitemic/updates/status`.
  Channel settings `/usr/lib/elitemic/provisioning.json` (0600; Basic pair shared with EliteSIP/EliteRec)
  are added by `package-deb.py --provisioning`; without them the timer stays off.
  Also the release tool: `keygen|public|hash|sign|verify`. Server side: branch `elitemic/releases`
  of `elitesip_update` (GitLab), must be merged and deployed before the first publish.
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
- Updates end to end: `scripts/update-e2e.sh ubuntu:20.04` (test CA + channel in the container:
  nothing there, foreign signature, tampered package, good release, again).
- Release: `scripts/release.sh --version X.Y.Z` then `scripts/publish.sh --version X.Y.Z`
  (keys in `~/.config/EliteMic-release`, publish credentials in `~/.config/EliteSIP-release/publish.local.json`).
- Toolchain: `rust-toolchain.toml` pins stable; `cargo clippy --workspace --all-targets` is clean on
  Linux and `--target x86_64-pc-windows-gnu`.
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
- Drive E: drops out under heavy writes; the working copy is `C:\projects\EliteMic`.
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

Windows (real PC, JBL Quantum350 + HD Audio mic): APO loads in audiodg and filters; installer, tasks, tray
and an updater tick against the live channel work. Not yet tested: Dell with Waves, weak CPUs.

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
  ("Понял" -> "Онил") and quiet phrases. Fixed by the gate's 20 ms look-ahead (`LOOKAHEAD` in
  `elitemic-dsp`): own words 132 -> 141 of 216 (unfiltered 137), neighbour words 36 -> 34 of 207
  (`out/asr-base-v7.txt`). Costs 20 ms latency (filter total ~30 ms).
- `out/dyn/sim.py` replays `elitemic process --trace` CSVs through gate variants in Python (own speech
  lost % vs neighbour passed %) - try gate changes there first.
- `activate()` must not forget the learned voice (servers re-activate filters on suspend/resume).
- Never `pkill -f elitemic-gui` from a shell whose command line contains that name: it kills the shell.
  Use `pgrep -x elitemic-gui` / the `quit` message.
- Licence like EliteSIP: public repository, proprietary (`packaging/debian/copyright`), no LICENSE file.
- Disk on the dev Mac is nearly full: delete `target/debug` and `target/*/release/deps` after builds.
- Windows: zig ignores rustc's .def file, so `crates/elitemic-apo/exports.def` is passed by build.rs.
- Windows, coexisting with EliteSIP and vendor effects (Dell Waves MaxxAudio crashed audiodg on EliteSIP seats):
  a microphone whose touched FX slots hold a non-Microsoft APO (`apo_plan::foreign_effects`; only `WMALFXGFXDSP.dll`/
  `MsApoFxProxy.dll` in System32 count as Windows' own, e.g. Realtek on a 3.5 mm headset) keeps those effects: EliteMic is
  chained after them (`apo_plan::chain_ops`: last in the EFX composite `,15`, Windows 11 only; legacy drivers: the free
  LFX/GFX slot). Waves MaxxAudio is still refused (`win::plan`); `win::blocker` gives the reason to the window,
  refuses to restart Windows audio while another process records (`recording_processes`, e.g. a call), and the
  default-device switch leaves the communications role alone (EliteSIP's).
- Windows APO is created aggregated by audiodg (outer IUnknown in CreateInstance, like Equalizer APO);
  `crates/elitemic-apo/src/aggregate.rs` wraps the `#[implement]` object. Refusing aggregation or a format
  makes every app report the microphone as busy, so unprocessable formats are passed through, not refused.
  `cargo run -p elitemic-apo --example harness` drives create/Initialize/formats/Lock/Process in-process.
- Windows without admin rights: the installer runs `elitemic on --all --default` (filter on every microphone
  without vendor effects, idempotent, restarts audio only on change and when nobody records, otherwise
  `HKLM\SOFTWARE\EliteMic\PendingRestart`) and creates the SYSTEM task `EliteMic\Attach` (`on --all` at
  logon and every 5 min, runnable by users). The window switches headsets by changing the default
  microphone; an unfiltered one starts the task (`win::request_attach`).
- A DLL loaded in audiodg cannot be overwritten but can be renamed: `mv target/release/elitemic_apo.dll
  target/release/elitemic_apo.old.dll`, rebuild, then `elitemic on --all` (elevated) loads the new one.
- Windows native build on this PC: rustup `stable-x86_64-pc-windows-gnu` + WinLibs MinGW (dlltool) on PATH;
  `cargo test --workspace --exclude elitemic-ladspa` (the updater builds on Windows too). Work from `C:\projects`:
  the E: drive dropped out under build load twice (and zeroed a git ref).
- Windows release: `python scripts/release-windows.py --version X.Y.Z --notes "..."` (`--dry-run`, `--verify-only`):
  builds, NSIS installer with the line's provisioning.json, signs `releases/elitemic/windows/current.json`
  with the EliteMic Windows key, PUTs installer then manifest, checks what the channel serves. Keys and
  provisioning in `%APPDATA%\EliteMic-release\windows` (copy in `E:\projects\Keys\EliteMic-windows-release`),
  server credentials in `%APPDATA%\EliteSIP-release\publish.local.json`. Server: `elitesip_update` serves
  `releases/elitemic/windows/` since `f421047`.
- Windows updater: SYSTEM task `EliteMic\Update` (startup, every 4 h, users may start it: the window's
  "Проверить обновления", the tray a minute after login) runs `elitemic-updater.exe`: signed manifest,
  installer into `%ProgramData%\EliteMicUpdater` (SYSTEM/admins only), skipped while somebody records,
  then `setup.exe /S`. The installer renames running files (`*.old`) instead of closing them and runs
  `elitemic on --all --reload`. Tray: `tray_win.rs` (Shell_NotifyIcon), `HKLM\...\Run` `--tray`.
- Windows, "is the filter really loaded": the registry only says where it is written. `on --all` (installer, Attach
  task) records each filtered microphone for a moment (`devices::probe`, activation counter in the link file); one
  that did not get the filter is moved LFX -> SFX once, Windows audio restarts, it is probed again, and back to LFX
  if neither loads (`win/verify.rs`). Verdict per endpoint and version in `HKLM\SOFTWARE\EliteMic\Endpoints\{guid}`,
  so the five-minute task does not restart audio again; `Status::not_loaded` -> window says "Фильтр не загружен".
  Checked on Windows 10 22H2 (HD Audio): LFX and SFX both load. Windows 11: not yet seen on a real machine.
- Windows effects that are Microsoft's own are recognized by System32 + CompanyName of the DLL (`is_windows_own`),
  not only the two classic names; "audio enhancements: off" on a filtered microphone is switched back on by `on --all`.
- Windows diagnostics: `elitemic diagnose [--print]` and "Собрать журналы" in the settings window write
  `EliteMic-журнал-<date>.txt` to the desktop (`win/diagnose.rs`): Windows build, every microphone's FxProperties
  with the effects' DLLs, probe verdicts, tasks, video driver, OpenGL renderer, `apo.log`, `%APPDATA%\EliteMic\gui.log`.
- Windows window: settings open in their own window (immediate viewport, `App::settings_window`; Linux keeps them
  inline); `shell_win.rs` keeps windows above the taskbar, themes the title bar, places the tray menu in physical
  pixels on the pointer's monitor. A window that cannot start shows a message box and writes gui.log.
- Windows tray menu (`tray_menu_win.rs`): drawn in the tray process like EliteSIP's WPF ContextMenu (`Shell/TrayMenu.xaml`,
  `PanelProfileMenuStyle`): layered popup, GDI+ into a premultiplied bitmap, 12 px radius, gradient, top edge, shadow,
  38 px rows. No `--menu` process on Windows (it flashed, jumped and lost its shape). The process is per-monitor DPI
  aware (`shell_win::per_monitor_dpi`, first thing in `main`): without it the tray got the pointer divided by the scale
  and the menu opened mid-screen at 125 %. Title bars follow EliteSIP's `Theme/SystemCaption.cs` (`system_caption`).
- Shell heredocs on this PC collapse doubled backslashes and cut commands near 8 KB: edit Rust with backslashes through the editor.
- Windows: the APO runs inside audiodg.exe; never allocate or log in `APOProcess` (panics are
  caught and switch the filter to pass-through).
- Disk: a clean Windows build needs ~1.3 GB in `target/x86_64-pc-windows-gnu`; build with
  `CARGO_BUILD_JOBS=2` when space is short.
