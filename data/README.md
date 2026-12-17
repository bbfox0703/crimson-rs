# data/

Bundled inputs that travel with the repo so the iteminfo export pipeline runs out of the box on any machine that has a Crimson Desert install.

| File | What it is | Source | Size |
|---|---|---|---|
| `keys.txt` | Current-version Crimson Desert itemKey list (one decimal key per line, in in-game order). Tracks the latest game patch — currently **2.07.03** with 7,073 keys (the 2.07.02 keys, same order), the base segment of the running game's item key array. Equal, order included, to the base `iteminfo.staticinfoheader`. Same content as `keys-2.07.03.txt` and `keys-2.07.02.txt`. The array has 24-byte elements in 2.05 and 48-byte elements from 2.06; see `scripts/CLAUDE.md`. | Read from `CrimsonDesert.exe` memory (see Generation below) | ~61 KB |
| `keys-2.07.03.txt`, `keys-2.07.03-dlc_01.txt` | The 2.07.03 base (7,073) and DLC-only (1,296) segments, identical to the 2.07.02 files. Written by `scripts/dump_item_keys.py` with the game running; the array ended at its owner's count (8,369) and equalled the headers' base + DLC order. | Read from the running 2.07.03 game, 2026-12-17 | ~61 KB / ~11 KB |
| `keys-2.07.02.txt`, `keys-2.07.02-dlc_01.txt` | The 2.07.02 base (7,073) and DLC-only (1,296) segments: the 2.07.01 lists plus five base keys at rows 1,171–1,175 (1007082–1007086) and one DLC-only key (1007081). Written by `scripts/dump_item_keys.py` at the title screen; the array ended at its owner's count (8,369) and equalled the headers' base + DLC order. | Read from the running 2.07.02 game, 2026-12-17 | ~61 KB / ~11 KB |
| `keys-2.07.01.txt`, `keys-2.07.01-dlc_01.txt` | The 2.07.01 base (7,068) and DLC-only (1,295) segments, identical to the 2.07 files. Written by `scripts/dump_item_keys.py`, which read the running game's array with `ReadProcessMemory`, ended it at its owner's count (8,363) and found it equal to the headers' base + DLC order. The CE dump taken the same day held the same 8,363 keys and two garbage lines. | Read from the running 2.07.01 game, 2026-12-11 | ~61 KB / ~11 KB |
| `keys-2.07.txt`, `keys-2.07-dlc_01.txt` | The 2.07 base (7,068) and DLC-only (1,295) segments. Same base keys as 2.06.01 with rows 2,183–2,365 and 2,805–2,814 reordered; the DLC segment is 2.06.01's minus 16 keys. Split from the CE dump, whose first 8,363 keys equal the headers' base + DLC order; its last two lines were garbage past the array end and were cut. | CE dump of the running 2.07 game, 2026-12-11 | ~61 KB / ~11 KB |
| `keys-2.06.01.txt`, `keys-2.06.01-dlc_01.txt` | The 2.06.01 base (7,068) and DLC-only (1,311) segments. Same keys and order as the 2.06 files below. Split from the CE dump, whose first 8,379 keys equal the headers' base + DLC order; its last three lines were garbage past the array end and were cut. | CE dump of the running 2.06.01 game, 2026-12-01 | ~61 KB / ~11 KB |
| `keys-2.06.txt`, `keys-2.06-dlc_01.txt` | The 2.06 base (7,068) and DLC-only (1,311) segments, checked against the running game's 48-byte key array read with `ReadProcessMemory` on 2026-11-27: all 8,379 keys, in order. | Read from the running 2.06 game | ~61 KB / ~11 KB |
| `keys-2.05.01.txt`, `keys-2.05.01-dlc_01.txt` | The 2.05.01 base and DLC-only segments. Identical to the 2.05 files below: the 2.05.01 `iteminfo` headers hold the same keys in the same order, and `export_for_ce.py` found both 2.05 CE dumps in agreement with them. | Copied from the 2.05 dumps after checking them against the 2.05.01 headers | ~61 KB / ~11 KB |
| `keys-2.05.txt` | Snapshot of the 2.05 base segment of the in-game array. Byte-identical to `keys-2.05.01.txt`. | Read from the running 2.05 game | ~61 KB |
| `keys-2.05-dlc_01.txt` | The 1,311 keys that follow the base segment in the running 2.05 game with `dlc_01` loaded: the `iteminfo.dlc_01` rows whose keys the base lacks, in that file's order. The 244 keys the DLC overrides stay in their base slots and are not repeated. **This is the in-game order.** | Read from the running 2.05 game | ~11 KB |
| `keys-2.04.08.txt` | The 2.04.08 base `iteminfo.staticinfoheader` key column (header-derived, see `keys.txt`). Byte-identical to `keys.txt`. | `0008` `iteminfo.staticinfoheader` | ~61 KB |
| `keys-2.04.08-dlc_01.txt` | The 1,552 keys of `iteminfo.dlc_01` on 2.04.08, in file order. Identical to `keys-2.04-dlc_01.txt`. | `dlc/dlc_01/0008` `iteminfo.dlc_01.staticinfoheader` | ~13 KB |
| `keys-2.04.txt` | Snapshot dumped against the live 2.04 (2.04.03) install. Holds none of the 1,310 keys only `iteminfo.dlc_01` has, so the DLC was not loaded when it was dumped. | Frozen from the live 2.04 dump | ~61 KB |
| `keys-2.04-dlc_01.txt` | The 1,552 keys of `iteminfo.dlc_01` in file order: 1,310 new, 242 also in the base table (same `string_key`). **Not** an in-game order: where these sit in memory with the DLC loaded has not been dumped. | `dlc/dlc_01/0008` `iteminfo.dlc_01.staticinfoheader` | ~13 KB |
| `keys-2.03.txt` | Snapshot dumped against the live 2.03 install. Byte-identical to `keys.txt`; +3 items vs 2.02 (1006028–1006030), none removed. | Frozen from the live 2.03 dump | ~58 KB |
| `keys-2.02.txt` | Snapshot dumped against the live 2.02 install. Byte-identical to `keys-2.01.txt` (content-only patch, no item add/remove). | Frozen from the live 2.02 dump | ~58 KB |
| `keys-2.01.txt` | Snapshot dumped against the live 2.01 install. +3 items vs 2.00 (1005600, 1005601, 1005852), none removed; key 1000319 moved position. | Frozen from the live 2.01 dump | ~58 KB |
| `keys-2.00.txt` | Snapshot dumped against the live 2.00 install. +237 items vs 1.18, none removed. | Frozen from the live 2.00 dump | ~58 KB |
| `keys-1.18.txt` | Snapshot dumped against the live 1.18 install. +1 item vs 1.17 (key 1005446 `Demian_Greyfur_Fabric_Cloak_II`), none removed. | Frozen from the live 1.18 dump | ~56 KB |
| `keys-1.17.txt` | Snapshot dumped against the live 1.17 install. −9 items vs 1.16, none added. | Frozen from the live 1.17 dump | ~56 KB |
| `keys-1.16.txt` | Snapshot dumped against the live 1.16 install. +73 items vs 1.15, none removed. | Frozen from the live 1.16 dump | ~56 KB |
| `keys-1.15.txt` | Snapshot of the 1.15 keys file. Byte-identical to `keys-1.14.txt` (content-only patch). | Frozen from the live 1.15 dump | ~56 KB |
| `keys-1.14.txt` | Snapshot of the 1.14 keys file. Byte-identical to `keys-1.13.txt` (content-only patch). | Frozen from the live 1.14 dump | ~56 KB |
| `keys-1.13.txt` | Snapshot dumped against the live 1.13 install. +25 items vs 1.12 (+29 / −4). | Frozen from the live 1.13 dump | ~56 KB |
| `keys-1.12.txt` | Snapshot dumped against the live 1.12 install. +150 items vs 1.11. | Frozen from the live 1.12 dump | ~55 KB |
| `keys-1.11.txt` | Snapshot dumped against the live 1.11 install. +8 items vs 1.10; the frozen 1.11 baseline (was byte-identical to `keys.txt` through the 1.11 series, now superseded by the 1.12 refresh). | Frozen from the live 1.11 dump | ~54 KB |
| `keys-1.10.txt` | Snapshot dumped against the live 1.10 install. +11 items vs 1.09; the frozen 1.10 baseline (was byte-identical to `keys.txt` through the 1.10 series, now superseded by the 1.11 refresh). | Frozen from the live 1.10 dump | ~54 KB |
| `keys-1.09.txt` | Snapshot of the 1.09 keys file. Byte-identical to `keys-1.08.txt` (1.09 was a content-only patch, no item add/remove). | Frozen from the live 1.09 dump | ~54 KB |
| `keys-1.08.txt` | Snapshot dumped against the live 1.08 install. +61 items vs 1.07. | Frozen from the live 1.08 dump | ~54 KB |
| `keys-1.07.txt` | Snapshot of the 1.07 keys file. Byte-identical to `keys-1.06.txt` (1.07 didn't reorder the key list). | Frozen from the live 1.07 dump | ~53 KB |
| `keys-1.06.txt` | Snapshot of the 1.06 keys file kept for cross-version reference / saved-CE-table compatibility. | Frozen alongside the 1.07 snapshot | ~53 KB |
| `keys-1.05.01.txt` | Snapshot of the 1.05 keys file kept for cross-version reference / saved-CE-table compatibility. Do not regenerate. | Frozen from `keys.txt` before the 1.06 refresh | ~53 KB |
| `gamedata-keys-1.08/` … `gamedata-keys-2.07.03/` | Per-table key snapshots for the non-iteminfo gamedata tables the c_abi bridges read (skill, mission, quest, stage, gimmick, character, faction, store, mercenary, dye triple, niche bridges, etc.): 30 tables up to 2.05.01; from 2.06 also `faction` and `stringinfo`, plus `<table>.dlc_01.txt` for every one of them (and `iteminfo`) that the installed DLC ships, 65 files in all. One decimal `uint32` per line, in PABGH appearance order. Plays the same cross-version-diff role as `keys.txt` does for iteminfo — diff the directory trees (`diff -r data\gamedata-keys-2.02 data\gamedata-keys-2.03`) to see exactly which keys were added/removed per table. Compare *contents*, not file hashes — the dumper writes LF while committed snapshots check out as CRLF under `core.autocrlf=true`. | Generated by [`../scripts/dump_gamedata_keys.py`](../scripts/dump_gamedata_keys.py) | ~750 KB each |

## How `keys.txt` is used

Since the 2.05 DLC work, `scripts/export_for_ce.py` takes the CE item order from the game files: the base `iteminfo.staticinfoheader` rows in order (indices 0..N-1), then each DLC's `iteminfo.<dlc>` rows whose keys the base lacks, in that table's order. That is the order the running 2.05 game holds in memory, and an in-game check (DLC item 1004792 Clams at ID 7718 = 7068 + 650) confirmed it; on 2.06 the same order matched the running game's whole 48-byte key array, all 8,379 keys. `keys.txt` is now a **cross-check**: when present it is compared with the base segment, or with the whole base + DLC order if it is that long, and a mismatch is reported while the header order is still used. Since 2.06 the CE dumper writes the whole array (base + DLC, 8,379 keys) to one `keys.txt`, and `--keys` compares it with the whole order. Through 2.05.01 the dumper split the array into `keys.txt` (base) and `keys-dlc.txt` (DLC-only), and `--dlc-keys` compared the second with the DLC-only segment; that option still works on such a file, but a 2.06 dump does not need it. `--order keys` restores the older mode, in which `keys.txt` is the order and each key is anchored in the base `iteminfo.pabgb`.

The index is the *in-game item index* used by the Cheat Engine dropdown. The `output.txt` line `123:Some Name/1004899` means index 123 = key 1004899 = "Some Name"; DLC items read `7718:(DLC1)Clams/1004792`.

## How to regenerate after a game patch

The game ships an updated `iteminfo.pabgb` with each patch and may add/remove/reorder itemKeys. When that happens:

With the game running (the title screen is enough), `uv run python scripts\dump_item_keys.py --version <patch>` does steps 2–5 from outside the game: it reads the array with `ReadProcessMemory` only (no Cheat Engine), compares it with the header order, and writes `keys.txt`, `keys-<patch>.txt` and `keys-<patch>-<dlc>.txt` (the whole array also to `out\keys-dump.txt`). It takes two to three minutes, most of it two scans of the game's writable memory. The Cheat Engine route:

1. Launch the game (the title screen is enough).
2. Open Cheat Engine and attach to `CrimsonDesert.exe`.
3. Run the standalone script `D:\Github\My-Cheat-Tables\Crimson Desert Enhanced\Dump in-game item key array.CEA`
   (since 2.06; through 2.05.01 it was the **Dump in-game item key array** entry in
   `CrimsonDesert.CT` next to it).
4. Toggle `[ENABLE]` — the script AOBScans for the loaded itemKey array, then walks it
   slot-by-slot. Since 2.06 each element is 48 bytes (`+0x00` itemKey, `+0x10` / `+0x14`
   row offset / size, `+0x18` u8 table id, `+0x20` item object pointer), and the AOB is
   the first 8 keys at that stride. The base items come first, in header order, then the
   DLC's own items in `iteminfo.dlc_01` order, and the script writes **the whole array**
   (8,379 keys on 2.06) to one `keys.txt`. It cannot split base from DLC: the 6,907 base
   items that `iteminfo.dlc_01` repeats point at DLC rows, so the offsets no longer mark
   where the base segment ends. It walks until an element fails its checks (object pointer 0x40-aligned, `+0x08` pointer
   0x10-aligned, `+0x2C` zero; a null object pointer, `key == 0` / `0xFFFFFFFF` or a page fault
   also stop it), then compares that end with the count the array's owner holds
   (`[u64 data][u32 count][u32 capacity]`), and writes nothing when they differ. A stop on the
   null object pointer alone overran by three keys on 2.06.01 and two on 2.07: the heap after the
   array is not cleared. Through 2.05.01 the element was `[u32 itemKey][u32 offset][u64 pointer][u64 0]`
   (24 bytes, 2.05 and 2.05.01) or `[u32 itemKey][u32 offset]` (8 bytes, through 2.04.08);
   the offset going backwards marked the end of the base items, which went to `keys.txt`,
   and the DLC's own items went to `keys-dlc.txt`. When the AOB stops matching after a
   patch, the element layout probably changed again: it did on 2.05 and on 2.06.
5. Pass the fresh dump to the exporter (`--keys path\to\new\keys.txt`), which compares
   it with the whole base + DLC order. This file holds only the base segment, so to
   refresh it keep the dump's first N lines, N being the base `iteminfo.staticinfoheader`
   row count (7,068 on 2.07), and the next M as `keys-<patch>-dlc_01.txt`, M being the
   DLC-only row count (1,295 on 2.07). Drop anything after N + M: the exporter reports
   those lines ("the base + DLC order plus <n> more"). Before
   overwriting, consider snapshotting the outgoing version as `keys-<previous-patch>.txt`
   next to the new one (the bundled `keys-1.05.01.txt` is an example of this pattern).

The format is plain text, one decimal `uint32` per line. A clean dump has exactly N lines for N in-game items (e.g. 6,253 in 1.06 and 1.07). If the file contains trailing `4294967295` sentinels or other garbage past the real array end, `export_for_ce.py`'s anchor scanner will emit `no_anchor` fallback records for those — visible in the parser-status line — but the pipeline still produces aligned output. Cleaner is better; if you see `no_anchor > 0`, re-run the Lua or hand-trim.

## Why this is committed (the only piece of game-derived data that is)

`keys.txt` is **a list of integer ids**, not asset data — it carries no copyrighted strings, art, or text content. It's also the smallest, most stable input the pipeline needs (~54 KB and rarely changes). The same applies to the per-table dumps under `gamedata-keys-1.08/`: each file is one decimal `uint32` per line, nothing more.

By contrast everything in `out/` (`iteminfo.pabgb`, `items.jsonl`, `paloc_*.json`, `output*.txt`) IS extracted Pearl Abyss content and is gitignored — `out/` is generated each run.

## Regenerating the non-iteminfo per-table snapshots after a patch

```powershell
uv run python scripts\dump_gamedata_keys.py --version 1.09
```

Writes `data\gamedata-keys-1.09\<table>.txt` for each of the 30 PABGH-indexed tables (auto-detects four PABGH shapes: `u32cnt+(u32,u32)*`, `u16cnt+(u32,u32)*`, `u16cnt+(u16,u32)*`, `u16cnt+(u8,u32)*`). For most patches this is a near-no-op — diff the new directory against the previous one (`diff -r data\gamedata-keys-1.08 data\gamedata-keys-1.09`) to see exactly which keys Pearl Abyss added or removed per table. Useful for spotting "the patch notes said X new factions" without spinning up the bridges or reading binary.
