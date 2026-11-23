#!/bin/bash
# End-to-end test in a throwaway container: installs the .deb, starts a real sound server,
# feeds the synthetic classroom mix into a fake microphone and records the EliteMic source.
#   scripts/container-test.sh ubuntu:20.04 pulseaudio
#   scripts/container-test.sh ubuntu:24.04 pipewire
#   DOCKER_ARGS="--cpus=0.25" scripts/container-test.sh ubuntu:20.04 pulseaudio   (slow CPU)
# Output: out/container-<image>.wav and a log; compare with scripts/analyze.py.
set -euo pipefail
cd "$(dirname "$0")/.."
image=$1 server=$2
tag=${image//[:\/]/-}
mkdir -p out
docker run --rm --platform linux/amd64 ${DOCKER_ARGS:-} -v "$PWD":/work -e SERVER="$server" -e TAG="$tag" "$image" bash -ec '
  export DEBIAN_FRONTEND=noninteractive
  apt-get update -qq >/dev/null
  case $SERVER in
    pulseaudio) pkgs="pulseaudio pulseaudio-utils" ;;
    pipewire) pkgs="pipewire pipewire-pulse wireplumber pulseaudio-utils dbus" ;;
  esac
  apt-get install -y -qq --no-install-recommends $pkgs >/dev/null
  echo "--- dependency check (simulated install of the .deb)"
  apt-get install -s -qq /work/dist/elitemic_*_amd64.deb | grep -E "^(Inst|Conf) " | cut -d" " -f2 | tr "\n" " "; echo
  dpkg -i --force-depends /work/dist/elitemic_*_amd64.deb >/dev/null
  useradd -m tester
  if [ $SERVER = pipewire ]; then
    su tester -s /bin/bash -c "SERVER=$SERVER TAG=$TAG dbus-run-session -- /work/scripts/container-inner.sh"
  else
    su tester -s /bin/bash -c "SERVER=$SERVER TAG=$TAG /work/scripts/container-inner.sh"
  fi
' 2>&1 | tee "out/container-$tag.log"
