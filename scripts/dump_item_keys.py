"""Dump the running game's item key array (CE item ID -> itemKey) to keys files.

The Python twin of `My-Cheat-Tables\\Crimson Desert Enhanced\\Dump in-game item key array.CEA`:
same AOB, same array, same output, read from outside the game. The process is
opened with PROCESS_VM_READ | PROCESS_QUERY_INFORMATION only and read with
ReadProcessMemory; nothing is written to it.

The array (2.06 layout, 48-byte elements; see `data/README.md` "keys.txt"):
  +0x00 u32 itemKey, +0x08 u64 pointer, +0x20 u64 item object pointer, +0x2C u32 0.
Base items come first in `iteminfo.staticinfoheader` order, then each DLC's own
items in its header order. Its owner holds `[u64 data][u32 count][u32 capacity]`;
the count is where the array ends. The heap after the last element is not
zeroed, so a walk that stops only at a null object pointer reads on into
whatever follows. The walk below also checks each element (object pointer
0x40-aligned, +0x08 pointer 0x10-aligned, +0x2C zero) and the two ends must agree.

Writes, with the game at the title screen or in a save:
  out\\keys-dump.txt                 the whole array (base + DLC-only)
  data\\keys.txt                     the base segment (N = base header rows)
  data\\keys-<ver>.txt, data\\keys-<ver>-<dlc>.txt   with --version
and compares the dump with the order the iteminfo headers give.

Usage:
    uv run python scripts\\dump_item_keys.py [--version 2.07.01] [--pid N] [--game-dir PATH]
"""

from __future__ import annotations

import argparse
import ctypes
import ctypes.wintypes as W
import re
import struct
import sys
import time
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
EXE_NAME = "crimsondesert.exe"

STRIDE = 48
OBJ_PTR = 0x20
ZERO_DWORD = 0x2C
SANE_LIMIT = 20000

# The first 8 elements: keys exact, the high bytes of both pointers, of the row
# size and the last dword 0. Base keys 2200, 50001, 1002557, 50003, ...
ELEM = ("?? ?? ?? ?? ?? ?? ?? ?? ?? ?? 00 00 ?? ?? ?? ?? ?? ?? 00 00 ?? ?? ?? ?? "
        "?? ?? ?? ?? ?? ?? ?? ?? ?? ?? 00 00 ?? ?? ?? ?? 00 00 00 00")
FIRST_KEYS = ("98 08 00 00", "51 C3 00 00", "3D 4C 0F 00", "53 C3 00 00",
              "86 42 0F 00", "5B C3 00 00", "69 47 0F 00", "64 47 0F 00")

PROCESS_VM_READ = 0x0010
PROCESS_QUERY_INFORMATION = 0x0400
PROCESS_QUERY_LIMITED_INFORMATION = 0x1000
MEM_COMMIT, MEM_PRIVATE = 0x1000, 0x20000
PAGE_NOACCESS, PAGE_READWRITE, PAGE_GUARD = 0x01, 0x04, 0x100
CHUNK = 64 << 20
OVERLAP = 4096


class MBI(ctypes.Structure):
    _fields_ = [("BaseAddress", ctypes.c_void_p), ("AllocationBase", ctypes.c_void_p),
                ("AllocationProtect", W.DWORD), ("PartitionId", W.WORD),
                ("RegionSize", ctypes.c_size_t), ("State", W.DWORD),
                ("Protect", W.DWORD), ("Type", W.DWORD)]


k32 = ctypes.WinDLL("kernel32", use_last_error=True)
psapi = ctypes.WinDLL("psapi", use_last_error=True)
k32.OpenProcess.restype = W.HANDLE
k32.OpenProcess.argtypes = [W.DWORD, W.BOOL, W.DWORD]
k32.CloseHandle.argtypes = [W.HANDLE]
k32.VirtualQueryEx.argtypes = [W.HANDLE, ctypes.c_void_p, ctypes.POINTER(MBI), ctypes.c_size_t]
k32.VirtualQueryEx.restype = ctypes.c_size_t
k32.ReadProcessMemory.argtypes = [W.HANDLE, ctypes.c_void_p, ctypes.c_void_p, ctypes.c_size_t,
                                  ctypes.POINTER(ctypes.c_size_t)]
k32.QueryFullProcessImageNameW.argtypes = [W.HANDLE, W.DWORD, W.LPWSTR, ctypes.POINTER(W.DWORD)]
psapi.EnumProcesses.argtypes = [ctypes.POINTER(W.DWORD), W.DWORD, ctypes.POINTER(W.DWORD)]


def find_pid() -> int:
    arr = (W.DWORD * 4096)()
    got = W.DWORD()
    if not psapi.EnumProcesses(arr, ctypes.sizeof(arr), ctypes.byref(got)):
        raise OSError(ctypes.get_last_error(), "EnumProcesses")
    found = []
    for pid in arr[: got.value // ctypes.sizeof(W.DWORD)]:
        h = k32.OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, False, pid)
        if not h:
            continue
        buf = ctypes.create_unicode_buffer(1024)
        n = W.DWORD(len(buf))
        if k32.QueryFullProcessImageNameW(h, 0, buf, ctypes.byref(n)):
            if Path(buf.value).name.lower() == EXE_NAME:
                found.append(pid)
        k32.CloseHandle(h)
    if len(found) != 1:
        raise SystemExit(f"[!] {len(found)} {EXE_NAME} processes running; pass --pid")
    return found[0]


class Process:
    """A process opened for reading only."""

    def __init__(self, pid: int):
        self.h = k32.OpenProcess(PROCESS_VM_READ | PROCESS_QUERY_INFORMATION, False, pid)
        if not self.h:
            raise OSError(ctypes.get_last_error(), f"OpenProcess({pid})")

    def close(self) -> None:
        k32.CloseHandle(self.h)

    def read(self, addr: int, n: int) -> bytes | None:
        buf = ctypes.create_string_buffer(n)
        got = ctypes.c_size_t()
        if not k32.ReadProcessMemory(self.h, ctypes.c_void_p(addr), buf, n, ctypes.byref(got)):
            return None
        return buf.raw[: got.value]

    def read_upto(self, addr: int, n: int) -> bytes:
        """Up to `n` bytes from `addr`, stopping at the first unreadable page."""
        out = bytearray()
        while len(out) < n:
            page = 0x1000 - (addr + len(out)) % 0x1000
            b = self.read(addr + len(out), min(page, n - len(out)))
            if not b:
                break
            out += b
        return bytes(out)

    def private_rw_regions(self):
        addr, mbi = 0, MBI()
        while k32.VirtualQueryEx(self.h, ctypes.c_void_p(addr), ctypes.byref(mbi), ctypes.sizeof(mbi)):
            base, size = mbi.BaseAddress or 0, mbi.RegionSize
            if (mbi.State == MEM_COMMIT and mbi.Type == MEM_PRIVATE and mbi.Protect & PAGE_READWRITE
                    and not mbi.Protect & (PAGE_GUARD | PAGE_NOACCESS)):
                yield base, size
            addr = base + size

    def scan(self, rx: re.Pattern, limit: int = 16) -> list[int]:
        hits: list[int] = []
        for base, size in self.private_rw_regions():
            off = 0
            while off < size:
                n = min(CHUNK + OVERLAP, size - off)
                b = self.read(base + off, n)
                if b:
                    for m in rx.finditer(b):
                        if m.start() < CHUNK:
                            hits.append(base + off + m.start())
                            if len(hits) >= limit:
                                return hits
                off += CHUNK
        return hits


def aob(pattern: str) -> re.Pattern:
    return re.compile(b"".join(b"." if t == "??" else re.escape(bytes([int(t, 16)]))
                               for t in pattern.split()), re.S)


def element_ok(e: bytes) -> bool:
    key, = struct.unpack_from("<I", e, 0)
    p8, = struct.unpack_from("<Q", e, 0x08)
    obj, = struct.unpack_from("<Q", e, OBJ_PTR)
    zero, = struct.unpack_from("<I", e, ZERO_DWORD)
    return (key not in (0, 0xFFFFFFFF) and zero == 0 and obj != 0 and obj % 0x40 == 0
            and obj >> 47 == 0 and p8 % 0x10 == 0)


def owner_count(proc: Process, base: int) -> int | None:
    """The count in the `[u64 data][u32 count][u32 capacity]` that points at `base`."""
    counts = set()
    for at in proc.scan(re.compile(re.escape(struct.pack("<Q", base)))):
        if at % 8:
            continue
        b = proc.read(at + 8, 8)
        if b:
            count, cap = struct.unpack("<II", b)
            if 0 < count <= cap <= SANE_LIMIT:
                counts.add(count)
    return counts.pop() if len(counts) == 1 else None


def header_order(game_dir: str | None) -> tuple[list[int], list[tuple[str, list[int]]]]:
    """Base header keys, and each DLC's own keys in its header order."""
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import export_for_ce as ex
    root = ex.find_game_dir(game_dir)
    _, rows = ex._load_iteminfo_table(root, "iteminfo")
    base = [k for k, _ in rows]
    seen = set(base)
    dlcs = []
    for t in ex.load_dlc_tables(root):
        own = [k for k, _ in t.rows if k not in seen]
        seen.update(own)
        dlcs.append((t.name, own))
    return base, dlcs


def write_keys(path: Path, keys: list[int]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text("".join(f"{k}\n" for k in keys), encoding="ascii", newline="\n")
    print(f"[+] {len(keys):,} keys -> {path}")


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--pid", type=int, help=f"process id (default: the one {EXE_NAME})")
    ap.add_argument("--game-dir", help="install path, for the header order")
    ap.add_argument("--version", help="also write data\\keys-<ver>.txt and data\\keys-<ver>-<dlc>.txt")
    ap.add_argument("--data-dir", default=str(REPO / "data"))
    ap.add_argument("--out", default=str(REPO / "out" / "keys-dump.txt"))
    args = ap.parse_args()

    pid = args.pid or find_pid()
    proc = Process(pid)
    try:
        t0 = time.time()
        rx = aob(" ".join(f"{k} {ELEM}" for k in FIRST_KEYS))
        hits = proc.scan(rx)
        print(f"[+] pid {pid}: {len(hits)} AOB match(es) in {time.time() - t0:.0f} s"
              + "".join(f"\n    0x{h:X}" for h in hits[:4]))
        if not hits:
            raise SystemExit("[!] AOB not found: the game may still be loading, "
                             "or the element layout moved (see data/README.md)")
        base = hits[0]

        blob = proc.read_upto(base, STRIDE * SANE_LIMIT)
        walked = 0
        while (walked + 1) * STRIDE <= len(blob) and element_ok(blob[walked * STRIDE:(walked + 1) * STRIDE]):
            walked += 1
        t1 = time.time()
        count = owner_count(proc, base)
        print(f"[+] array 0x{base:X}: {walked:,} valid elements; owner count "
              f"{count if count is not None else 'not found'} ({time.time() - t1:.0f} s)")
    finally:
        proc.close()
    if count is not None and count != walked:
        raise SystemExit(f"[!] the owner says {count:,} elements but {walked:,} look valid: "
                         "check the layout before trusting either")
    keys = [struct.unpack_from("<I", blob, i * STRIDE)[0] for i in range(walked)]
    write_keys(Path(args.out), keys)

    base_keys, dlcs = header_order(args.game_dir)
    expected = base_keys + [k for _, own in dlcs for k in own]
    if keys == expected:
        print(f"[+] agrees with the header order ({len(base_keys):,} base"
              + "".join(f" + {len(own):,} {name}" for name, own in dlcs) + ")")
    else:
        first = next((i for i, (a, b) in enumerate(zip(keys, expected)) if a != b), min(len(keys), len(expected)))
        raise SystemExit(f"[!] differs from the header order at index {first:,} "
                         f"(dump {len(keys):,} keys, headers {len(expected):,}); nothing written to data\\")

    data = Path(args.data_dir)
    n = len(base_keys)
    write_keys(data / "keys.txt", keys[:n])
    if args.version:
        write_keys(data / f"keys-{args.version}.txt", keys[:n])
        at = n
        for name, own in dlcs:
            write_keys(data / f"keys-{args.version}-{name}.txt", keys[at:at + len(own)])
            at += len(own)


if __name__ == "__main__":
    main()
