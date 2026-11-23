#!/usr/bin/env bash
#
# End-to-end update check in a clean container, without the real channel and keys (like
# EliteRec's packaging/test/update-e2e.sh):
#
#   scripts/update-e2e.sh [ubuntu:20.04]
#
# A test key pair and a test HTTPS channel (own CA, Basic tester:test-pass, the layout of
# update.elitesip.vip). 0.1.0 is installed, 0.1.1 put on the channel: nothing there - up to date;
# foreign signature - rejected; tampered package - rejected and removed; good - 0.1.1 installed;
# again - up to date. Run scripts/build-linux.sh first.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
image=${1:-ubuntu:20.04}
work="$root/out/update-test"
rm -rf "$work"; mkdir -p "$work/channel/releases/elitemic/linux"
tool="$root/target/release/elitemic-updater"
cargo build -q --release -p elitemic-updater
"$tool" keygen "$work/keys" >/dev/null; "$tool" keygen "$work/other" >/dev/null
python3 -I -c 'import json,sys; json.dump({"updates":{"baseURL":"https://channel.test:8443","user":"tester","password":"test-pass"},
    "releasesPublicKey":open(sys.argv[1]).read().strip()}, open(sys.argv[2],"w"))' "$work/keys/releases.pub" "$work/provisioning.json"
for v in 0.1.0 0.1.1; do python3 "$root/scripts/package-deb.py" --version "$v" --provisioning "$work/provisioning.json" --output "$work" >/dev/null; done
cp "$work/elitemic_0.1.1_amd64.deb" "$work/channel/releases/elitemic/linux/EliteMic-0.1.1.deb"
manifest() { python3 -I -c 'import json,hashlib,sys
d=open(sys.argv[2],"rb").read()
json.dump({"format":1,"version":sys.argv[1],"url":"https://channel.test:8443/releases/elitemic/linux/EliteMic-%s.deb"%sys.argv[1],
    "sha256":sys.argv[3] or hashlib.sha256(d).hexdigest(),"size":len(d),"published_at":"2026-11-23T12:00:00Z","notes":""}, open(sys.argv[4],"w"))' "$@"; }
manifest 0.1.1 "$work/elitemic_0.1.1_amd64.deb" "" "$work/manifest.json"
manifest 0.1.1 "$work/elitemic_0.1.1_amd64.deb" "$(printf '0%.0s' {1..64})" "$work/manifest.tampered.json"
"$tool" sign "$work/manifest.json" "$work/keys/releases.key" "$work/current.good.json"
"$tool" sign "$work/manifest.json" "$work/other/releases.key" "$work/current.foreign.json"
"$tool" sign "$work/manifest.tampered.json" "$work/keys/releases.key" "$work/current.tampered.json"
cp "$root/scripts/update-test/channel.py" "$root/scripts/update-test/in-container.sh" "$work/"
docker run --rm -v "$work:/work" "$image" bash /work/in-container.sh
