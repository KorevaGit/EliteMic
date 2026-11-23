#!/usr/bin/env bash
#
# Выпуск EliteMic для Linux — по образцу packaging/release.sh EliteRec:
#
#   scripts/release.sh --version 0.2.0 [--notes "что нового"] [--dry-run]
#
#   1. дерево чистое, версия растёт относительно последней метки v*;
#   2. версия проставляется в Cargo.toml, все тесты;
#   3. сборка под glibc 2.31 (scripts/build-linux.sh) и пакет с заводской настройкой канала;
#   4. манифест releases/elitemic/linux/current.json, подпись Ed25519 ключом линии EliteMic;
#   5. проверка манифеста кодом обновляльщика (elitemic-updater verify);
#   6. коммит с версией и метка v<версия> — локально; выкладывает scripts/publish.sh,
#      отправку коммита и метки делает человек.
#
# Ключи — в ~/.config/EliteMic-release (вне Git): releases.key (закрытый, 0600), provisioning.json
# (канал и пара Basic — те же, что у EliteSIP и EliteRec; открытый ключ — свой).
# Новая пара: target/release/elitemic-updater keygen ~/.config/EliteMic-release
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
keys="$HOME/.config/EliteMic-release"
version= notes= dry_run=false

fail() { echo; echo "выпуск остановлен: $*" >&2; exit 1; }
step() { echo; echo "== $*"; }

while [ $# -gt 0 ]; do
    case "$1" in
        --version) version=$2; shift 2 ;;
        --notes) notes=$2; shift 2 ;;
        --dry-run) dry_run=true; shift ;;
        *) sed -n '2,18p' "$0" | sed 's/^# \{0,1\}//'; exit 2 ;;
    esac
done
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || fail "версия — три числа: --version X.Y.Z"
[ -f "$keys/releases.key" ] || fail "нет $keys/releases.key"
[ -f "$keys/provisioning.json" ] || fail "нет $keys/provisioning.json"
json() { python3 -I -c 'import json,sys
d=json.load(open(sys.argv[1]))
for p in sys.argv[2].split("."): d=d[p]
print(d)' "$1" "$2"; }
base_url=$(json "$keys/provisioning.json" updates.baseURL); base_url=${base_url%/}

step "дерево и версия"
cd "$root"
if [ -n "$(git status --porcelain)" ]; then
    $dry_run && echo "  ВНИМАНИЕ: в дереве несохранённые правки" || fail "в дереве несохранённые правки — выпуск невоспроизводим"
fi
last=$(git tag --list 'v*' --sort=-v:refname | head -1)
if [ -n "$last" ]; then
    newest=$(printf '%s\n%s\n' "${last#v}" "$version" | sort -V | tail -1)
    [ "$newest" = "$version" ] && [ "${last#v}" != "$version" ] || fail "версия $version не новее $last"
fi
previous=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
restore() { sed -i "0,/^version = \".*\"/s//version = \"$previous\"/" Cargo.toml; cargo update -q --workspace --offline 2>/dev/null || true; }
$dry_run || trap 'restore' ERR
sed -i "0,/^version = \".*\"/s//version = \"$version\"/" Cargo.toml
cargo update -q --workspace --offline

step "тесты"
cargo test -q --workspace >/dev/null || fail "тесты не прошли"
cargo build -q --release -p elitemic-updater || fail "обновляльщик не собрался"
tool="$root/target/release/elitemic-updater"
[ "$("$tool" public "$keys/releases.key")" = "$(json "$keys/provisioning.json" releasesPublicKey)" ] \
    || fail "releasesPublicKey в provisioning.json — не пара к releases.key"

step "сборка и пакет"
"$root/scripts/build-linux.sh" >/dev/null || fail "сборка не прошла"
out="$root/dist/release/$version"
rm -rf "$out"; mkdir -p "$out"
python3 "$root/scripts/package-deb.py" --provisioning "$keys/provisioning.json" --output "$out" || fail "пакет не собран"
mv "$out/elitemic_${version}_amd64.deb" "$out/EliteMic-$version.deb"
package="$out/EliteMic-$version.deb"

step "манифест и подпись"
python3 -I - "$version" "$base_url/releases/elitemic/linux/EliteMic-$version.deb" "$("$tool" hash "$package")" \
    "$(stat -c %s "$package")" "$notes" > "$out/manifest.json" <<'PY'
import json, sys, datetime
version, url, sha256, size, notes = sys.argv[1:6]
print(json.dumps({"format": 1, "version": version, "url": url, "sha256": sha256, "size": int(size),
    "published_at": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"), "notes": notes},
    ensure_ascii=False), end="")
PY
"$tool" sign "$out/manifest.json" "$keys/releases.key" "$out/current.json"
json "$keys/provisioning.json" releasesPublicKey > "$out/releases.pub"
"$tool" verify "$out/current.json" "$out/releases.pub" "$base_url/releases/elitemic/linux/current.json" \
    || fail "манифест не прошёл проверку кодом обновляльщика"

if ! $dry_run; then
    trap - ERR
    step "коммит и метка"
    git add Cargo.toml Cargo.lock
    git -c user.name="${GIT_AUTHOR_NAME:-unknown}" -c user.email="${GIT_AUTHOR_EMAIL:-korolkovzzz@gmail.com}" commit -q -m "Выпуск EliteMic $version"
    git -c user.name="${GIT_AUTHOR_NAME:-unknown}" -c user.email="${GIT_AUTHOR_EMAIL:-korolkovzzz@gmail.com}" tag -a "v$version" -m "EliteMic $version"
    echo "  коммит и метка v$version (не отправлены: git push origin main v$version)"
else
    restore
fi

step "готово"
echo "  $package"
echo "  $out/current.json"
echo "  выкладка: scripts/publish.sh --version $version"
