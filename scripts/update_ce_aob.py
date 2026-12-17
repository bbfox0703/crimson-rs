"""Check the Crimson Desert CE table's AOB scripts against a new game build, offline.

Reads two copies of `CrimsonDesert.exe` from disk (the build the table was
written for and the new one), so the game does not have to run. The code on
disk is the code CE sees in memory: the table's `ORIGINAL CODE` comments, taken
from the running 2.06.01 game, match that build's exe byte for byte. Denuvo
renames the PE sections on every build, so code is found by the executable
section flag, never by name.

For every `aobscanmodule(NAME,$process,<pattern>)` in every AA script:

1. **Scan** both exes' executable sections. CE takes the first hit; the
   old exe's first hit is the old injection point.
2. **Compare the patched region.** The bytes a script overwrites are the
   union of its `readmem(NAME[+off],$n)` and `reassemble(NAME[+off])`
   operands (and a `db` line restoring NAME). At the new point those must
   start and end on the same instruction boundaries and decode to the same
   instructions, branch and RIP-relative targets aside; anything else means
   the script's code cave no longer fits and is reported.
3. **Compare the context**: the 16 instructions on each side, as instruction
   shapes (mnemonic and operands, targets masked), scored 0..1.
4. **Relocate** an AOB without a hit: windows of old instructions around the
   old point, with branch and RIP-relative displacements masked, are searched
   from 64 KB below to 2 MB above the old point (a new build moves code up by
   a little), then in the whole exe, and the candidates ranked by context. A
   suggested AOB is the candidate's masked bytes, extended until unique. Code
   in the large second executable section moves anywhere and Denuvo rewrites
   parts of it (an obfuscated constant store in one build can be a plain
   `mov` in the next), so a point there is searched in the whole exe and a
   hit there is at best `CHECK`.

Statuses: `OK` (one hit, region and context hold), `CHECK` (one hit, but the
region or context changed), `MULTI` (several hits; CE takes the first),
`MISSING` (no hit), `UPDATED` (no hit in the old exe, and one in the new
one, where the comment block already is: the AOB and its comment were
already changed for the new build), `BROKEN` (no hit in the old exe
otherwise).

**Stub hooks.** A function Denuvo moved into its section keeps a stub at its
old address in the main section: a 5-byte `jmp` into the moved body, then
filler bytes that differ in every build, so no AOB can match the stub itself.
A script hooks such a stub by finding it through callers, in a Lua block that
declares

    local hook = 'NAME'
    local callers = {
      {'<AOB ending in E8 ?? ?? ?? ??>', 0x<offset of that call>},
      ...
    }

and registers `NAME` at the call's target. Each caller is checked like an
AOB (its context is compared at the call), the call has to reach a `jmp`
stub in both builds, and the function the stub jumps to is compared as a
whole. The comment block of a stub hook is generated in full: the first
caller that hits, the stub between the injection markers, and the whole
function it jumps to. Callers inside the Denuvo section call the moved body
directly and never pass the stub, so a stub hook sees only the main
section's calls.

With `--write`, every `OK` script (and every name passed to `--accept`) gets
its `ORIGINAL CODE` comment block regenerated from the new exe, with the same
number of instructions before, inside and after the injection markers, and
the `// <instruction>` comment above each `reassemble(NAME+off)` gets the new
addresses. AOB patterns and code are never changed; the report lists what to
fix by hand. The block's lines are formatted like AOBMaker's (Iced's NASM
formatter, `CrimsonDesert.exe+<rva>` for addresses, `// signed:` on negative
immediates); the report says how many lines of the old blocks this
reproduces from the old exe.

The table is backed up to `out/ce-backup/` before it is written, and the
report goes to `out/ce_aob_report.txt`.

Usage (the disassembler is a one-off package):
    uv run --with iced-x86 python scripts/update_ce_aob.py
        --ct "D:/Github/My-Cheat-Tables/Crimson Desert Enhanced/CrimsonDesert.CT"
        --old-exe "<backup>/<old>/bin64/CrimsonDesert.exe"
        [--new-exe PATH | --game-dir PATH] [--write] [--accept NAME ...]
"""

from __future__ import annotations

import argparse
import datetime as _dt
import difflib
import os
import re
import struct
import sys
from bisect import bisect_right
from pathlib import Path

try:
    import iced_x86 as ice
except ImportError:
    sys.exit("iced-x86 is missing: run this script with `uv run --with iced-x86 python ...`")

MODULE = "CrimsonDesert.exe"
CONTEXT = 16
SCN_EXECUTE = 0x20000000
RELOC_BELOW = 0x10000
RELOC_ABOVE = 0x200000
OK_CONTEXT = 0.75

# The `// signed:` reading AOBMaker appends (its SignedImmediateAnnotator): a
# negative immediate, unless the instruction treats it as a mask or a shift
# count, and for a full-width immediate only when it is small. A sign-extended
# short encoding always qualifies.
IMM_PLAIN = {ice.OpKind.IMMEDIATE8: 8, ice.OpKind.IMMEDIATE16: 16,
             ice.OpKind.IMMEDIATE32: 32, ice.OpKind.IMMEDIATE64: 64}
IMM_SHORT = {ice.OpKind.IMMEDIATE8TO16: 16, ice.OpKind.IMMEDIATE8TO32: 32,
             ice.OpKind.IMMEDIATE8TO64: 64, ice.OpKind.IMMEDIATE32TO64: 64}
SIGNED_SMALL = 0x8000
BITWISE = {getattr(ice.Mnemonic, n) for n in (
    "AND", "OR", "XOR", "TEST", "NOT", "SHL", "SHR", "SAR", "ROL", "ROR",
    "RCL", "RCR", "SHLD", "SHRD", "BT", "BTS", "BTR", "BTC")}


def signed_reading(ins) -> int | None:
    if ins.mnemonic in BITWISE:
        return None
    for i in range(ins.op_count):
        k = ins.op_kind(i)
        bits = IMM_PLAIN.get(k) or IMM_SHORT.get(k)
        if bits:
            v = ins.immediate(i) & ((1 << bits) - 1)
            v = v - (1 << bits) if v >> (bits - 1) else v
            if v >= 0 or (k in IMM_PLAIN and bits > 8 and v <= -SIGNED_SMALL):
                return None
            return v
    return None


# --------------------------------------------------------------------- PE

class Image:
    """One exe read from disk: sections, executable ranges, `.pdata` starts."""

    def __init__(self, path: Path):
        self.path = path
        d = self.data = path.read_bytes()
        e = struct.unpack_from("<I", d, 0x3C)[0]
        nsec = struct.unpack_from("<H", d, e + 6)[0]
        opt_size = struct.unpack_from("<H", d, e + 20)[0]
        opt = e + 24
        self.base = struct.unpack_from("<Q", d, opt + 24)[0]
        self.size = struct.unpack_from("<I", d, opt + 56)[0]
        self.sections = []
        for i in range(nsec):
            o = opt + opt_size + 40 * i
            vsize, va, rsize, raw = struct.unpack_from("<IIII", d, o + 8)
            flags = struct.unpack_from("<I", d, o + 36)[0]
            self.sections.append((va, max(vsize, rsize), raw, rsize, flags))
        self.exec = [(va, raw, rsize) for va, _, raw, rsize, fl in self.sections if fl & SCN_EXECUTE]
        exc_rva, exc_size = struct.unpack_from("<II", d, opt + 112 + 8 * 3)
        self.func_starts: list[int] = []
        o = self.off(exc_rva) if exc_size else None
        if o is not None:
            self.func_starts = sorted(
                struct.unpack_from("<I", d, o + 12 * i)[0] for i in range(exc_size // 12))

    def off(self, rva: int) -> int | None:
        for va, vsz, raw, rsize, _ in self.sections:
            if va <= rva < va + vsz and rva - va < rsize:
                return raw + rva - va
        return None

    def read(self, rva: int, n: int) -> bytes:
        o = self.off(rva)
        return b"" if o is None else self.data[o:o + n]

    def section_of(self, rva: int) -> int:
        for i, (va, raw, rsize) in enumerate(self.exec):
            if va <= rva < va + rsize:
                return i
        return -1

    def scan(self, rx: re.Pattern, lo: int = 0, hi: int = 1 << 40, limit: int = 50) -> list[int]:
        hits = []
        for va, raw, rsize in self.exec:
            a, b = max(lo, va), min(hi, va + rsize)
            if a >= b:
                continue
            for m in rx.finditer(self.data, raw + a - va, raw + b - va):
                hits.append(va + m.start() - raw)
                if len(hits) >= limit:
                    return hits
        return hits


def aob_regex(pattern: str) -> re.Pattern:
    out = b""
    for t in pattern.split():
        out += b"." if "?" in t else re.escape(bytes([int(t, 16)]))
    return re.compile(out, re.S)


# ----------------------------------------------------------- disassembly

_FMT = ice.Formatter(ice.FormatterSyntax.NASM)
_FMT.hex_prefix = ""
_FMT.hex_suffix = ""
_FMT.uppercase_hex = True
_FMT.add_leading_zero_to_hex_numbers = True
_FMT.space_after_operand_separator = False


class Ins:
    __slots__ = ("rva", "raw", "text", "shape", "mask")

    def __init__(self, img: Image, ins, raw: bytes, co):
        self.rva = ins.ip - img.base
        self.raw = raw
        text = _FMT.format(ins)

        def sym(m: re.Match) -> str:
            v = int(m.group(0), 16)
            if img.base <= v < img.base + img.size:
                return f"{MODULE}+{v - img.base:X}"
            return m.group(0)

        text = re.sub(r"\b[0-9A-F]{9,16}\b", sym, text)
        v = signed_reading(ins)
        if v is not None and str(v) not in text:
            text += f"  // signed:{v}"
        self.text = text
        # What has to stay the same across builds: the text with code and data
        # addresses masked, and the bytes with their displacements masked.
        relative = ins.is_ip_rel_memory_operand or any(
            ins.op_kind(i) in (ice.OpKind.NEAR_BRANCH64, ice.OpKind.NEAR_BRANCH32, ice.OpKind.NEAR_BRANCH16)
            for i in range(ins.op_count))
        self.shape = re.sub(re.escape(MODULE) + r"\+[0-9A-F]+", "@", text) if relative else text
        mask = [True] * len(raw)
        if relative:
            if co.has_displacement and ins.is_ip_rel_memory_operand:
                for k in range(co.displacement_offset, co.displacement_offset + co.displacement_size):
                    mask[k] = False
            if co.has_immediate and not ins.is_ip_rel_memory_operand:
                for k in range(co.immediate_offset, co.immediate_offset + co.immediate_size):
                    mask[k] = False
        self.mask = mask

    @property
    def end(self) -> int:
        return self.rva + len(self.raw)

    def line(self) -> str:
        hexb = " ".join(f"{b:02X}" for b in self.raw)
        return f"{MODULE}+{self.rva:X}: {hexb:<35}- {self.text}"


def decode(img: Image, rva: int, count: int | None = None, until: int | None = None) -> list[Ins]:
    """Instructions from `rva`: `count` of them, or up to (not past) `until`."""
    n = 16 * (count or 0) + 16 if until is None else until - rva + 16
    buf = img.read(rva, n)
    dec = ice.Decoder(64, buf, ip=img.base + rva)
    out: list[Ins] = []
    for ins in dec:
        if ins.code == ice.Code.INVALID:
            break
        o = ins.ip - img.base - rva
        if until is not None and rva + o >= until:
            break
        out.append(Ins(img, ins, buf[o:o + ins.len], dec.get_constant_offsets(ins)))
        if count is not None and len(out) >= count:
            break
    return out


def before(img: Image, point: int, n: int) -> tuple[list[Ins], bool]:
    """The `n` instructions ending at `point`. Decodes forward from a `.pdata`
    function start; without one, from the nearest byte that lands on `point`.
    The flag says the second, which can split an instruction in data."""
    if n == 0:
        return [], False
    i = bisect_right(img.func_starts, point)
    tries = 0
    while i > 0 and tries < 64:
        i -= 1
        start = img.func_starts[i]
        if point - start > 0x40000:
            break
        tries += 1
        seq = decode(img, start, until=point)
        if seq and seq[-1].end == point and len(seq) >= n:
            return seq[-n:], False
    for back in range(n * 3, n * 15 + 1):
        seq = decode(img, point - back, until=point)
        if seq and seq[-1].end == point and len(seq) >= n:
            return seq[-n:], True
    return [], True


def similarity(a: list[Ins], b: list[Ins]) -> float:
    return difflib.SequenceMatcher(None, [x.shape for x in a], [x.shape for x in b], autojunk=False).ratio()


def window(img: Image, point: int) -> list[Ins]:
    return before(img, point, CONTEXT)[0] + decode(img, point, CONTEXT)


def masked_pattern(seq: list[Ins]) -> bytes:
    rx = b""
    for ins in seq:
        for b, keep in zip(ins.raw, ins.mask):
            rx += re.escape(bytes([b])) if keep else b"."
    return rx


def suggest_aob(img: Image, point: int) -> str | None:
    seq = decode(img, point, 24)
    toks: list[str] = []
    for ins in seq:
        toks += [f"{b:02X}" if keep else "??" for b, keep in zip(ins.raw, ins.mask)]
        if len(toks) >= 8 and len(img.scan(aob_regex(" ".join(toks)), limit=2)) == 1:
            return " ".join(toks)
        if len(toks) > 64:
            break
    return None


# --------------------------------------------------------------- the CT

class Aob:
    def __init__(self, script: "Script", name: str, pattern: str, call_at: int | None = None):
        self.script, self.name, self.pattern = script, name, pattern
        self.call_at = call_at              # stub hook: offset of the call in the caller AOB
        self.old_call: int | None = None
        self.new_call: int | None = None
        self.offsets: set[int] = set()      # instruction starts the script relies on
        self.ends: set[int] = set()         # byte ends readmem relies on
        self.db: bytes | None = None
        self.status = ""
        self.notes: list[str] = []
        self.old_pt: int | None = None
        self.new_pt: int | None = None
        self.block = None


class Script:
    def __init__(self, desc: str, start: int, end: int, body: str):
        self.desc, self.start, self.end, self.body = desc, start, end, body
        self.aobs: list[Aob] = []
        self.blocks: list[re.Match] = []


STUB_HOOK_RX = re.compile(r"local hook\s*=\s*'(\w+)'\s*\r?\n\s*local callers\s*=\s*\{(.*?)\r?\n\s*\}", re.S)
CALLER_RX = re.compile(r"\{\s*'([0-9A-Fa-f? ]+?)'\s*,\s*0x([0-9A-Fa-f]+)\s*\}")
BLOCK_RX = re.compile(r"\{\s*\r?\n// ORIGINAL CODE - INJECTION POINT: "
                      + re.escape(MODULE) + r"\+([0-9A-F]+)\r?\n.*?\r?\n\}", re.S)
LINE_RX = re.compile(r"^" + re.escape(MODULE) + r"\+([0-9A-F]+): ((?:[0-9A-F]{2} )+)", re.M)


def parse_ct(text: str) -> list[Script]:
    scripts = []
    descs = [(m.start(), m.group(1)) for m in re.finditer(r"<Description>\"?(.*?)\"?</Description>", text)]
    for m in re.finditer(r"<AssemblerScript[^>]*>(.*?)</AssemblerScript>", text, re.S):
        desc = ""
        for pos, d in descs:
            if pos > m.start():
                break
            desc = d
        sc = Script(desc, m.start(1), m.end(1), m.group(1))
        for a in re.finditer(r"aobscanmodule\(\s*(\w+)\s*,\s*\$process\s*,\s*([0-9A-Fa-f? ]+?)\s*\)", sc.body):
            sc.aobs.append(Aob(sc, a.group(1), a.group(2)))
        for h in STUB_HOOK_RX.finditer(sc.body):
            for c in CALLER_RX.finditer(h.group(2)):
                sc.aobs.append(Aob(sc, h.group(1), c.group(1), int(c.group(2), 16)))
        for aob in sc.aobs:
            n = re.escape(aob.name)
            for r in re.finditer(r"readmem\(\s*" + n + r"(?:\+([0-9A-Fa-f]+))?\s*,\s*\$([0-9A-Fa-f]+)\s*\)", sc.body):
                off = int(r.group(1) or "0", 16)
                aob.offsets.add(off)
                aob.ends.add(off + int(r.group(2), 16))
            for r in re.finditer(r"reassemble\(\s*" + n + r"(?:\+([0-9A-Fa-f]+))?\s*\)", sc.body):
                aob.offsets.add(int(r.group(1) or "0", 16))
            d = re.search(r"^\s*" + n + r":\s*\r?\n\s*db ((?:[0-9A-Fa-f]{2}\s*)+)$", sc.body, re.M)
            if d:
                aob.db = bytes.fromhex(d.group(1))
        sc.blocks = list(BLOCK_RX.finditer(sc.body))
        if sc.aobs:
            scripts.append(sc)
    return scripts


def assign_blocks(sc: Script) -> None:
    for i, aob in enumerate(sc.aobs):
        same = [b for b in sc.blocks if aob.old_pt is not None and int(b.group(1), 16) == aob.old_pt]
        if same:
            aob.block = same[0]
        elif len(sc.blocks) == len(sc.aobs):
            aob.block = sc.blocks[i]
        elif len({a.name for a in sc.aobs}) == 1 and sc.blocks:
            aob.block = sc.blocks[0]


# ------------------------------------------------------------- analysis

def region(img: Image, pt: int, aob: Aob) -> list[Ins]:
    span = max(aob.ends | {o + 1 for o in aob.offsets} | {len(aob.db or b"")} | {1})
    return decode(img, pt, until=pt + span)


def compare_region(old: Image, new: Image, aob: Aob) -> list[str]:
    """What breaks the script's overwritten bytes at the new point."""
    return region_diff(old, new, aob, aob.new_pt)


def region_diff(old: Image, new: Image, aob: Aob, new_pt: int) -> list[str]:
    problems = []
    o_seq = region(old, aob.old_pt, aob)
    n_seq = region(new, new_pt, aob)
    o_starts = {i.rva - aob.old_pt for i in o_seq}
    n_starts = {i.rva - new_pt for i in n_seq}
    o_ends = {i.end - aob.old_pt for i in o_seq}
    n_ends = {i.end - new_pt for i in n_seq}
    for off in sorted(aob.offsets):
        if off in o_starts and off not in n_starts:
            problems.append(f"+{off:X} is no longer an instruction start")
    for end in sorted(aob.ends):
        if end in o_ends and end not in n_ends:
            problems.append(f"readmem end +{end:X} now splits an instruction")
    for a, b in zip(o_seq, n_seq):
        if a.shape != b.shape:
            problems.append(f"+{a.rva - aob.old_pt:X}: `{a.text}` -> `{b.text}`")
    if aob.db is not None and new.read(new_pt, len(aob.db)) != aob.db:
        problems.append(f"`db {aob.db.hex(' ').upper()}` restores bytes that differ: "
                        f"{new.read(new_pt, len(aob.db)).hex(' ').upper()}")
    return problems


def relocate(old: Image, new: Image, pt: int, near: bool) -> list[tuple[float, int]]:
    """Candidate new points for the old point `pt`, best context first. `near`
    limits the search to just below and above it; otherwise the whole exe is
    searched."""
    ref = window(old, pt)
    k = next((i for i, x in enumerate(ref) if x.rva == pt), 0)
    lo, hi = (pt - RELOC_BELOW, pt + RELOC_ABOVE) if near else (0, 1 << 40)
    cands: set[int] = set()
    for s in range(max(0, k - 8), min(len(ref) - 4, k + 8) + 1):
        piece = ref[s:s + 4]
        rx = re.compile(masked_pattern(piece), re.S)
        for hit in new.scan(rx, lo, hi, limit=30):
            cands.add(hit + pt - piece[0].rva)
    scored = sorted(((similarity(ref, window(new, c)), c) for c in cands), reverse=True)
    return [x for x in scored if x[0] >= 0.5][:3]


def stub_of(img: Image, call: int) -> int | None:
    """The `jmp` stub a `call` at `call` reaches, or None."""
    b = img.read(call, 5)
    if len(b) != 5 or b[0] != 0xE8:
        return None
    stub = call + 5 + struct.unpack("<i", b[1:])[0]
    return stub if img.read(stub, 1) == b"\xE9" else None


def jmp_target(img: Image, stub: int) -> int:
    return stub + 5 + struct.unpack("<i", img.read(stub + 1, 4))[0]


def function_body(img: Image, rva: int, limit: int = 400) -> list[Ins]:
    """A function's instructions up to the `int3` padding after it."""
    seq = decode(img, rva, until=rva + 0x1000)
    for i, ins in enumerate(seq):
        if ins.raw == b"\xCC":
            return seq[:i]
    return seq[:limit]


def analyse_stub(old: Image, new: Image, aob: Aob) -> None:
    rx = aob_regex(aob.pattern)
    oh, nh = old.scan(rx, limit=5), new.scan(rx, limit=5)
    if not oh or stub_of(old, oh[0] + aob.call_at) is None:
        aob.status = "BROKEN"
        aob.notes.append("caller: no hit in the old exe, or its call there does not reach a jmp stub")
        return
    aob.old_call = oh[0] + aob.call_at
    aob.old_pt = stub_of(old, aob.old_call)
    if len(oh) > 1:
        aob.notes.append(f"caller: old exe has {len(oh)} hits as well")
    if not nh:
        aob.status = "MISSING"
        found = relocate(old, new, aob.old_call, near=True) or relocate(old, new, aob.old_call, near=False)
        for score, c in found:
            ok = stub_of(new, c) is not None
            sug = suggest_aob(new, c)
            aob.notes.append(f"caller candidate +{c:X} ({c - aob.old_call:+X}), context {score:.0%}"
                             + ("" if ok else ", does not call a jmp stub")
                             + (f"; unique AOB with the call at +0: {sug}" if sug and ok else ""))
        if not found:
            aob.notes.append("no caller candidate found")
        return
    aob.new_call = nh[0] + aob.call_at
    aob.new_pt = stub_of(new, aob.new_call)
    if aob.new_pt is None:
        aob.status = "CHECK"
        aob.notes.append(f"caller +{aob.new_call:X}: the call no longer reaches a jmp stub")
        return
    ctx = similarity(window(old, aob.old_call), window(new, aob.new_call))
    fo, fn = jmp_target(old, aob.old_pt), jmp_target(new, aob.new_pt)
    fsim = similarity(function_body(old, fo), function_body(new, fn))
    aob.notes.append(f"caller +{aob.old_call:X} -> +{aob.new_call:X}, context {ctx:.0%}")
    aob.notes.append(f"stub +{aob.old_pt:X} -> +{aob.new_pt:X} ({aob.new_pt - aob.old_pt:+X}); "
                     f"function +{fo:X} -> +{fn:X}, {fsim:.0%} the same")
    problems = region_diff(old, new, aob, aob.new_pt)
    aob.notes += problems
    if len(nh) > 1:
        aob.status = "MULTI"
        aob.notes.append(f"caller: {len(nh)} hits: {', '.join(f'+{h:X}' for h in nh)}; the script takes the first")
    elif problems or ctx < OK_CONTEXT or fsim < OK_CONTEXT:
        aob.status = "CHECK"
    else:
        aob.status = "OK"


def analyse(old: Image, new: Image, aob: Aob) -> None:
    if aob.call_at is not None:
        analyse_stub(old, new, aob)
        return
    rx = aob_regex(aob.pattern)
    oh, nh = old.scan(rx, limit=5), new.scan(rx, limit=5)
    blk_pt = int(aob.block.group(1), 16) if aob.block else None
    aob.old_pt = oh[0] if oh else None
    if not oh and len(nh) == 1 and blk_pt == nh[0]:
        aob.status = "UPDATED"
        aob.new_pt = nh[0]
        aob.notes.append(f"one hit in the new exe only (+{nh[0]:X}): the AOB was already changed for the new build")
        return
    if not oh:
        aob.status = "BROKEN"
        aob.notes.append(f"no hit in the old exe either; new exe hits: {', '.join(f'+{h:X}' for h in nh) or 'none'}")
        return
    if len(oh) > 1:
        aob.notes.append(f"old exe has {len(oh)} hits as well")
    if old.section_of(aob.old_pt) > 0:
        aob.notes.append("in the second executable section: code there moves and Denuvo rewrites parts of it between builds")
    if nh:
        aob.new_pt = nh[0]
        problems = compare_region(old, new, aob)
        ctx = similarity(window(old, aob.old_pt), window(new, aob.new_pt))
        aob.notes.append(f"+{aob.old_pt:X} -> +{aob.new_pt:X} ({aob.new_pt - aob.old_pt:+X}), context {ctx:.0%}")
        aob.notes += problems
        if len(nh) > 1:
            aob.status = "MULTI"
            aob.notes.append(f"{len(nh)} hits: {', '.join(f'+{h:X}' for h in nh)}; CE takes the first")
        elif problems or ctx < OK_CONTEXT or old.section_of(aob.old_pt) > 0:
            aob.status = "CHECK"
        else:
            aob.status = "OK"
    else:
        aob.status = "MISSING"
        found = relocate(old, new, aob.old_pt, near=old.section_of(aob.old_pt) == 0)
        if not found:
            found = relocate(old, new, aob.old_pt, near=False)
        for score, c in found:
            sug = suggest_aob(new, c)
            aob.notes.append(f"candidate +{c:X} ({c - aob.old_pt:+X}), context {score:.0%}"
                             + (f"; unique AOB: {sug}" if sug else ""))
        if not found:
            aob.notes.append("no candidate found")
        else:
            best = found[0][1]
            aob.notes += [f"  {d}" for d in region_diff(old, new, aob, best)] or [
                "  the overwritten instructions are the same at the best candidate"]


# ------------------------------------------------------------- rewriting

def block_counts(block_text: str) -> tuple[int, int, int]:
    b = i = a = 0
    state = 0
    for ln in block_text.splitlines():
        if LINE_RX.match(ln):
            if state == 0:
                b += 1
            elif state == 1:
                i += 1
            else:
                a += 1
        elif "INJECTING HERE" in ln:
            state = 1
        elif "DONE INJECTING" in ln:
            state = 2
    return b, i, a


def shape_of(img: Image, rva: int, raw: bytes) -> str | None:
    dec = ice.Decoder(64, raw, ip=img.base + rva)
    ins = dec.decode()
    if ins.code == ice.Code.INVALID or ins.len != len(raw):
        return None
    return Ins(img, ins, raw, dec.get_constant_offsets(ins)).shape


def marked_line(img: Image, old_line: str, ins: Ins) -> str:
    """A line between the INJECTING markers. CE wrote it, in CE's own syntax
    (`je X`, `[rax+08]`), so it keeps its text and moves its addresses when the
    instruction is the same; otherwise it is written like the other lines."""
    m = LINE_RX.match(old_line)
    head, _, text = old_line.partition(" - ")
    old_raw = bytes.fromhex(m.group(2))
    if not text or shape_of(img, int(m.group(1), 16), old_raw) != ins.shape:
        return ins.line()
    new_addrs = re.findall(re.escape(MODULE) + r"\+[0-9A-F]+", ins.text)
    old_addrs = re.findall(re.escape(MODULE) + r"\+[0-9A-F]+", text)
    if len(new_addrs) != len(old_addrs):
        return ins.line()
    it = iter(new_addrs)
    text = re.sub(re.escape(MODULE) + r"\+[0-9A-F]+", lambda _: next(it), text)
    hexb = " ".join(f"{b:02X}" for b in ins.raw)
    return f"{MODULE}+{ins.rva:X}: {hexb:<35}- {text}"


def render_block(img: Image, block_text: str, point: int) -> tuple[str, bool]:
    """`block_text` with its header and instruction lines regenerated at `point`;
    every other line (markers, blank lines, limit notes) kept in place."""
    nb, ni, na = block_counts(block_text)
    pre, approx = before(img, point, nb)
    post = decode(img, point, ni + na)
    lines = pre + post
    if len(pre) != nb or len(post) != ni + na:
        raise ValueError(f"decoded {len(pre)}+{len(post)} instructions, need {nb}+{ni + na}")
    nl = "\r\n" if "\r\n" in block_text else "\n"
    out, it, marked = [], iter(lines), False
    for ln in block_text.split(nl):
        if ln.startswith("// ORIGINAL CODE - INJECTION POINT:"):
            ln = f"// ORIGINAL CODE - INJECTION POINT: {MODULE}+{point:X}"
        elif "INJECTING HERE" in ln:
            marked = True
        elif "DONE INJECTING" in ln:
            marked = False
        elif LINE_RX.match(ln):
            ins = next(it)
            ln = marked_line(img, ln.rstrip(), ins) if marked else xml_escape(ins.line())
        out.append(ln)
    return nl.join(out), approx


STUB_BEFORE, STUB_AFTER = 8, 3


def render_stub_block(img: Image, block_text: str, call: int, stub: int) -> str:
    """The whole comment block of a stub hook: the caller, the stub between the
    injection markers, and the function the stub jumps to."""
    nl = "\r\n" if "\r\n" in block_text else "\n"
    pre, _ = before(img, call, STUB_BEFORE)
    target = jmp_target(img, stub)
    out = ["{", f"// ORIGINAL CODE - INJECTION POINT: {MODULE}+{stub:X}", "",
           "// A caller (the first AOB in the script's callers list); its call goes to the stub."]
    out += [xml_escape(i.line()) for i in pre + decode(img, call, 1 + STUB_AFTER)]
    out += ["", "// The stub in the main code section: a jmp into the Denuvo section,",
            "// followed by filler bytes that differ in every build.",
            "// ---------- INJECTING HERE ----------",
            xml_escape(decode(img, stub, 1)[0].line()),
            "// ---------- DONE INJECTING  ----------", "",
            "// The function it jumps to. Callers inside the Denuvo section call it directly."]
    out += [xml_escape(i.line()) for i in function_body(img, target)]
    out.append("}")
    return nl.join(out)


def xml_escape(s: str) -> str:
    return s.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")


def format_fidelity(old: Image, aob: Aob) -> tuple[int, int] | None:
    """Lines of the existing block reproduced from the old exe, when the block
    belongs to the old build."""
    if (aob.call_at is not None or not aob.block or aob.old_pt is None
            or int(aob.block.group(1), 16) != aob.old_pt):
        return None
    text = aob.block.group(0)
    if any(old.read(int(a, 16), len(bytes.fromhex(b))) != bytes.fromhex(b)
           for a, b in LINE_RX.findall(text)):
        return None
    try:
        regen, _ = render_block(old, text, aob.old_pt)
    except ValueError:
        return None
    a = [ln for ln in text.splitlines() if LINE_RX.match(ln)]
    b = [ln for ln in regen.splitlines() if LINE_RX.match(ln)]
    return sum(x.rstrip() == y.rstrip() for x, y in zip(a, b)), len(a)


def rewrite_reassemble_comments(body: str, new: Image, aob: Aob) -> str:
    """The `// <instruction>` line above each `reassemble(NAME+off)` keeps its
    wording; only its `CrimsonDesert.exe+<rva>` addresses move to the new build."""
    rx = re.compile(r"^([ \t]*//[^\r\n]*)(\r?\n[ \t]*reassemble\(\s*" + re.escape(aob.name)
                    + r"(?:\+([0-9A-Fa-f]+))?\s*\))", re.M)

    def fix(m: re.Match) -> str:
        off = int(m.group(3) or "0", 16)
        ins = decode(new, aob.new_pt + off, 1)
        new_addrs = re.findall(re.escape(MODULE) + r"\+[0-9A-F]+", ins[0].text) if ins else []
        old_addrs = re.findall(re.escape(MODULE) + r"\+[0-9A-F]+", m.group(1))
        if not old_addrs or len(old_addrs) != len(new_addrs):
            return m.group(0)
        it = iter(new_addrs)
        return re.sub(re.escape(MODULE) + r"\+[0-9A-F]+", lambda _: next(it), m.group(1)) + m.group(2)

    return rx.sub(fix, body)


# ------------------------------------------------------------------ main

def find_new_exe(args) -> Path:
    if args.new_exe:
        return Path(args.new_exe)
    roots = [args.game_dir] if args.game_dir else []
    env = os.environ.get("CRIMSON_GAME_ROOT")
    roots += ([env] if env else [])
    try:
        sys.path.insert(0, str(Path(__file__).parent))
        from gamedata_layout import GAME_DIR_CANDIDATES
        roots += GAME_DIR_CANDIDATES
    except Exception:
        pass
    for r in roots:
        p = Path(r) / "bin64" / MODULE
        if p.is_file():
            return p
    sys.exit("New exe not found. Pass --new-exe or --game-dir, or set CRIMSON_GAME_ROOT.")


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--ct", required=True, help="path to CrimsonDesert.CT")
    ap.add_argument("--old-exe", required=True, help="CrimsonDesert.exe of the build the table was written for")
    ap.add_argument("--new-exe", help="CrimsonDesert.exe of the new build (default: the install's bin64)")
    ap.add_argument("--game-dir", help="install path, to find the new exe")
    ap.add_argument("--out", default="out", help="folder for the report and the backup (default: out)")
    ap.add_argument("--write", action="store_true", help="rewrite the comments of OK and accepted scripts")
    ap.add_argument("--accept", nargs="*", default=[], metavar="NAME",
                    help="AOB names to rewrite even when not OK, after checking them by hand")
    args = ap.parse_args()

    ct_path = Path(args.ct)
    raw = ct_path.read_bytes()
    text = raw.decode("utf-8")
    old, new = Image(Path(args.old_exe)), Image(find_new_exe(args))
    scripts = parse_ct(text)

    report = [f"CE table AOB check  {_dt.datetime.now():%Y-%m-%d %H:%M}",
              f"table : {ct_path}", f"old   : {old.path}", f"new   : {new.path}",
              f"pdata : {len(old.func_starts)} / {len(new.func_starts)} function entries", ""]
    fid_same = fid_all = 0
    counts: dict[str, int] = {}
    for sc in scripts:
        for aob in sc.aobs:
            rx = aob_regex(aob.pattern)
            oh = old.scan(rx, limit=1)
            aob.old_pt = oh[0] if oh else None
            if oh and aob.call_at is not None:
                aob.old_pt = stub_of(old, oh[0] + aob.call_at)
        assign_blocks(sc)
        for aob in sc.aobs:
            analyse(old, new, aob)
            counts[aob.status] = counts.get(aob.status, 0) + 1
            f = format_fidelity(old, aob)
            if f:
                fid_same += f[0]
                fid_all += f[1]
            if aob.block is None:
                aob.notes.append("no ORIGINAL CODE comment")
            elif f is None:
                pt = int(aob.block.group(1), 16)
                if pt == aob.new_pt and all(new.read(int(a, 16), len(bytes.fromhex(b))) == bytes.fromhex(b)
                                            for a, b in LINE_RX.findall(aob.block.group(0))):
                    aob.notes.append("comment already matches the new build")
                else:
                    aob.notes.append(f"comment is from neither build (its point is +{aob.block.group(1)})")
            report.append(f"[{aob.status:7}] {aob.name}  ({sc.desc})")
            report += [f"          {n}" for n in aob.notes]

    report.append("")
    report.append("summary: " + ", ".join(f"{k} {v}" for k, v in sorted(counts.items())))
    if fid_all:
        report.append(f"format check: {fid_same}/{fid_all} comment lines of the old build "
                      f"regenerated identically from the old exe")

    written = []
    if args.write:
        body_new = text
        for sc in reversed(scripts):
            body = sc.body
            for aob in sc.aobs:
                if aob.new_pt is None or not (aob.status == "OK" or aob.name in args.accept):
                    continue
                if aob.name in written:
                    continue
                if aob.block is not None and aob.call_at is not None:
                    target = next((b for b in BLOCK_RX.finditer(body) if b.group(0) == aob.block.group(0)), None)
                    if target is None:
                        continue
                    new_blk = render_stub_block(new, target.group(0), aob.new_call, aob.new_pt)
                    body = body[:target.start()] + new_blk + body[target.end():]
                elif aob.block is not None:
                    target = next((b for b in BLOCK_RX.finditer(body) if b.group(0) == aob.block.group(0)), None)
                    if target is None:
                        continue
                    try:
                        new_blk, approx = render_block(new, target.group(0), aob.new_pt)
                    except ValueError as e:
                        report.append(f"[!] {aob.name}: comment not rewritten: {e}")
                        continue
                    body = body[:target.start()] + new_blk + body[target.end():]
                    if approx:
                        report.append(f"[!] {aob.name}: no .pdata start; the lines above the point were aligned by search")
                body = rewrite_reassemble_comments(body, new, aob)
                written.append(aob.name)
            body_new = body_new[:sc.start] + body + body_new[sc.end:]
        if body_new != text:
            out_dir = Path(args.out)
            backup_dir = out_dir / "ce-backup"
            backup_dir.mkdir(parents=True, exist_ok=True)
            backup = backup_dir / f"{ct_path.stem}.{_dt.datetime.now():%Y%m%d-%H%M%S}{ct_path.suffix}"
            backup.write_bytes(raw)
            ct_path.write_bytes(body_new.encode("utf-8"))
            report.append(f"rewrote the comments of {len(written)} AOB(s): {', '.join(written)}")
            report.append(f"backup: {backup}")
        else:
            report.append("nothing to rewrite")

    out_dir = Path(args.out)
    out_dir.mkdir(exist_ok=True)
    (out_dir / "ce_aob_report.txt").write_text("\n".join(report) + "\n", encoding="utf-8")
    print("\n".join(report))


if __name__ == "__main__":
    main()
