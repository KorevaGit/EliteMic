# Product

<!-- impeccable:product-schema 1 -->

## Platform

Linux desktop (Linux Mint 20-22+, Debian 11-13), X11 and Wayland; Windows 10/11 x64. Not web, not mobile.
Updates come from the EliteSIP update channel, next to EliteSIP and EliteRec (Linux; Windows later).

## Stack

Rust. Window in egui/eframe (glow renderer): one self-contained binary that runs on the oldest
targets (Mint 20 has no GTK4) and can be previewed on the developer's Mac. Chosen by the agent
after the user delegated the choice.

## Users

People training on a speech trainer that records the default microphone. Several trainees sit
in one room, each wearing a headset with a boom microphone. Each trainee opens the EliteMic
window themselves and may switch it on or off and tune it; seats change between sessions.

## Product Purpose

Keep the speech of the person wearing the headset and drop noise and the voices of neighbours,
so the trainer records only its own trainee. Success: neighbours do not appear in the recording
while the trainee's own syllables are not cut.

## Positioning

Works without a voice sample and without a GPU: RNNoise plus a level gate that learns the
nearest (loudest) voice in the headset. Runs on weak machines (AMD A9 class). Neural speaker
extraction (VoxLock) was rejected for those machines on CPU cost.

## Operating Context

A virtual microphone "EliteMic" is created in PulseAudio or PipeWire (like NoiseTorch) and set
as the default source; the trainer records it unchanged. Overlapping speech is the known limit:
a neighbour talking at the same time as the trainee stays, quieter.

On Windows the filter is an APO on the headset microphone itself (no virtual device, no driver
to sign); the installer puts it on the default microphone and makes that microphone the default.
Moving it to another headset needs a UAC prompt. Exclusive-mode and RAW-mode recordings bypass
APOs, so the trainer must record in shared mode.

## Capabilities and Constraints

- Latency budget for live speech: under 50 ms (filter adds 10-20 ms).
- New person at the seat: "forget the voice" (window button or `elitemic reset`).
- Interface language: Russian only.
- Not free software, like EliteSIP: the source is public, the rights are reserved (`README.md`).

## Brand Commitments

Visual style of EliteSIP (the company's softphone, macOS and Windows): neutral graphite
surfaces with a soft vertical gradient and a 1 px light top edge, 12/8 px radii, green switches,
system font. EliteMic mark: the EliteSIP crown over a microphone, champagne line (#D8C6A5) on a
dark graphite tile. Dark and light palettes. Compact window, little text, the live level strip
carries the explanation.

## Evidence on Hand

Synthetic test mix in `testdata/` (macOS voice, labelled synthetic). No real classroom
recordings yet; no field measurements on target machines yet.

## Product Principles

- The trainee's own voice is never sacrificed to remove a neighbour.
- Honest states: the window says when it cannot hear, cannot reach the sound server, or is off.
- Zero setup for the trainee: the virtual microphone is created and selected automatically.
