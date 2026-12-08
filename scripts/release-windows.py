#!/usr/bin/env python3
"""Выпуск EliteMic для Windows и выкладка на канал (то же, что release.sh + publish.sh для Linux).

    python scripts/release-windows.py --version 0.2.0 --notes "что нового" [--dry-run | --verify-only]

1. сборка (cargo, нативно на Windows: rustup stable-x86_64-pc-windows-gnu + MinGW в PATH) и
   установщик NSIS с provisioning.json линии EliteMic Windows;
2. манифест (формат 1, как у Linux), подпись ключом линии, проверка кодом обновляльщика;
3. PUT установщика, ПОТОМ манифеста (Bearer): наоборот машины пошли бы за файлом, которого нет;
4. с канала забирается то, что он отдаёт, с парой Basic: манифест байт в байт, установщик
   по содержимому, и 401 без пары.

Ключи и provisioning.json линии — %APPDATA%\\EliteMic-release\\windows (вне Git), доступы к
серверу — publish.local.json EliteSIP (update.baseURL, basicUser, basicPassword, adminToken).
Секреты не печатаются и не уходят в аргументы процессов.
"""

import argparse
import base64
import datetime
import hashlib
import json
import os
import shutil
import subprocess
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CHANNEL = "releases/elitemic/windows"
MAKENSIS = Path(os.environ.get("ProgramFiles(x86)", r"C:\Program Files (x86)")) / "NSIS" / "makensis.exe"


def fail(message):
    print(f"\nвыпуск остановлен: {message}", file=sys.stderr)
    sys.exit(1)


def ok(message):
    print(f"  ок: {message}")


def load(path):
    return json.loads(Path(path).read_text(encoding="utf-8-sig"))


def run(*args, **kw):
    result = subprocess.run([str(a) for a in args], cwd=ROOT, **kw)
    if result.returncode != 0:
        fail(f"{Path(str(args[0])).name} завершился с кодом {result.returncode}")
    return result


def http(method, url, auth, body=None):
    request = urllib.request.Request(url, data=body, method=method)
    if auth:
        request.add_header("Authorization", auth)
    try:
        with urllib.request.urlopen(request, timeout=600) as response:
            return response.status, response.read()
    except urllib.error.HTTPError as error:
        return error.code, error.read()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--version", required=True)
    parser.add_argument("--notes", default="")
    parser.add_argument("--keys", default=str(Path(os.environ["APPDATA"]) / "EliteMic-release" / "windows"))
    parser.add_argument("--config", default=str(Path(os.environ["APPDATA"]) / "EliteSIP-release" / "publish.local.json"))
    parser.add_argument("--dry-run", action="store_true")
    parser.add_argument("--verify-only", action="store_true")
    args = parser.parse_args()
    version = args.version
    if len(version.split(".")) != 3 or not all(p.isdigit() for p in version.split(".")):
        fail("версия — три числа: --version X.Y.Z")
    keys = Path(args.keys)
    for name in ("releases.key", "provisioning.json"):
        if not (keys / name).is_file():
            fail(f"нет {keys / name}")
    if not Path(args.config).is_file():
        fail(f"нет {args.config}")
    update = load(args.config)["update"]
    base_url = update["baseURL"].rstrip("/")
    basic = "Basic " + base64.b64encode(f"{update['basicUser']}:{update['basicPassword']}".encode()).decode()
    cargo_version = next(l.split('"')[1] for l in (ROOT / "Cargo.toml").read_text(encoding="utf-8").splitlines() if l.startswith("version = "))
    if cargo_version != version:
        fail(f"в Cargo.toml версия {cargo_version}, а выпускается {version}")

    out = ROOT / "dist" / "release-windows" / version
    installer = out / f"EliteMic-{version}-setup.exe"
    envelope = out / "current.json"
    tool = ROOT / "target" / "release" / "elitemic-updater.exe"

    if not args.verify_only:
        print("== 1. сборка и установщик")
        run("cargo", "build", "--release", "--locked", "-p", "elitemic-cli", "-p", "elitemic-gui", "-p", "elitemic-apo", "-p", "elitemic-updater")
        public = run(tool, "public", keys / "releases.key", capture_output=True, text=True).stdout.strip()
        if public != load(keys / "provisioning.json")["releasesPublicKey"]:
            fail("releasesPublicKey в provisioning.json — не пара к releases.key")
        exports = run(sys.executable, ROOT / "scripts" / "pe-info.py", ROOT / "target" / "release" / "elitemic_apo.dll", capture_output=True, text=True).stdout
        if "exports: DllCanUnloadNow DllGetClassObject" not in exports:
            fail("фильтр экспортирует лишнее")
        shutil.rmtree(out, ignore_errors=True)
        out.mkdir(parents=True)
        run(MAKENSIS, "-V2", f"-DVERSION={version}", f"-DBIN={ROOT / 'target' / 'release'}", f"-DPROVISIONING={keys / 'provisioning.json'}",
            f"-DOUT={installer}", ROOT / "packaging" / "windows" / "elitemic.nsi")
        ok(f"{installer.name}, {installer.stat().st_size} байт")

        print("== 2. манифест и подпись")
        data = installer.read_bytes()
        manifest = {
            "format": 1,
            "version": version,
            "url": f"{base_url}/{CHANNEL}/{installer.name}",
            "sha256": hashlib.sha256(data).hexdigest(),
            "size": len(data),
            "published_at": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
            "notes": args.notes,
        }
        (out / "manifest.json").write_text(json.dumps(manifest, ensure_ascii=False), encoding="utf-8")
        run(tool, "sign", out / "manifest.json", keys / "releases.key", envelope)
        (out / "releases.pub").write_text(public, encoding="utf-8")
        run(tool, "verify", envelope, out / "releases.pub", f"{base_url}/{CHANNEL}/current.json")
        ok("манифест подписан и проходит проверку обновляльщика")
        if args.dry_run:
            print("проверка без выкладки — готово")
            return

        print(f"== 3. выкладка на {base_url}")
        anonymous, _ = http("GET", f"{base_url}/{CHANNEL}/current.json", None)
        if anonymous == 404:
            fail("канал не знает каталога releases/elitemic/windows (404): сервер elitesip_update ещё не развёрнут; повторить позже")
        bearer = "Bearer " + update["adminToken"]
        for path, key in ((installer, f"{CHANNEL}/{installer.name}"), (envelope, f"{CHANNEL}/current.json")):
            code, _ = http("PUT", f"{base_url}/internal/objects/{key}", bearer, path.read_bytes())
            if code not in (200, 204):
                fail(f"PUT {key}: {code}")
            ok(key)

    print("== 4. что отдаёт канал")
    anonymous, _ = http("GET", f"{base_url}/{CHANNEL}/current.json", None)
    if anonymous != 401:
        fail(f"манифест без пары: {anonymous}, ждали 401")
    code, served = http("GET", f"{base_url}/{CHANNEL}/current.json", basic)
    if code != 200 or served != envelope.read_bytes():
        fail(f"манифест на канале не тот ({code})")
    code, served = http("GET", f"{base_url}/{CHANNEL}/{installer.name}", basic)
    if code != 200 or served != installer.read_bytes():
        fail(f"установщик на канале не тот ({code})")
    ok(f"канал отдаёт выпуск {version}; машины поставят его в течение 4 часов или по кнопке «Проверить обновления»")


if __name__ == "__main__":
    main()
