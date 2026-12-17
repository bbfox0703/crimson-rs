# Crimson Desert - Explorer

[![Platform](https://img.shields.io/badge/Platform-Windows%20x64-0078D4)](https://www.microsoft.com/windows)
[![License](https://img.shields.io/badge/License-MIT-green.svg)](LICENSE)
[![Built with Claude Code](https://img.shields.io/badge/Built%20with-Claude%20Code-CC785C?logo=claude)](https://claude.ai/code)
[![Game Version](https://img.shields.io/badge/Game-Crimson%20Desert%201.05%E2%80%932.07.03-D63B3B)](https://www.playcrimsondesert.com/)

> **Personal playground.** This fork is where I poke at Crimson Desert internals at my own pace; the work here isn't intended to flow back upstream. Use it as you like, but don't expect upstream PRs from this branch.

## Overview

A Rust library (with Python bindings via PyO3) that pulls together the tools I use to read, modify, and re-pack Crimson Desert game files.

Currently supports:
- Extracting and parsing `.paz` archives, plus PAPGT / PAMT / PALOC containers
- Parsing, editing, and byte-perfect roundtripping `iteminfo.pabgb` from Python
- Save-file (`save.save`) read / write — ChaCha20 + HMAC + LZ4 header, full body decoder and encoder; idempotent full-body roundtrip on every live save tested
- **35 C-ABI key resolvers** used by the save editor:
  - **Title resolvers** (PALOC hash-hop / cat-byte strip): Skill, Mission, Quest, Stage, Knowledge, QuestGauge, SubLevel, GimmickInfo, Character (+ `resolve_portrait` matcher); plus the `checksum` extern "C" wrapper.
  - **Dye / appearance gamedata**: DyeColorGroupInfo (the 109-color palette per theme, the `KnowledgeKey` that unlocks each color, and the theme's localized name), PartPrefabDyeTexturePallete, PartPrefabDyeSlot, and the **item → dye-row join** (through the item's `.prefab` and its `.pac` meshes since 2026-11-27: 909 of 917 dyeable 2.06 items, body-type armor included). The 2.01+ 12-byte slot mask is one flag per dye slot number, the save's `_dyeSlotNo` (`..._lookup_dye_slot_bits`); the fixed 3-byte `..._lookup_slot_mask` is a partial read. Details: [`docs/dye-editor-scope.md`](docs/dye-editor-scope.md).
  - **Faction gamedata** (row counts are 2.07): Faction (135, with its group and relation-group keys and the group's localized name), FactionNode (1,120, with its localized place name through the node's knowledge row), FactionSpawnData (131), FactionRelationGroup (5, with the War / BloodAlly relation between any two groups, which a faction pair without an explicit record falls back to), and each character's FactionKey from `characterinfo` (`crimson_characterinfo_lookup_faction_key` / `_faction_member_count`). The save's `_relationTypeRaw` values are documented in [`docs/c-abi-surface.md`](docs/c-abi-surface.md).
  - **Catalog / template names** (Save Editor browser surfaces; row counts are 2.07.02): Store (441), Mercenary (21), House (4), RoyalSupply (4), CraftTool (19) + CraftToolGroup (12), TriggerRegion (14), GamePlayVariable (68), GlobalGameEvent (194) + GlobalGameEventGroup (12), GameAdvice (482) + GameAdviceGroup (8), ReserveSlot (28), Region (1,014), ItemGroup (1,689).
  - Plus an `iteminfo` socket / artifact-challenge / canonical-gem advisory surface, a PAZ-layer `crimson_paz_list_npc_portraits` enumerator, and PABGH-driven `_load_from_*_with_pabgh` loaders for `stageinfo` (53,321 entries on 2.07.02) and `questinfo` (1,173) that return the in-game-authoritative key list instead of the anchor-scan path's under-count.
- **Save-handle helpers**: `list_inventory_items` and `list_character_refs` (flat enumeration of every present CharacterKey field across all blocks); `mutation_version` for snapshot staleness; a **deferred-redecode batch ABI** that suspends the per-call `decode_blocks` for bulk-mutation workflows — one decode at end of batch instead of N; typed `set_float3_field_path` / `set_float4_field_path` / `set_uint4_field_path` composite-scalar setters; `set_inline_bytes_field` + `set_scalar_field_path` / `_present` for finer-grained mutation; JSON `get_block_json` inlines dynamic-array u32/u64 contents directly.
- **Save body**: full decoder and encoder, absence markers included (the engine writes one `0x01` byte per absent dynamic array or object list; see [`docs/c-abi-surface.md`](docs/c-abi-surface.md), "Absence markers"). Save schemas move between patches, which the element-template C ABI handles.
- Generating Cheat Engine dropdown lists (item id → name) covering every in-game item key

Game versions:
- **Crimson Desert 1.05–2.07.03** for the archive containers (PAPGT / PAMT / PAZ / PALOC, each layout read) and the save format. The `iteminfo`, `skill` and gamedata-table parsers **target the latest patch only** — currently 2.07.03, same layout as 2.07 (7,073 base + 8,208 `dlc_01` items, byte-perfect). To read an older patch, build that patch's wheel ([`docs/historical-parser-setup.md`](docs/historical-parser-setup.md)). What each patch changed: [Per-patch parser](#per-patch-parser-currently-20703) below, and the per-patch table in [`docs/validated-patches.md`](docs/validated-patches.md).
- **Version gate**: read `meta/0.paver` and require `major == crimson_parser_target_gamedata_major()`, `minor ∈ crimson_parser_compatible_gamedata_minors()`, and, for the target minor, `patch >= crimson_parser_min_gamedata_patch()` (2.04.08 and 2.05.01 each changed a layout without moving the minor).
- **Mods on 2.04+ are untested.** Since 2.04, `meta/0.papgt` ends in a 64-byte trailer that looks like a signature and cannot be recomputed; `pack_mod` / `create_pack` write a stale one and warn.
- **DLC**: `dlc/dlc_01/` is a second install root with the same layout (`iteminfo.dlc_01` and friends), which Steam installs only for owners of the DLC. Pass it as the game directory to read it. Nothing merges it into the base tables automatically: the CE export appends the DLC's own items, and the FactionNode, Knowledge, Faction and Character bridges and the item → dye-row join merge a DLC table only when the caller asks (`*_merge_dlc_from_bytes`, with `*_entry_source` telling base rows from DLC rows). Without the DLC every function works on the base rows alone.
- **Item key order for Cheat Engine**: the in-game key array has 48-byte elements since 2.06 (24-byte in 2.05 / 2.05.01), base items first and then the DLC's own items; see [`data/README.md`](data/README.md).

## Build & features

The crate ships **three composable Cargo features**, and the FFI surfaces are **opt-in** — the default build is a bare pure-Rust core with no foreign bindings at all:

| Feature | Default? | What it adds | How to build |
|---|---|---|---|
| `default = []` | — | Bare pure-Rust core (parsers + containers); no C-ABI, no PyO3 | `cargo build` |
| `c_abi` | **off** | `extern "C"` surface for native / C# consumers → `crimson_rs.dll` + `crimson_rs.lib` (PyO3 **not** linked) | `cargo build --release --features c_abi` |
| `python` | **off** | PyO3 bindings (`extension-module`) → the importable `crimson_rs` wheel | `uv run maturin develop` / `uv run maturin build --release` |

So **PyO3 is not built by default** — it only links when the `python` feature is active (which `[tool.maturin]` auto-enables for the wheel). Likewise the C-ABI surface only exists under `--features c_abi`. The two consumer features are independent and composable; CI lints their union (`--features c_abi,python`). Nothing is published — build what you need: `maturin build --release` produces the `python` wheel, `cargo build --release --features c_abi` produces the **`.dll` / `.lib`** in one pass (zero transitive DLL dependencies — see [`docs/c-sharp-nativeaot-integration.md`](docs/c-sharp-nativeaot-integration.md)).

## One-shot CE table data export

**Prerequisites:** Crimson Desert installed locally + this repo. The item order comes from the game's own `iteminfo` headers, so no key dump is needed; the bundled [`data/keys.txt`](data/keys.txt) is only cross-checked when present (see [`data/README.md`](data/README.md)).

```powershell
uv run python scripts\export_for_ce.py
```

That single command writes everything `Generate_item_id_list.ps1` needs to `out/`. The script auto-discovers every language the game ships (15 as of 2.07 — eng, jpn, kor, zho-tw, zho-cn, …) under whichever PALOC layout is installed — the pre-2.01 single `localizationstring_<lang>.paloc` blob, or 2.01’s 39 per-namespace files per language (LZ4-wrapped from 2.03), merged back into one table — and emits one `paloc_<lang>.json` plus one CE dropdown file per language.

**Item index = CE item ID.** Indices 0..N-1 are the base `iteminfo.staticinfoheader` rows in order; then come each installed DLC's `iteminfo.<dlc>` rows whose keys the base lacks, in that table's order (keys a DLC overrides keep their base slot). On 2.07 that is 7,068 base items (0–7067) plus 1,295 `dlc_01` items (7068–8362; 1,311 on 2.05 through 2.06.01), the same order the running game holds in memory (checked against the whole in-memory array on 2.06, all 8,379 keys, and on 2.07, all 8,363); a DLC item placed in-game on 2.05 (1004792 Clams, the 651st DLC-only row) showed ID 7718. DLC items are written with a `(DLC1)` prefix (`7718:(DLC1)Clams/1004792`). Since 2.06 their names come from the base PALOC; through 2.05.01 they came from the DLC's own PALOC. If any DLC data file is missing or unreadable (a `dlc/<name>` folder without `0008`, no `iteminfo.<dlc>` table, or a base language missing from the DLC PALOC), the export falls back to the base game alone; an install without a `dlc` folder exports the base game as well.

Base counts below are for **2.07** (7,068 keys; the per-patch progression — 6,236 in 1.05, 6,253 in 1.06 / 1.07, 6,314 in 1.08 / 1.09 (identical key list), 6,325 in 1.10, 6,333 in 1.11, 6,483 in 1.12, 6,508 in 1.13 / 1.14 / 1.15, 6,581 in 1.16, 6,572 in 1.17, 6,573 in 1.18, 6,810 in 2.00, 6,813 in 2.01 / 2.02 (identical key list), 6,816 in 2.03, 7,064 in 2.04.03, 7,069 in 2.04.08, 7,068 in 2.05 / 2.05.01 (identical key list), 7,068 in 2.06 (−1 / +1), 2.06.01 (identical key list) and 2.07 (same keys, two runs reordered) — is tabulated in [`docs/validated-patches.md`](docs/validated-patches.md)):

| File | Contents | 2.07 coverage |
|---|---|---|
| `iteminfo.pabgb`, `iteminfo.dlc_01.pabgb` | Raw base / DLC table bodies from group 0008 | — |
| `items.jsonl` | One item per line in CE index order; `key` + `string_key` always populated, parsed fields when the parser succeeds; `_index` is the CE item ID and `_source` is `base` or `dlc_01` | 8,363 (100%; 7,068 + 1,295) |
| `paloc_<lang>.json` (one per language) | `{item_key: name}` lookup tables (paloc 0x70). Filenames use the raw paloc lang code, e.g. `paloc_eng.json`, `paloc_jpn.json`, `paloc_kor.json`, `paloc_zho-tw.json`, `paloc_zho-cn.json`, …. Since 2.06 these include the DLC items' names. | 8,565 each |
| `paloc_<lang>.dlc_01.json` (one per language) | The DLC's own item names. Empty since 2.06, which moved them into the base PALOC (1,321 each on 2.05.01). | 0 each |
| `output.txt` (eng) + `output_<suffix>.txt` (one per remaining language) | CE dropdown lists `idx:name/key`, DLC items as `idx:(DLC1)name/key`. eng → `output.txt`; jpn → `output_ja.txt`; kor → `output_ko.txt`; zho-tw → `output_zh-tw.txt`; everything else falls through to its raw lang code | 8,379 each (eng: 8,308 PALOC names + 71 `string_key` fallbacks) |

The CE dropdown coverage is full because the script falls back to `string_key` for the ~71 dev/QA items the game itself doesn't ship localized names for (in any of the 15 languages — see [`docs/paloc-71-dev-items.md`](docs/paloc-71-dev-items.md) for the analysis). Exactly one item (key 1000019) is still a paloc-placeholder row — its name is the literal string `"Name"` in 14 of the 15 languages (Arabic ships the translated word) — and shows as `<idx>:Name/<key>` in the dropdown lists. 2.00 had 21 such rows; 2.01’s localization copy pass filled the other 20 in.

Override the game install path with `--game-dir`; `--no-dlc` writes the base game only. `--keys` (default `data/keys.txt`) names a CE dump to cross-check against the base segment or, when it is that long, the whole base + DLC order (the 2.06 dumper writes the whole array to one file); `--dlc-keys` (e.g. `data/keys-2.05-dlc_01.txt`) checks a separate DLC-only dump, as the dumper wrote them through 2.05.01. A mismatch is reported and the header order is still used. `--order keys` restores the old behaviour, where `keys.txt` is the order and each key is anchored in the base binary (base table only; `--keys ''` then falls back to lossy parsing).

## Repository layout

```
crimson-rs/
├─ src/                    Rust library (PyO3 bindings → crimson_rs.pyd)
├─ python/crimson_rs/      Python wrapper package
├─ docs/                   Format references + API docs (api.md, archive-format.md, c-abi-surface.md, …)
│   └─ archive/                ← completed-RE write-ups + historical notes
├─ scripts/                Driver + diagnostic scripts (this is what most users run)
│   ├─ export_for_ce.py        ← one-shot exporter (the main entry point)
│   ├─ gamedata_layout.py      ← archive-path resolver (2.01 rename, with fallback)
│   ├─ anchor_diff.py          ← key-by-key cross-version anchor analysis
│   ├─ analyze_per_item.py     ← per-item parser-fit diagnostic
│   ├─ archive/                ← retired scripts kept as cross-version diff templates
│   └─ ...                     (see scripts/README.md for the full index)
├─ data/                   Bundled inputs (keys.txt, lookup tables)
├─ references/             Hex-pattern files (and locally-kept iteminfo samples)
└─ out/                    Per-run generated output (gitignored — game data, do not commit)
```

## Python Library

A Python binding is provided to parse, modify, and write back `iteminfo_decompressed.pabgb` files.

### Installation

**Build from source** — there is no published wheel. The rolling "Development Build" pre-release this section used to link was retired on 2026-08-09 (traffic showed no external consumers), so the only supported path is a local build. [`uv`](https://docs.astral.sh/uv/) manages Python 3.12 and the venv:

```bash
uv sync                              # .venv + the editable extension
uv run maturin build --release       # or: a wheel in target/wheels/
```

For development, `uv run maturin develop --release` rebuilds it editable into `.venv`, and `uv run` rebuilds it when the Rust sources changed. The wheel is `abi3` for Python ≥ 3.12, so it installs into any 3.12+ environment.

### Quick Start

```python
import crimson_rs

# Parse all items from a binary file. Since 2.06 the item names (`string_key`)
# live in the table's header, so pass it too; without it `string_key` is "".
items = crimson_rs.parse_iteminfo_from_file(
    "iteminfo_decompressed.pabgb", header_path="iteminfo_decompressed.pabgh"
)
print(f"Loaded {len(items)} items")

# Each item is a plain dict with all fields accessible
item = items[0]
print(item["key"])         # 2200
print(item["row_index"])   # 0 (position in the base table, 2.06+)
print(item["string_key"])  # "Pyeonjeon_Arrow"
print(item["item_type"])   # 0
print(item["item_tier"])   # 0

# Nested types are also dicts
print(item["item_name"]["category"])  # localization category
print(item["item_name"]["index"])     # localization index
print(item["item_name"]["default"])   # default string value

# Arrays are plain lists
print(item["item_tag_list"])          # [123, 456, ...]
print(item["price_list"])             # [{"key": ..., "price": {...}}, ...]

# Optional fields are None when absent
print(item["docking_child_data"])     # None or dict

# Modify any field
item["item_tier"] = 5
item["max_stack_count"] = 999
item["item_name"]["default"] = "Custom Name"

# Write modified items back to a file (byte-perfect roundtrip)
crimson_rs.write_iteminfo_to_file(items, "output.pabgb")

# Or get raw bytes
data = crimson_rs.serialize_iteminfo(items)

# Parse from bytes
items = crimson_rs.parse_iteminfo_from_bytes(data)
```

### Filtering and Searching

```python
import crimson_rs

items = crimson_rs.parse_iteminfo_from_file(
    "iteminfo_decompressed.pabgb", header_path="iteminfo_decompressed.pabgh"
)

# Find items by type
weapons = [i for i in items if i["item_type"] == 1]

# Find items by name substring
arrows = [i for i in items if "Arrow" in i["string_key"]]

# Find high-tier items
rare_items = [i for i in items if i["item_tier"] >= 3]

# Export to CSV
import csv
with open("items.csv", "w", newline="") as f:
    w = csv.writer(f)
    w.writerow(["key", "string_key", "item_type", "item_tier"])
    for item in items:
        w.writerow([item["key"], item["string_key"], item["item_type"], item["item_tier"]])
```

### Per-patch parser (currently 2.07.03)

`parse_iteminfo_from_bytes` targets the **latest game patch only** — currently 2.07.03 (7,073 / 7,073 base items and 8,208 / 8,208 `iteminfo.dlc_01` items, byte-perfect; `serialize_iteminfo` roundtrips every item). Since 2.06 an item's `string_key` is in the table's `.staticinfoheader`: pass it as `header` to get the names. Older patches have schema differences and **will not parse with this build**:

| Patch | Items | Schema drift vs previous |
|---|---|---|
| **2.07.03** | **7,073** | none in any table: the patch did not rewrite group `0008`, base or `dlc_01`, so every static-info table and the English PALOC are byte-identical to 2.07.02. Same keys in the same order, so every CE item ID is unchanged. The exe changed. |
| 2.07.02 | 7,073 | none in any table: a content patch on the 2.07 layout. Five items added to the base table (rows 1,171–1,175: Christmas tree and gift box props, keys 1007082–1007086; also in `iteminfo.dlc_01`) and one DLC-only item (1007081 `Item_BlackMarket_Ocean_SmuggleBox`), so 7,193 CE item IDs moved (every one after row 1,170, and the DLC-only ones). `globalgameevent` 194 rows (the `RoyalSupply` events reworked: `_Dem` and `_Del` removed, five combinations such as `_Her_Dem` added), itemgroupinfo 1,689, stringinfo 33,866, stageinfo 53,321; skill byte-identical to 2.07.01. |
| 2.07.01 | 7,068 | none in any table: every base static-info table is byte-identical to 2.07 (the patch did not rewrite group `0008`), and in `dlc_01` one `conditioninfo` row was rekeyed (0xF8007 → 0xF8008) with the `gameeventhandler` reference to it. Same keys in the same order, base and `iteminfo.dlc_01`, so every CE item ID is unchanged. |
| 2.07 | 7,068 | `+` an inline condition and a `u8` in every `PageData` element, before `unk_post_right_page_related_knowledge_info`: `unk_page_condition` is `None` (`00`) or the condition's bytecode (`01` + bytecode, as 2.06 inlined conditions elsewhere), and only `Quest_WantedPaper_0103`'s page has one (`CompleteMission(Mission_Dem_Wanted_Criminal_Henrik)`); `unk_post_page_condition` is 0 on every page. The bytecode carries no length, so a row holding one is read by trying lengths until the row parses. Same keys as 2.06.01, but base rows 2,183–2,365 and 2,805–2,814 were reordered, so CE item IDs in those ranges changed; `iteminfo.dlc_01` lost 16 DLC-only rows (cliff building items), so DLC-only items are 1,295 and their IDs moved. Content: itemgroupinfo 1,688 rows, stringinfo 33,861, skill 2,164 entries; a new `dyeingcolorpalleteinfo` table. |
| 2.06.01 | 7,068 | none in any table: same layout and the same keys in the same order as 2.06, base and `iteminfo.dlc_01`, so every CE item ID is unchanged and a 2.06 install still passes the gate (`crimson_parser_min_gamedata_patch()` stays 0). One item changed content (1007080 `PS_Portal_Lantern`: new lantern model and icons). `skill` is byte-identical to 2.06. No save-body drift. |
| 2.06 | 7,068 | none in the iteminfo fields, but **the row names moved to the header**, on every static-info table: the `.staticinfoheader` is now `count + ([key][u32 name len][name][u32 offset][u32 size])*` and each body row opens `[key][u32 row index]` followed by the rest of the 2.05.01 row. `parse_iteminfo_from_bytes` / `_from_file` take the header as an optional second argument (without it `string_key` is `""`), and every item gains `row_index`. −1 / +1 items (1005744 out at index 3,340, 1007080 in), so CE item IDs 3,340–6,075 moved down by one. `iteminfo.dlc_01` grew 1,555 → 8,218 rows: it now repeats 6,907 base items (244 before), and the 1,311 DLC-only items are unchanged; their names moved into the base PALOC. The in-game key array widened to 48-byte elements. Outside iteminfo, 2.06 removed the 2,564 anonymous `conditioninfo` rows and stored each condition in place, as `01` + its compiled bytecode, in the ten tables that referenced it by key; of the tables the bridges read, that only grew the `dyecolorgroupinfo` color records (8 → 22 bytes). `characterinfo` also gained two bytes in its fixed head (`FactionKey` byte 149 → 151). Skill (2,163 entries, format still `WithField58`) and stringinfo read and write the 2.06 layout byte-identically. No save-body drift (2.06 saves decode, 0 trailing pad). |
| 2.05.01 | 7,068 | `+` two `u8`s, the second layout drift inside a minor: `unk_post_discardable` after `discardable` on every row (1 on exactly the 133 items with `item_type` 102 or 103), and `unk_post_right_page_related_knowledge_info` at the end of every `PageData` element (2 on the DLC's 40 treasure-map pages). Same items and order as 2.05; 804 base and 273 DLC notice papers gained a page. `crimson_parser_min_gamedata_patch()` is now 1, so a 2.05.00 install fails the gate. Skill byte-identical to 2.05. No save-body drift (2.05.01 saves slot102 / slot107 decode and round-trip cleanly). |
| 2.05 | 7,068 | none in iteminfo — same layout as 2.04.08, byte-perfect on the base table and on `iteminfo.dlc_01` (1,555). +2 items (`Ranek_Fabric_Helm`, `Deberon_Fabric_Helm`), −3 wagon recipes. Outside iteminfo, `partprefabdyeslotinfo` and `partprefabdyetexturepalleteinfo` rows gained names. Skill content-only (2,160 entries). No save-body drift. |
| 2.04.08 | 7,069 | `+` two `CString`s, `charged_sound_name` and `charged_sound_param`, between `filter_type` and `unk_texture_path` — +8 B on every row; only seven `iteminfo.dlc_01` ship cannons fill them. +5 items (1007075–1007079, `Goblin_Merchant_Fabric_*_Emergency`), none removed. **The first layout drift inside a minor** — see `crimson_parser_min_gamedata_patch()`. Skill byte-identical to 2.04.03. No save-body drift. |
| 2.04 (2.04.03) | 7,064 | **row layout rewritten** (+259 / −11 items). Each row opens `[u32 len][name][key]`; a 157-byte fixed block (`is_blocked` … `unk_post_max_charged_b`) precedes the variable part; most top-level lists became `CFlaggedArray` (one byte when empty), `item_name` / `item_desc` / `item_desc2` became `OptLocalizableString`, `drop_default_data` / `sharpness_data` / `inspect_action` became `COptional`; `unk_texture_path` / `emoji_texture_id` are Jenkins hashes; `quick_slot_index` and `consumable_type_list` are gone; `is_important_item` became the three-valued `item_importance_kind`; `inventory_info_list` has twelve slots; `docking_child_data_list` and `unk_pre_respawn_block` are new (the latter only populated in `iteminfo.dlc_01`). Full list in the "ItemInfo (2.04)" header of `src/item_info/item.rs`. Skill reordered around an unchanged buff matrix (2,069 → 2,159 entries). No save-body format drift. |
| 2.03 | 6,816 | `+` a tenth `inventory_info_list` slot — the array is now `[u16; 10]`, so every item ends 2 bytes later. The new slot reads `0xFF` (unused) on 6,757 items and 21 (`Ship`) on exactly the 59 `Trade_*_PackedInVehicle` items — the same sentinel and the same items that folded slot 8 into the array in 1.16. +3 items (1006028–1006030, `Dev_QA_dlc_Ocean_*`), none removed. Outside iteminfo, every `.paloc` file became an LZ4 container (see the Overview bullet) and a large English copy pass retitled eight curated main-quest rows and one side-quest row. Skill content-only (2,061 → 2,069 entries, format still `WithField58`). No save-body drift. |
| 2.02 | 6,813 | none — **content-only** patch. `iteminfo` and `skill` (body + header) are **byte-identical to 2.01** and the in-game key list is unchanged; 17 of the 269 gamedata files changed, all by ordinary content (−1 `knowledgeinfo` row, 1005882 `Knowledge_Spotted_Seal`; +1 `gameversiondatainfo` row `patch_2_02_00`; one mission, one condition and a few dozen gimmick rows edited). The 2.01 parser reads it byte-perfectly; only `PARSER_TARGET_GAMEDATA_MINOR` bumped 1→2. No save-body drift. |
| 2.01 | 6,813 | **none in iteminfo** — +3 items (keys 1005600 / 1005601 / 1005852, none removed; 1000319 moved position), zero layout drift, byte-perfect `serialize_iteminfo` roundtrip. The patch is a **container reshuffle** (see the Overview bullet) plus **one schema drift outside iteminfo**: `partprefabdyeslotinfo`’s per-slot `mask` widened `[u8; 3]` → `[u8; 12]`, in the slot *and* in the 1.13-era extra layer — before the fix that table parsed 0 of 1,626 rows. Pinned by a tandem walk against the kept 2.00 binary (reading 2.00 at `mask_len = 3` and 2.01 at `12`, 1,613 of the 1,620 carried-over rows match on **every** non-mask field; the 7 that don’t differ only by ordinary content). The 12 bytes are a **re-encoding, not an extension** — in 5,572 of 6,555 comparable slot pairs the 2.00 three bytes appear nowhere as a contiguous window inside the 2.01 twelve — and read as four groups of three, of which exactly one is non-zero on 4,276 of 6,585 slots (corrected 2026-11-27: there are no groups — one flag per dye slot number, the save's `_dyeSlotNo`; see [`docs/dye-editor-scope.md`](docs/dye-editor-scope.md) "Dye slot numbers (2.01+)"). Skill content-only (2,046 → 2,061 entries, format still `WithField58`). No save-body drift. |
| 2.00 | 6,810 | **two iteminfo drifts** (+237 items, none removed). `+` `SubItem type_id==18` payload-free variant — the same renumbering 1.12 (16) and 1.13 (17) did, and in 2.00 *every* site that read 17 reads 18. `+` an always-zero `u32` (`unk_pre_max_endurance_a`) **directly ahead of** `unk_pre_max_endurance`. ⚠️ That position is not decidable from the byte diff — the insert lands in an all-zero run, so three placements all round-trip byte-perfectly; only this one keeps `unk_pre_max_endurance` reading `0x01000000` on exactly the 59 `Trade_*_PackedInVehicle` items **and** `respawn_time_seconds` reading 0 / −1 / 604800. Skill content-only (2,027 → 2,046 entries, format still `WithField58`). No save-body drift. First **major** version bump — see the Overview note on `crimson_parser_target_gamedata_major()`. |
| 1.18 | 6,573 | `+` `MergedPrefabVisualData.unk_pre_is_craft_material: u32` between `tribe_gender_list` and the 3-byte flag tail — unconditional, and reads the same constant `0xeac5e173` (the "empty string" Jenkins sentinel) on every element. +1 item (1005446 `Demian_Greyfur_Fabric_Cloak_II`). Skill content-only (2,013 → 2,027 entries). No save-body drift. |
| 1.17 | 6,572 | none — **content-only** patch (**−9** items: keys 1004912–1004920, the nine `Item_Set_*_Tier0_Reminiscence` entries). `skill.pabgb`/`.pabgh` byte-identical to 1.16; of the 6,572 surviving items 6,435 are byte-identical and 137 changed values only, with **zero** size-changed. No save-body drift. |
| 1.16 | 6,581 | **four iteminfo drifts + one skill drift.** iteminfo: `−` head-side `inventory_info` (u16); `−` `DockingChildData.unk_post_summon_tag: u8` (conditional — only the 391 items with `docking_child_data` present); `+` a `u32 + u8 + CArray<UnkPreRespawnData> + u8` block before `respawn_time_seconds`, which also **swapped order with `unk_pre_max_endurance`**; `+` `inventory_info_list: [u16; 9]` at the item end, absorbing the 1.13-era constant `unk_tail` as slot 8. skill: `+` `PostBuff.unk_pre_damage_type: u8` before `damage_type`. No save-body drift. |
| 1.15 | 6,508 | none — **content-only** patch (iteminfo layout byte-identical; item field **values** changed, iteminfo SHA `c7ae5543…` vs 1.14 `de621624…`; all 30 gamedata key tables byte-identical to 1.14 — zero key changes). Only `PARSER_TARGET_GAMEDATA_MINOR` bumped 14→15. No save-body drift. |
| 1.14 | 6,508 | none — **content-only** patch (iteminfo layout byte-identical to 1.13; item field **values** changed, `knowledgeinfo` −1 key). The 1.13 parser reads it byte-perfectly; only `PARSER_TARGET_GAMEDATA_MINOR` bumped 13→14. No save-body drift. |
| 1.13 | 6,508 | **structural relocation**: `SubItem type_id==17`; `prefab_data_list` + `gimmick_visual_prefab_data_list` **merged into one `MergedPrefabVisualData` list relocated to the item end** (after `repair_data_list`); `+` constant `0xff00` item tail. `enchant_data_list` + gated `unk_pre_gimmick_visual` stay put. No save-body drift. |
| 1.12 | 6,483 | `+` `SubItem type_id==16` payload-free variant (both sites); `+` unconditional `unk_pre_max_endurance: u32`; `+` `unk_pre_gimmick_visual: u32` gated on `equip_type_info != 0 \|\| item_type == 74`; `+` `enchant_data_list` N−1 inter-element u32 separators (`EnchantDataList`). No save-body drift. |
| 1.11 | 6,333 | `+` `unk_post_apply_drop_stat_type: u8` (boolean, reads 0/1) between `apply_drop_stat_type` and `drop_default_data`. No save-body drift. |
| 1.10 | 6,325 | `−` `money_icon_path: StringInfoKey` (between `map_icon_path` and `use_map_icon_alert`); `+` `unk_post_icon_path: u32` inside `UnitData` (between `icon_path` and `item_name`, in every populated `MoneyTypeDefine`) |
| 1.09 | 6,314 | none (key list byte-identical to 1.08; content-only delta, no schema drift) |
| 1.08 | 6,314 | `−` `extract_additional_drop_set_info: u32`; `+` `is_equip_quick_slot_visible: u8` between `is_housing_only` and `quick_slot_index`; `+` trailing `unk_post_summon_tag: u8` inside `DockingChildData` (only present when `docking_child_data.tag = 1`, ~385 of 6,314 items) |
| 1.07 | 6,253 | none (same key list as 1.06) |
| 1.06 | 6,253 | none (parser unchanged from 1.05) |
| 1.05 | 6,236 | `+` `icon_path_alt` (StringInfoKey) + `unk_flag: u8` inside each `ItemIconData`; `+` `unk_pre_pattern_key: u32` + `unk_pre_pattern_flag: u8` before `pattern_description_data_list` |

To parse a previous-patch binary, install that patch's wheel as a sibling package via the recipe in [`docs/historical-parser-setup.md`](docs/historical-parser-setup.md) — `uv pip install --target .crimson_rs_107 …` and `import` from that path. Two helper modes are also available for diagnostic / recovery work on the current target:

```python
# Tracked mode — returns byte-range metadata for each parsed field; used by
# the diagnostic scripts in scripts/.
res = crimson_rs.parse_iteminfo_tracked(data)

# Lossy mode — best-effort. Skips items the parser cannot consume cleanly
# and continues from the next plausible item start. Useful if a future game
# patch breaks parsing on a subset of items.
res = crimson_rs.parse_iteminfo_lossy(data)
print(f"parsed {len(res['items'])}, skipped {len(res['errors'])}")
```

For a robust pipeline that anchors items by the in-game item-key dump rather than purely by parsing, use [`scripts/export_for_ce.py`](scripts/export_for_ce.py).

### API Reference

See [docs/api.md](docs/api.md) for the full Python API documentation.

# Credit

Thanks to [LukeFZ](https://github.com/LukeFZ).

This is a personal-playground fork. The repos below are where the real upstream work happens — if you're looking for a maintained crimson-rs to build on, start there, not here:

- [pycrimson](https://github.com/LukeFZ/pycrimson) — the original Python reference implementation
- [potter420/crimson-rs](https://github.com/potter420/crimson-rs) — the Rust upstream this fork branched from