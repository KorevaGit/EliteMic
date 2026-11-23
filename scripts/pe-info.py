#!/usr/bin/env python3
"""Prints a PE file's machine, subsystem, exported names and imported DLLs (no dependencies)."""
import struct
import sys

def main(path):
    data = open(path, 'rb').read()
    pe = struct.unpack_from('<I', data, 0x3c)[0]
    machine, nsec = struct.unpack_from('<HH', data, pe + 4)
    opt_size = struct.unpack_from('<H', data, pe + 20)[0]
    opt = pe + 24
    subsystem = struct.unpack_from('<H', data, opt + 68)[0]
    dirs = opt + 112
    sections = []
    for i in range(nsec):
        s = opt + opt_size + 40 * i
        vsize, va, rsize, raw = struct.unpack_from('<IIII', data, s + 8)
        sections.append((va, max(vsize, rsize), raw))

    def off(rva):
        for va, size, raw in sections:
            if va <= rva < va + size:
                return rva - va + raw
        raise ValueError(hex(rva))

    def cstr(o):
        return data[o:data.index(b'\0', o)].decode()

    print(f'{path}: machine {machine:#x} subsystem {subsystem}')
    exp_rva = struct.unpack_from('<I', data, dirs)[0]
    if exp_rva:
        e = off(exp_rva)
        n, names = struct.unpack_from('<I', data, e + 24)[0], struct.unpack_from('<I', data, e + 32)[0]
        print('exports:', ' '.join(cstr(off(struct.unpack_from('<I', data, off(names) + 4 * i)[0])) for i in range(n)))
    imp_rva = struct.unpack_from('<I', data, dirs + 8)[0]
    dlls = []
    i = off(imp_rva)
    while True:
        name = struct.unpack_from('<I', data, i + 12)[0]
        if not name:
            break
        dlls.append(cstr(off(name)))
        i += 20
    print('imports:', ' '.join(sorted(set(d.lower() for d in dlls))))

for p in sys.argv[1:]:
    main(p)
