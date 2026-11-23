#!/bin/bash
# Runs inside the test container as an unprivileged user; see container-test.sh.
set -e
export XDG_RUNTIME_DIR=/tmp/run-$USER
mkdir -p -m 700 "$XDG_RUNTIME_DIR"
if [ "$SERVER" = pipewire ]; then
    pipewire 2>/dev/null &
    sleep 1
    pipewire-pulse 2>/dev/null &
    sleep 1
    wireplumber 2>/dev/null &
    sleep 3
    if ! kill -0 $! 2>/dev/null; then echo "NOTE: wireplumber is not running in this container; nodes will not be linked"; fi
else
    pulseaudio -D --exit-idle-time=-1 2>/dev/null
    sleep 1
fi
pactl info | grep -E "Server (Name|Version)"
pactl load-module module-null-sink sink_name=fake rate=48000 channels=1 >/dev/null
pactl load-module module-remap-source master=fake.monitor source_name=testmic channels=1 >/dev/null
pactl set-default-source testmic || true
pactl list short sources
echo "--- on"
elitemic on --default
sleep 1
echo "--- status"
elitemic status
parec -d elitemic_mic --rate=48000 --channels=1 --format=s16le --file-format=wav "/work/out/container-$TAG.wav" &
rec=$!
elitemic monitor > "/work/out/monitor-$TAG.log" 2>&1 &
mon=$!
sleep 0.5
paplay -d fake /work/testdata/classroom_n20.wav
sleep 0.5
kill $rec $mon
wait $rec $mon 2>/dev/null || true
pactl list sinks | grep -E "Name:|Sample Specification|Channel Map" | grep -A2 elitemic || true
echo "--- status after playback"
elitemic status
echo "--- resume: the trainer stops recording, the server suspends the filter, recording restarts"
parec -d elitemic_mic --rate=48000 --channels=1 --format=s16le --file-format=wav /tmp/learn.wav &
rec=$!
sleep 0.3
paplay -d fake /work/testdata/part_user.wav
kill $rec; wait $rec 2>/dev/null || true
sleep 8
elitemic status | grep -E "plugin|filter"
parec -d elitemic_mic --rate=48000 --channels=1 --format=s16le --file-format=wav "/work/out/container-$TAG-resume.wav" &
rec=$!
sleep 0.3
paplay -d fake /work/testdata/part_neighbour.wav
sleep 0.3
kill $rec; wait $rec 2>/dev/null || true
elitemic status | grep -E "plugin|filter"
echo "--- reset"
elitemic reset
echo "--- off"
elitemic off
elitemic status | grep virtual
