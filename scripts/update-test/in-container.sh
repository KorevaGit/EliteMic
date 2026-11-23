#!/bin/bash
# Inside the container of scripts/update-e2e.sh (root, no systemd: the updater calls apt-get itself).
set -e
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq >/dev/null
apt-get install -y -qq --no-install-recommends ca-certificates openssl python3 pulseaudio-utils >/dev/null
cd /tmp
openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj "/CN=Test CA" -keyout ca.key -out ca.crt 2>/dev/null
openssl req -newkey rsa:2048 -nodes -subj "/CN=channel.test" -keyout channel.key -out channel.csr 2>/dev/null
printf 'subjectAltName=DNS:channel.test\n' > san.ext
openssl x509 -req -in channel.csr -CA ca.crt -CAkey ca.key -CAcreateserial -days 2 -extfile san.ext -out channel.crt 2>/dev/null
cp ca.crt /usr/local/share/ca-certificates/elitemic-test.crt && update-ca-certificates >/dev/null 2>&1
echo "127.0.0.1 channel.test" >> /etc/hosts
python3 /work/channel.py /work/channel & sleep 1
channel=/work/channel/releases/elitemic/linux
step() { echo "--- $*"; }
installed() { dpkg-query -W -f='${Version}' elitemic; }

step "0.1.0 from the package"
apt-get install -y -qq --no-install-recommends /work/elitemic_0.1.0_amd64.deb >/dev/null 2>&1 || dpkg -i --force-depends /work/elitemic_0.1.0_amd64.deb >/dev/null
echo "installed $(installed); provisioning $(stat -c %a /usr/lib/elitemic/provisioning.json); updates dir $(stat -c %a /var/lib/elitemic/updates)"

step "no release on the channel"
/usr/lib/elitemic/elitemic-updater; cat /var/lib/elitemic/updates/status

step "foreign signature"
cp /work/current.foreign.json $channel/current.json
/usr/lib/elitemic/elitemic-updater || true; cat /var/lib/elitemic/updates/status; echo "installed $(installed)"

step "tampered package"
cp /work/current.tampered.json $channel/current.json
/usr/lib/elitemic/elitemic-updater || true; cat /var/lib/elitemic/updates/status; echo "installed $(installed); downloads: $(ls /var/lib/elitemic/updater | wc -l)"

step "good release"
cp /work/current.good.json $channel/current.json
touch /var/lib/elitemic/updates/update-requested
/usr/lib/elitemic/elitemic-updater 2>&1 | grep -v "^Selecting\|^(Reading\|^Preparing\|^Unpacking\|^Setting up" | head -3
cat /var/lib/elitemic/updates/status; echo "installed $(installed); request marker left: $(ls /var/lib/elitemic/updates | grep -c requested || true)"

step "again"
/usr/lib/elitemic/elitemic-updater; cat /var/lib/elitemic/updates/status
