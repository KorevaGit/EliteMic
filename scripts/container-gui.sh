#!/bin/bash
# Starts the real window on a virtual X server (Xvfb, software OpenGL) next to a running
# PulseAudio with a fake microphone that plays the classroom mix, and saves a screenshot.
#   scripts/container-gui.sh ubuntu:20.04
set -euo pipefail
cd "$(dirname "$0")/.."
image=$1
tag=${image//[:\/]/-}
docker run --rm --platform linux/amd64 -v "$PWD":/work -e TAG="$tag" "$image" bash -ec '
  export DEBIAN_FRONTEND=noninteractive
  apt-get update -qq >/dev/null
  apt-get install -y -qq --no-install-recommends pulseaudio pulseaudio-utils xvfb xauth libgl1-mesa-dri fonts-dejavu-core >/dev/null
  apt-get install -y -qq --no-install-recommends fonts-ubuntu >/dev/null 2>&1 || echo "fonts-ubuntu not available"
  apt-get install -y -qq --no-install-recommends /work/dist/elitemic_*_amd64.deb >/dev/null
  useradd -m tester
  su tester -s /bin/bash -c "
    export XDG_RUNTIME_DIR=/tmp/run-tester; mkdir -p -m 700 \$XDG_RUNTIME_DIR
    pulseaudio -D --exit-idle-time=-1 2>/dev/null; sleep 1
    pactl load-module module-null-sink sink_name=fake rate=48000 channels=1 >/dev/null
    pactl load-module module-remap-source master=fake.monitor source_name=testmic channels=1 source_properties=device.description=USB-гарнитура >/dev/null
    pactl set-default-source testmic
    (while true; do paplay -d fake /work/testdata/classroom_n20.wav; done) &
    xvfb-run -a -s \"-screen 0 1280x800x24\" elitemic-gui --dark --screenshot /work/out/linux-\$TAG.ppm --after 25 2>&1 | tail -5
    elitemic status | grep -E \"default|virtual|filter\"
  "
'
