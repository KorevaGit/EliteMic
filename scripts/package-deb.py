#!/usr/bin/env python3
"""Builds dist/elitemic_<version>_amd64.deb from the Linux binaries without dpkg (works on macOS).

Run scripts/build-linux.sh first.
  scripts/package-deb.py [--provisioning FILE] [--output DIR]
--provisioning: the channel settings (~/.config/EliteMic-release/provisioning.json, outside Git);
without it the package has no updates (the timer is not enabled).
"""
import argparse
import gzip
import hashlib
import io
import re
import tarfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BIN = ROOT / "target/x86_64-unknown-linux-gnu/release"
PKG = ROOT / "packaging"
VERSION = re.search(r'^version = "([^"]+)"', (ROOT / "Cargo.toml").read_text(), re.M).group(1)
MTIME = int(time.time())

FILES = [
    ("usr/bin/elitemic", BIN / "elitemic", 0o755),
    ("usr/bin/elitemic-gui", BIN / "elitemic-gui", 0o755),
    ("usr/lib/ladspa/libelitemic_ladspa.so", BIN / "libelitemic_ladspa.so", 0o644),
    ("usr/lib/elitemic/elitemic-updater", BIN / "elitemic-updater", 0o755),
    *[(f"usr/lib/systemd/system/elitemic-updater.{u}", PKG / f"systemd/elitemic-updater.{u}", 0o644) for u in ("service", "timer", "path")],
    ("usr/share/doc/elitemic/copyright", PKG / "debian/copyright", 0o644),
    ("usr/share/applications/elitemic.desktop", PKG / "elitemic.desktop", 0o644),
    ("etc/xdg/autostart/elitemic-autostart.desktop", PKG / "elitemic-autostart.desktop", 0o644),
    # PNG at every size the menus ask for, like EliteSIP and EliteRec; no SVG: the Cinnamon menu
    # showed no icon for the scalable-only small sizes.
    *[(f"usr/share/icons/hicolor/{s}x{s}/apps/elitemic.png", PKG / f"icons/elitemic-{s}.png", 0o644) for s in (16, 22, 24, 32, 48, 64, 128, 256, 512)],
    ("usr/share/pixmaps/elitemic.png", PKG / "icons/elitemic-128.png", 0o644),
]

CONTROL = """Package: elitemic
Version: {version}
Architecture: amd64
Maintainer: EliteSIP <korolkovzzz@gmail.com>
Depends: libc6 (>= 2.30), pulseaudio-utils, libgl1, libegl1, libx11-6, libxcursor1, libxrandr2, libxi6, libxkbcommon-x11-0
Section: sound
Priority: optional
Installed-Size: {size}
Description: virtual microphone that keeps only the headset wearer's voice
 EliteMic creates a virtual microphone in PulseAudio or PipeWire that removes
 noise (RNNoise) and mutes voices that are much quieter than the person
 speaking into the headset, such as neighbours in a classroom.
"""



def info(name, size=0, mode=0o644, kind=tarfile.REGTYPE):
    ti = tarfile.TarInfo(name)
    ti.size, ti.mode, ti.type, ti.mtime = size, mode, kind, MTIME
    ti.uid = ti.gid = 0
    ti.uname = ti.gname = "root"
    return ti


def tar_gz(entries):
    """entries: list of (name, bytes or None for a directory, mode)."""
    raw = io.BytesIO()
    with tarfile.open(fileobj=raw, mode="w", format=tarfile.GNU_FORMAT) as tar:
        for name, data, mode in entries:
            if data is None:
                tar.addfile(info(name, mode=0o755, kind=tarfile.DIRTYPE))
            else:
                tar.addfile(info(name, len(data), mode), io.BytesIO(data))
    return gzip.compress(raw.getvalue(), mtime=MTIME)


def ar_member(name, data):
    header = f"{name:<16}{MTIME:<12}{0:<6}{0:<6}{0o100644:<8o}{len(data):<10}`\n".encode()
    assert len(header) == 60
    return header + data + (b"\n" if len(data) % 2 else b"")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--provisioning", type=Path)
    parser.add_argument("--output", type=Path, default=ROOT / "dist")
    parser.add_argument("--version", help="override the version (update tests only)")
    args = parser.parse_args()
    global VERSION
    VERSION = args.version or VERSION
    files = list(FILES)
    if args.provisioning:
        # Holds the channel's Basic pair: readable by root only (the updater), not by trainees.
        files.append(("usr/lib/elitemic/provisioning.json", args.provisioning, 0o600))
    data_entries, dirs, md5 = [], set(), []
    for target, source, mode in files:
        parts = target.split("/")
        for i in range(1, len(parts)):
            d = "./" + "/".join(parts[:i]) + "/"
            if d not in dirs:
                dirs.add(d)
                data_entries.append((d, None, 0o755))
        content = source.read_bytes()
        data_entries.append(("./" + target, content, mode))
        if not target.startswith("etc/"):
            md5.append(f"{hashlib.md5(content).hexdigest()}  {target}\n")
    size_kb = sum(len(c) for _, c, _ in data_entries if c is not None) // 1024 + 1
    control = [
        ("./", None, 0o755),
        ("./control", CONTROL.format(size=size_kb, version=VERSION).encode(), 0o644),
        ("./md5sums", "".join(md5).encode(), 0o644),
        ("./conffiles", b"/etc/xdg/autostart/elitemic-autostart.desktop\n", 0o644),
        *[(f"./{name}", (PKG / "debian" / name).read_bytes(), 0o755) for name in ("postinst", "prerm", "postrm")],
    ]
    deb = b"!<arch>\n" + ar_member("debian-binary", b"2.0\n") + ar_member("control.tar.gz", tar_gz(control)) + ar_member("data.tar.gz", tar_gz(data_entries))
    out = args.output / f"elitemic_{VERSION}_amd64.deb"
    out.parent.mkdir(exist_ok=True)
    out.write_bytes(deb)
    print(f"{out} ({len(deb) // 1024} KiB)")


if __name__ == "__main__":
    main()
