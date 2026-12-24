# crimson_rs Python API Reference

> **Archive paths moved in 2.01.** The gamedata tables live at
> `0008/gamedata/binarystaticinfo__/bin/<table>.staticinfobody` (and
> `.staticinfoheader` for the index) on 2.01+, and at
> `0008/gamedata/binary__/client/bin/<table>.pabgb` / `.pabgh` on 1.05–2.00.
> Localization likewise: `gamedata/stringtable/binary__/<lang>/<namespace>.paloc`
> on 2.01+, `gamedata/stringtable/binary__/localizationstring_<lang>.paloc` before.
> The file *contents* are identical either way. Examples below use the 2.01 names;
> `scripts/gamedata_layout.py` resolves whichever layout an install ships.
>
> **2.03 wrapped every `.paloc` file in an LZ4 container** (see
> [Localization (PALOC)](#localization-paloc)). `parse_paloc_bytes` reads both layouts.

See also: [Archive Format](archive-format.md) for binary format details and mod loading explanation.

## Enums

```python
from crimson_rs import Compression, Crypto, Language

Compression.NONE      # 0
Compression.LZ4       # 2
Compression.ZLIB      # 3

Crypto.NONE           # 0
Crypto.ICE            # 1  (archive code only: packing rejects it)
Crypto.AES            # 2  (archive code only: packing rejects it)
Crypto.CHACHA20       # 3

Language.ALL          # 0x7FFF (all 15 languages)
Language.KOR          # 0x0001
Language.ENG          # 0x0002
Language.JPN          # 0x0004
Language.RUS          # 0x0008
Language.TUR          # 0x0010
Language.SPA_ES       # 0x0020
Language.SPA_MX       # 0x0040
Language.FRE          # 0x0080
Language.GER          # 0x0100
Language.ITA          # 0x0200
Language.POL          # 0x0400
Language.POR_BR       # 0x0800
Language.ZHO_TW       # 0x1000
Language.ZHO_CN       # 0x2000
Language.ARA          # 0x4000
```

The values are `python/crimson_rs/enums.py`; the PAPGT's language field uses them (on
2.06 the optional group `0036` carries `0x0080`, French). This table listed a different,
wrong set until 2026-11-28.

---

## High-Level: Mod Packing

### `pack_mod(...)`

Packs a mod folder into a new pack group and updates the PAPGT index. This is the main entrypoint for modders.

```python
from crimson_rs import Compression, Crypto, Language
from crimson_rs.pack_mod import pack_mod

pack_mod(
    game_dir="/path/to/Crimson Desert",
    mod_folder="/path/to/modified/files",
    output_dir="/path/to/output",
    group_name="0099",  # four digits, not already in meta/0.papgt
    compression=Compression.LZ4,    # default
    crypto=Crypto.NONE,             # default
    language=Language.ALL,           # default
)
```

**Parameters:**
- `game_dir` — Path to the Crimson Desert installation (to read original `meta/0.papgt`)
- `mod_folder` — Directory containing mod files in game directory structure
- `output_dir` — Where to write the packed output (paz + pamt + papgt)
- `group_name` — Pack group name: four digits not already listed in the game's `meta/0.papgt` (e.g. `"0099"`). On 2.06 the PAPGT lists `0036`–`0040` (the optional language groups) with no folder on disk, so a free folder name is not enough; `pack_mod` and `create_pack_group*` refuse a listed name (they used to replace that entry) and anything that is not four digits
- `compression` — `Compression.LZ4` (default), `.ZLIB`, or `.NONE`
- `crypto` — `Crypto.NONE` (default) or `.CHACHA20`; `.ICE` and `.AES` are rejected
- `encrypt_info` — 3 bytes of encryption key material (default: `b"\x00\x00\x00"`)
- `max_chunk_size` — Max bytes per `.paz` file (default: 500MB)
- `is_optional` — Whether the group is optional (default: `False`)
- `language` — Language flags (default: `Language.ALL`)

**Output structure:**
```
output_dir/
├── {group_name}/
│   ├── 0.paz
│   ├── 0.pamt
│   └── ...
└── meta/
    └── 0.papgt    # Updated with mod entry at front
```

**Writing into the game folder.** `pack_mod` only reads the game folder. Its siblings
`crimson_rs.create_pack.create_pack_group` / `create_pack_group_from_folder` write the group into
the game folder and rewrite `meta/0.papgt` **in place**, and `uv run python -m crimson_rs.validate_game_dir`
rewrites stale checksums in place. Since 2026-11-28 each copies `0.papgt` to
`0.papgt.bak-<timestamp>` first (the 2.04+ trailer cannot be recomputed, so the original bytes are
the only way back), `validate_game_dir --dry-run` only reports, and a pack that fails partway
removes the half-built group folder instead of leaving one that blocks the next run.

---

## Low-Level: PAPGT

### `parse_papgt_file(path: str) -> PapgtData`

Parse a PAPGT file (pack group tree meta — master index).

### `parse_papgt_bytes(data: bytes) -> PapgtData`

Parse PAPGT from raw bytes.

### `write_papgt_file(data: PapgtData, path: str) -> None`

Serialize PAPGT data and write to file.

### `serialize_papgt(data: PapgtData) -> bytes`

Serialize PAPGT data to raw bytes.

### `add_papgt_entry(papgt_data, group_name, pack_meta_checksum, is_optional, language) -> PapgtData`

Upsert a pack group entry. Inserts at front for mod priority (see [Mod Loading](archive-format.md#mod-loading-overlay-approach)). If `group_name` already exists, updates it in place and moves to front.

```python
papgt = crimson_rs.parse_papgt_file("meta/0.papgt")
updated = crimson_rs.add_papgt_entry(papgt, "0099", checksum, 0, 0x7FFF)
crimson_rs.write_papgt_file(updated, "output/meta/0.papgt")
```

---

## Low-Level: PAMT

### `parse_pamt_file(path: str) -> PamtData`

Parse a PAMT file (pack meta — VFS listing for a single group).

### `parse_pamt_bytes(data: bytes) -> PamtData`

Parse PAMT from raw bytes.

### `write_pamt_file(data: PamtData, path: str) -> None`

Serialize PAMT data and write to file.

### `serialize_pamt(data: PamtData) -> bytes`

Serialize PAMT data to raw bytes.

---

## Low-Level: PackGroupBuilder

Streaming builder that creates `.paz` chunks and `0.pamt` index on disk.

```python
builder = crimson_rs.PackGroupBuilder(
    output_dir="/path/to/0099",
    compression=int(Compression.LZ4),
    crypto=int(Crypto.NONE),
    encrypt_info=b"\x00\x00\x00",
    max_chunk_size=500_000_000,
)
builder.add_file(
    "gamedata/binarystaticinfo__/bin", "iteminfo.staticinfobody", raw_bytes
)
builder.add_file_from_path("textures", "icon.dds", "/path/to/icon.dds")
pamt_bytes = builder.finish()  # writes .paz chunks + 0.pamt, returns PAMT bytes
```

Adding a file raises when the PAMT cannot store its path: a directory segment over
255 bytes (counting the `/` before it), a file name over 255 bytes, a directory path over
4,096 bytes, or a NUL character.

---

## Compression

### `compress_data(data: bytes, compression: int) -> bytes`

Compress data. `compression`: 0=None, 2=LZ4, 3=Zlib.

### `decompress_data(data: bytes, compression: int, uncompressed_size: int) -> bytes`

Decompress data.

---

## Checksum

### `calculate_checksum(data: bytes) -> int`

Compute Jenkins hashlittle checksum (seed `0xDEBA1DCD`).

---

## File Extraction

### `extract_file(game_dir: str, group_name: str, dir_path: str, file_name: str) -> bytes`

Extract a single file from a pack group archive. Reads the PAMT index, locates the file in the `.paz` chunk, decrypts and decompresses it.

```python
data = crimson_rs.extract_file(
    "/path/to/Crimson Desert",
    "0008",
    "gamedata/binarystaticinfo__/bin",
    "iteminfo.staticinfobody",
)
```

---

### `extract_file_from_paz(paz_path: str, vfs_path: str) -> bytes`

Extract a single file by pointing at any `.paz` in the group directory. Locates the sibling `0.pamt` next to `paz_path`, looks up the file by VFS path, and routes the read to whichever chunk PAMT indicates. Useful for mod-loader pipelines that bundle a self-contained snapshot directory and do not want to assume the standard `<game_dir>/<group>/0.paz` layout.

```python
data = crimson_rs.extract_file_from_paz(
    "/path/to/snapshot/0.paz",
    "gamedata/binarystaticinfo__/bin/iteminfo.staticinfobody",
)
```

**Parameters:**
- `paz_path` - Path to a `.paz` file. Only its parent directory is used (to locate `0.pamt` and the chunk file PAMT routes to).
- `vfs_path` - VFS path inside the archive, split on the last `/` into a directory and file name. Root files can be passed as a bare filename.

**Raises:** `IOError` if the PAMT or PAZ file cannot be read, `ValueError` if the directory or file is not found in the PAMT.

---

## Localization (PALOC)

A `.paloc` file is a flat entry list — `u64 unk_id`, `CString string_key`, `CString string_value`,
repeated, then a `u32` entry count. From **2.03** every file (all 39 namespace files of all 15 languages)
is stored inside a container: a 0x200-byte header — `"paloc"`, `u32` 0, `u32` LZ4-block length, `u32`
decompressed length, zero padding — followed by one LZ4 block that decompresses to that entry list.
`extract_file` returns the file as stored, so on 2.03+ that is the container.

### `parse_paloc_bytes(data: bytes) -> list[dict]`

Parse an extracted `.paloc` file into `{"unk_id", "string_key", "string_value"}` dicts. Accepts both the
bare entry list (≤ 2.02) and the 2.03 container.

```python
raw = crimson_rs.extract_file(game_dir, "0020", "gamedata/stringtable/binary__/eng", "quest.paloc")
entries = crimson_rs.parse_paloc_bytes(raw)
```

**Raises:** `ValueError` when the container header or LZ4 block does not check out, or the entry list is malformed.

### `serialize_paloc(items: list[dict]) -> bytes`

Serialize entries back to a bare entry list (the ≤ 2.02 layout). Byte-identical to the entry list they were
parsed from.

### `unwrap_paloc_bytes(data: bytes) -> bytes`

The bare entry list of a `.paloc` file: decompressed out of the 2.03 container, or `data` unchanged when it
has none.

### `wrap_paloc_bytes(data: bytes) -> bytes`

Wrap a bare entry list in the 2.03 container — what a mod for a 2.03+ install should ship:

```python
crimson_rs.wrap_paloc_bytes(crimson_rs.serialize_paloc(entries))
```

The result unwraps back to `data` exactly, but its compressed bytes are lz4_flex's rather than the game's
own compressor's, so re-wrapping an untouched file does not reproduce the shipped bytes.
**Raises:** `ValueError` if `data` is already a container.

---

## ItemInfo (pabgb)

### `parse_skillinfo_from_bytes(skill_pabgb: bytes, skill_pabgh: bytes) -> dict`

Parse `skill.pabgb` + `skill.pabgh` into structured entries. Returns:

- `entries: list[dict]` — one per skill, in on-disk PABGH order (which is offset-sorted in vanilla files). Each entry has `key`, `name`, `name_bytes`, `is_blocked`, `pad_01`, `buff_level_list` (nested list-of-lists of buff dicts; `None` when raw fallback is used), `buff_raw_fallback` (`bytes | None`), and `post_buff` (~25 fields).
- `format: str` — `"with_field_58"` (1.04+) or `"no_field_58"` (1.03), auto-detected.
- `index_order: list[dict]` — on-disk PABGH order, kept for byte-identical roundtrip.
- `row_indices: list[int] | None` — since 2.06 every body row opens `[key][u32 row index]`; this holds the row index (u32) of each `index_order` row, in the same order. `None` on a table from before 2.06.

```python
pabgh = crimson_rs.extract_file_from_paz(
    "/path/to/0008/0.paz", "gamedata/binarystaticinfo__/bin/skill.staticinfoheader"
)
pabgb = crimson_rs.extract_file_from_paz(
    "/path/to/0008/0.paz", "gamedata/binarystaticinfo__/bin/skill.staticinfobody"
)
skills = crimson_rs.parse_skillinfo_from_bytes(pabgb, pabgh)
print(f"{len(skills['entries'])} skills, format={skills['format']}")
for entry in skills["entries"]:
    if entry["buff_level_list"] is None:
        continue  # raw-fallback entry — opaque
    for level in entry["buff_level_list"]:
        for buff in level:
            if buff["body"] is not None:
                print(buff["body"]["type_id"])
```

The `BuffData` subclass tail size depends on `type_id` (0..119) and is **not statically known** — the loader brute-forces sizes 0..500 per unique `type_id`, from the entries with a single buff first, and caches the discovery. Some types have a tail of varying length (type 45 can hold a string), so for some entries (49 of 2,164 in the 2.07.03 base table, 50 of 1,706 in `dlc_01`) the probe cannot resolve, and the raw bytes are preserved in `buff_raw_fallback` for byte-identical roundtrip via `serialize_skillinfo`.

**Raises:** `ValueError` on parse errors (truncated input, malformed index).

---

### `serialize_skillinfo(data: dict) -> tuple[bytes, bytes]`

Inverse of `parse_skillinfo_from_bytes`. Pass the parsed dict (optionally with edits) to get back `(pabgh_bytes, pabgb_bytes)` that roundtrips byte-identically when nothing is changed. When `row_indices` is a list it writes the 2.06 layout (named header, `[key][row index]` body rows); when it is `None` or missing, the pre-2.06 one.

```python
new_pabgh, new_pabgb = crimson_rs.serialize_skillinfo(skills)
assert new_pabgh == pabgh
assert new_pabgb == pabgb
```

**Raises:** `IOError` on write failure, `ValueError`/`KeyError` on malformed input dict.

---

### `parse_missioninfo_from_bytes(body: bytes, header: bytes, paloc: bytes | None = None, namespace: int = 0x101) -> list[dict]`

Every row of a 2.06 missioninfo pair (`missioninfo.staticinfobody` + `missioninfo.staticinfoheader`), in header order. Each row is `{"key", "name", "paloc_key"}`:
- `key` is the MissionKey that save blocks store.
- `name` is the internal `Mission_*` / `Challenge_*` name.
- `paloc_key` is `hashlittle(name) << 32 | namespace`, the same chain `crimson_missioninfo_lookup_display_name` follows.

With `paloc` (one `localizationstring` file, wrapped or bare), each row also gets `display_name`: the string at `paloc_key`, or `None`. On 2.01+ the English titles sit in `gamedata/stringtable/binary__/eng/quest.paloc`.

```python
lay = "gamedata/binarystaticinfo__/bin"
body = crimson_rs.extract_file(game_dir, "0008", lay, "missioninfo.staticinfobody")
header = crimson_rs.extract_file(game_dir, "0008", lay, "missioninfo.staticinfoheader")
quest = crimson_rs.extract_file(game_dir, "0020", "gamedata/stringtable/binary__/eng", "quest.paloc")
rows = crimson_rs.parse_missioninfo_from_bytes(body, header, paloc=quest)
# {'key': 1000913, 'name': 'Challenge_SealedArtifact_Living_VII',
#  'paloc_key': 11704603591833551105, 'display_name': 'Feast for the Road'}
```

**Raises:** `ValueError` when the header is not the 2.06 shape or does not list the body's rows (the pairs the C ABI loaders refuse with `BODY_PARSE`), or when `paloc` does not parse.

---

### `inspect_legacy_patches(vanilla_bytes: bytes, patches: list[dict]) -> list[dict | None]`

Resolve JSON v2 byte patches to field-path attributions on a vanilla `iteminfo.pabgb`. Parses the bytes once with byte-level tracking, then for each input patch finds the field whose `[start, end)` covers `entry.start + rel_offset`. Useful for translating legacy byte-patch mods to a semantic / field-keyed format without having to apply the patch first and reparse.

```python
hits = crimson_rs.inspect_legacy_patches(
    vanilla_bytes,
    [
        {"entry": "Pyeonjeon_Arrow", "rel_offset": 0, "length": 4},
        {"entry": "Pyeonjeon_Arrow", "rel_offset": 460, "length": 8},
        {"entry": "does_not_exist", "rel_offset": 0},
    ],
)
# [{'path': 'key', 'ty': 'u32', 'abs_start': 0, 'abs_end': 4,
#   'hit_offset': 0, 'hit_length': 4},
#  {'path': 'cooltime', 'ty': 'i64', 'abs_start': 460, 'abs_end': 468,
#   'hit_offset': 0, 'hit_length': 8},
#  None]
```

**Patch dict (input):**
- `entry` *(str)* — `string_key` of the target item.
- `rel_offset` *(int)* — Byte offset relative to the item's span start.
- `length` *(int, optional)* — Echoed back as `hit_length`. Defaults to 0.

**Hit dict (output, when not `None`):**
- `path` — Dotted field path (e.g. `"enchant_data_list.2.level"`).
- `ty` — Rust type name of the field.
- `abs_start`, `abs_end` — Absolute byte range of the field.
- `hit_offset` — Offset of the patch within the field.
- `hit_length` — Echo of input `length`.

Returns `None` for an entry when the `string_key` is not present in `vanilla_bytes`, or when the offset falls outside the target item's span. The function only attributes the *start* of the patch — multi-byte patches that cross field boundaries still report a single field at the start position.

---

### `parse_iteminfo_from_file(path: str, header_path: str | None = None) -> list[dict]`

Parse all items from a binary file. Since 2.06 an item's `string_key` lives in the table's `.staticinfoheader`, not in the body row: pass the header to get the names (the parser then also checks every row's key and length against it). Without it `string_key` is `""`; every other field parses the same.

```python
items = crimson_rs.parse_iteminfo_from_file(
    "iteminfo_decompressed.pabgb", header_path="iteminfo_decompressed.pabgh"
)
```

**Parameters:**
- `path` - Path to the decompressed iteminfo binary file (`iteminfo.staticinfobody` / `.pabgb`).
- `header_path` - Optional path to the table's header (`iteminfo.staticinfoheader` / `.pabgh`), 2.06 shape.

**Returns:** List of item dicts. Each dict has the fields documented in [ItemInfo](#iteminfo).

**Raises:** `IOError` if the file cannot be read, `ValueError` on parse errors.

---

### `parse_iteminfo_from_bytes(data: bytes, header: bytes | None = None) -> list[dict]`

Parse all items from raw bytes. As with `parse_iteminfo_from_file`, pass the table's `.staticinfoheader` to get `string_key` on 2.06; without it `string_key` is `""`.

```python
with open("iteminfo_decompressed.pabgb", "rb") as f, open("iteminfo_decompressed.pabgh", "rb") as h:
    items = crimson_rs.parse_iteminfo_from_bytes(f.read(), h.read())
```

**Parameters:**
- `data` - Raw binary data (the table body).
- `header` - Optional raw header bytes (2.06 shape).

**Returns:** List of item dicts.

**Raises:** `ValueError` on parse errors.

---

### `write_iteminfo_to_file(items: list[dict], path: str) -> None`

Serialize items and write to a file.

```python
crimson_rs.write_iteminfo_to_file(items, "output.pabgb")
```

**Parameters:**
- `items` - List of item dicts (same structure as returned by `parse_iteminfo_from_file`).
- `path` - Output file path.

**Raises:** `IOError` on write failure, `KeyError` if a required field is missing, `ValueError` on invalid data.

---

### `serialize_iteminfo_with_header(items: list[dict]) -> tuple[bytes, bytes]`

2.06+: write `(staticinfobody, staticinfoheader)`. The header is rebuilt from each item's `key`
and `string_key` with fresh offsets and sizes, so length-changing edits and renamed items survive;
`serialize_iteminfo` writes the body only, which leaves the game's header stale after any length
change. An unedited list round-trips both files byte for byte (checked on 2.06).

### `serialize_iteminfo(items: list[dict]) -> bytes`

Serialize items to raw bytes.

```python
data = crimson_rs.serialize_iteminfo(items)
```

**Parameters:**
- `items` - List of item dicts.

**Returns:** Binary data as `bytes`.

---

## Data Types

All data is returned as plain Python dicts, lists, and primitives. No custom classes are used.

### Type Mapping

| Binary Type | Python Type | Notes |
|---|---|---|
| `u8`, `u16`, `u32`, `u64` | `int` | |
| `i8`, `i64` | `int` | |
| `f32` | `float` | |
| `CString` | `str` | |
| `CArray<T>` | `list[T]` | |
| `COptional<T>` | `T \| None` | |
| `LocalizableString` | `dict` | See [LocalizableString](#localizablestring) |
| Key types (`ItemKey`, etc.) | `int` | Raw u32 or u16 value |
| Structs | `dict` | See individual struct docs below |
| `[f32; 3]` | `list[float]` | 3-element list |
| `[u32; 4]` | `list[int]` | 4-element list |

---

## ItemInfo

Each item is a dict with 124 fields on 2.06 (the `ItemInfo` TypedDict in `__init__.pyi` lists them). All fields are required for serialization.

### Identity Fields

| Field | Type | Description |
|---|---|---|
| `key` | `int` | Unique item ID (u32) |
| `row_index` | `int` | The row's position in the base table (u32), written right after `key` since 2.06 |
| `string_key` | `str` | String identifier (e.g. `"Pyeonjeon_Arrow"`). Since 2.06 read from the `.staticinfoheader`; `""` when the parser is not given one |
| `is_blocked` | `int` | Blocked flag (u8) |
| `max_stack_count` | `int` | Maximum stack size (u64) |
| `item_name` | [LocalizableString](#localizablestring) | Localized item name |
| `broken_item_prefix_string` | `int` | LocalStringInfoKey (u32) |

### Inventory & Equipment

| Field | Type | Description |
|---|---|---|
| `inventory_info_list` | `list[int]` | InventoryKey (u16) slots at the item end — **twelve** from 2.04 (nine in 1.16–2.02, ten in 2.03). Replaces the pre-1.16 head-side `inventory_info` (now slot 0) and the 1.13-era constant `unk_tail` (now slot 8); 2.03 added slot 9 (21 `Ship` on the `Trade_*_PackedInVehicle` items). `0xFF` = unused slot. `serialize_iteminfo` rejects a list of any other length. |
| `equip_type_info` | `int` | EquipTypeKey (u32) |
| `occupied_equip_slot_data_list` | `list[dict]` | See [OccupiedEquipSlotData](#occupiedequipslotdata) |
| `equipable_hash` | `int` | (u32) |
| `equipable_level` | `int` | Required level to equip (u32) |
| `category_info` | `int` | CategoryKey (u16) |

### Tags & Classification

| Field | Type | Description |
|---|---|---|
| `item_tag_list` | `list[int]` | Item tags (u32 list) |
| `item_type` | `int` | Item type ID (u8) |
| `item_tier` | `int` | Item tier/rarity (u8) |
| `material_key` | `int` | Material ID (u32) |
| `material_match_info` | `int` | MaterialMatchKey (u32) |
| `filter_type` | `str` | Filter type string |
| `charged_sound_name` | `str` | 2.04.08: sound event (empty except on seven DLC ship cannons) |
| `charged_sound_param` | `str` | 2.04.08: its parameter name (`SoundNameOnMaxCharged` on those cannons) |
| `item_group_info_list` | `list[int]` | ItemGroupKey list (u16) |

### Usage & Interaction

| Field | Type | Description |
|---|---|---|
| `item_use_info_list` | `list[int]` | ItemUseKey list (u32) |
| `use_immediately` | `int` | Auto-use flag (u8) |
| `apply_max_stack_cap` | `int` | (u8) |
| `cooltime` | `int` | Cooldown in ticks (i64) |
| `item_charge_type` | `int` | Charge type (u8) |
| `max_charged_useable_count` | `int` | Max charges (u32) |
| `is_save_game_data_at_use_item` | `int` | (u8) |
| `is_logout_at_use_item` | `int` | (u8) |
| `shared_cool_time_group_name_hash` | `int` | Shared cooldown group (u32) |

### Visual & Icons

| Field | Type | Description |
|---|---|---|
| `item_icon_list` | `list[dict]` | See [ItemIconData](#itemicondata) |
| `map_icon_path` | `int` | StringInfoKey (u32) |
| `money_icon_path` | `int` | StringInfoKey (u32) |
| `use_map_icon_alert` | `int` | (u8) |
| `emoji_texture_id` | `int` | StringInfoKey (u32) since 2.04, a string before it |

### Description & Knowledge

| Field | Type | Description |
|---|---|---|
| `item_desc` | [LocalizableString](#localizablestring) | Item description |
| `item_desc2` | [LocalizableString](#localizablestring) | Secondary description |
| `item_memo` | `str` | Internal memo |
| `knowledge_info` | `int` | KnowledgeKey (u32) |
| `knowledge_obtain_type` | `int` | (u8) |

### Economy & Pricing

| Field | Type | Description |
|---|---|---|
| `price_list` | `list[dict]` | See [ItemPriceInfo](#itempriceinfo) |
| `is_register_trade_market` | `int` | Tradeable flag (u8) |

### Combat & Equipment Stats

| Field | Type | Description |
|---|---|---|
| `equip_passive_skill_list` | `list[dict]` | See [PassiveSkillLevel](#passiveskilllevel) |
| `enchant_data_list` | `list[dict]` | See [EnchantData](#enchantdata) |
| `sharpness_data` | `dict \| None` | See [ItemInfoSharpnessData](#iteminfoSharpnessdata). `None` when absent (2.04) |
| `max_endurance` | `int` | Maximum durability (u16). |
| `merged_prefab_visual_list` | `list[dict]` | See [MergedPrefabVisualData](#mergedprefabvisualdata) (1.13 merged the old prefab and gimmick-visual lists into this one, at the item end) |
| `repair_data_list` | `list[dict]` | See [RepairData](#repairdata) |
| `is_shield_item` | `int` | (u8) |
| `is_tower_shield_item` | `int` | (u8) |
| `hackable_character_group_info_list` | `list[int]` | CharacterGroupKey list (u16) |

### Gimmick & Seal

| Field | Type | Description |
|---|---|---|
| `gimmick_info` | `int` | GimmickInfoKey (u32) |
| `gimmick_tag_list` | `list[str]` | Gimmick tag strings |
| `is_all_gimmick_sealable` | `int` | (u8) |
| `sealable_item_info_list` | `list[dict]` | See [SealableItemInfo](#sealableiteminfo) |
| `sealable_character_info_list` | `list[dict]` | See [SealableItemInfo](#sealableiteminfo) |
| `sealable_gimmick_info_list` | `list[dict]` | See [SealableItemInfo](#sealableiteminfo) |
| `sealable_gimmick_tag_list` | `list[dict]` | See [SealableItemInfo](#sealableiteminfo) |
| `sealable_tribe_info_list` | `list[dict]` | See [SealableItemInfo](#sealableiteminfo) |
| `sealable_money_info_list` | `list[int]` | ItemKey list (u32) |
| `delete_by_gimmick_unlock` | `int` | (u8) |
| `gimmick_unlock_message_local_string_info` | `int` | LocalStringInfoKey (u32) |

### Crafting & Transmutation

| Field | Type | Description |
|---|---|---|
| `can_disassemble` | `int` | (u8) |
| `transmutation_material_gimmick_list` | `list[int]` | GimmickInfoKey list (u32) |
| `transmutation_material_item_list` | `list[int]` | ItemKey list (u32) |
| `transmutation_material_item_group_list` | `list[int]` | ItemGroupKey list (u16) |
| `extract_multi_change_info` | `int` | MultiChangeKey (u32) |
| `multi_change_info_list` | `list[int]` | MultiChangeKey list (u32) |

### Drop & Sub-items

| Field | Type | Description |
|---|---|---|
| `max_drop_result_sub_item_count` | `int` | (u32) |
| `use_drop_set_target` | `int` | (u8) |
| `apply_drop_stat_type` | `int` | (u8) |
| `drop_default_data` | `dict \| None` | See [DropDefaultData](#dropdefaultdata). `None` where it would be all defaults (2.04) |
| `default_sub_item` | `dict` | See [SubItem](#subitem) |

### Pages & Inspect

| Field | Type | Description |
|---|---|---|
| `fixed_page_data_list` | `list[dict]` | See [PageData](#pagedata) |
| `dynamic_page_data_list` | `list[dict]` | See [PageData](#pagedata) |
| `inspect_data_list` | `list[dict]` | See [InspectData](#inspectdata) |
| `inspect_action` | `dict \| None` | See [InspectAction](#inspectaction). `None` when absent (2.04) |

### Docking & Inventory Change

| Field | Type | Description |
|---|---|---|
| `docking_child_data` | `dict \| None` | See [DockingChildData](#dockingchilddata) |
| `inventory_change_data` | `dict \| None` | See [InventoryChangeData](#inventorychangedata) |

### Misc Flags

| Field | Type | Description |
|---|---|---|
| `is_editor_usable` | `int` | (u8) |
| `discardable` | `int` | (u8) |
| `unk_post_discardable` | `int` | (u8) 2.05.01: 1 on exactly the items with `item_type` 102 or 103, else 0 |
| `is_dyeable` | `int` | (u8) |
| `is_editable_grime` | `int` | (u8) |
| `is_destroy_when_broken` | `int` | (u8) |
| `item_importance_kind` | `int` | (u8) 2.04: 0 where the old `is_important_item` read 1, 2 where it read 0, 1 on one item |
| `is_wild` | `int` | (u8) |
| `enable_equip_in_clone_actor` | `int` | (u8) |
| `hide_from_inventory_on_pop_item` | `int` | (u8) |
| `enable_alert_system_to_ui` | `int` | (u8) |
| `usable_alert` | `int` | (u8) |
| `discard_offset_y` | `float` | (f32) |
| `respawn_time_seconds` | `int` | (i64). |

### 2.06 schema delta

2.06 moved every static-info row's name into the table header. The `.staticinfoheader` is now `count + ([key][u32 name len][name][u32 offset][u32 size])*`, and each body row opens `[key][u32 row index]` followed by the rest of the 2.05.01 row. The iteminfo fields themselves did not change. What changes for a caller of this API:

- **`string_key` needs the header**: pass `header` / `header_path` to `parse_iteminfo_from_bytes` / `_from_file`; without it `string_key` is `""`.
- **New**: `row_index` (u32) on every item, right after `key`.
- **Unchanged**: every other field, `inventory_info_list` (twelve slots) included.
- **Skill**: `parse_skillinfo_from_bytes` returns `row_indices`, and `serialize_skillinfo` reads it back to write the 2.06 layout.

### 2.04 schema delta

2.04 keeps almost every value and rearranges all of them: the row opens with `string_key` then `key`, a fixed 157-byte block of flags and keys comes next, and empty lists and absent structs shrink to one byte. The field-by-field record is the "ItemInfo (2.04)" section in [`archive/iteminfo-layout-history.md`](archive/iteminfo-layout-history.md). What changes for a caller of this API:

- **Gone**: `quick_slot_index`, `consumable_type_list`, `is_important_item` (see `item_importance_kind`), `unk_pre_pattern_key`, `unk_pre_pattern_flag`, `unk_pre_respawn_flag`, `unk_post_respawn_data_list`, `unk_pre_max_endurance` (see `is_packed_in_vehicle`), and the top-level `unk_pre_respawn_data_list` (now inside `unk_pre_respawn_block`).
- **Can now be `None`**: `drop_default_data`, `sharpness_data`, `inspect_action`. Check before indexing.
- **Now an int**: `unk_texture_path`, `emoji_texture_id`, resolved through `stringinfo`.
- **New**: `docking_child_data_list`, `is_packed_in_vehicle`, `item_importance_kind`, `unk_pre_cooltime_flag`, `unk_pre_packed_item_flag`, `unk_pre_respawn_block`, `EnchantData.unk_post_equip_buffs`, `InspectData.unk_post_inspect_effect_a` / `_b`, `DockingChildData.unk_pre_disable_collision` / `unk_post_summon_tag_a` / `_b`.
- **Corrected values**: `packed_item_info`, `unpacked_item_info` and `convert_item_info_by_drop_npc` were one byte out of step through 2.03. They now hold real item keys.

### 1.05 schema delta

Crimson Desert 1.05 changed the `ItemInfo` layout in two places relative to 1.04:

1. **`ItemIconData` grew by 5 bytes per entry** — a new `icon_path_alt: StringInfoKey` between `icon_path` and `check_exist_sealed_data`, plus a trailing `unk_flag: u8` after `gimmick_state_list`.
2. **A new 5-byte block** (`unk_pre_pattern_key: u32` + `unk_pre_pattern_flag: u8`) was inserted between `convert_item_info_by_drop_npc` and `pattern_description_data_list`. The u32 is always 0 in observed data; the u8 is `1` only for the 48 fish-food items (`Food_Salmon`, `Food_Trout`, `Food_Carp`, …) and `0` otherwise.
3. **`SubItem` accepts a new tag value `15`** — treated as the existing `None` variant (both 14 and 15 carry no payload).

Apart from those, `ItemInfo` is byte-identical to 1.04. The fields named `is_blocked_store_sell`, `is_preorder_item`, `is_has_item_use_data_inventory_buff`, `is_preserved_on_extract`, `respawn_time_seconds`, `max_endurance`, and `repair_data_list` are still present unchanged at the end of the struct.

| Field | Type | Description |
|---|---|---|
| `unk_pre_pattern_key` | `int` | u32 (always 0 in observed data) — new in 1.05. |
| `unk_pre_pattern_flag` | `int` | u8 (1 for fish-food items, else 0) — new in 1.05. |

### Related Items

| Field | Type | Description |
|---|---|---|
| `packed_item_info` | `int` | ItemKey (u32) |
| `unpacked_item_info` | `int` | ItemKey (u32) |
| `convert_item_info_by_drop_npc` | `int` | ItemKey (u32) |
| `look_detail_game_advice_info_wrapper` | `int` | GameAdviceInfoKey (u32) |
| `look_detail_mission_info` | `int` | MissionKey (u32) |
| `item_bundle_data_list` | `list[dict]` | See [ItemBundleData](#itembundledata) |
| `money_type_define` | `dict \| None` | See [MoneyTypeDefine](#moneytypedefine) |
| `reserve_slot_target_data_list` | `list[dict]` | See [ReserveSlotTargetData](#reserveslottargetdata) |
| `destroy_effec_info` | `int` | EffectKey (u32) |

---

## Nested Structs

### LocalizableString

```python
{
    "category": int,  # u8 - localization category
    "index": int,     # u64 - localization table index
    "default": str    # default string value
}
```

### OccupiedEquipSlotData

```python
{
    "equip_slot_name_key": int,          # u32
    "equip_slot_name_index_list": [int]  # list of u8 values (as ints)
}
```

### ItemIconData

```python
{
    "icon_path": int,              # StringInfoKey (u32)
    "check_exist_sealed_data": int,# u8
    "gimmick_state_list": [int]    # list of u32
}
```

### PassiveSkillLevel

```python
{
    "skill": int,  # SkillKey (u32)
    "level": int   # u32
}
```

### ReserveSlotTargetData

```python
{
    "reserve_slot_info": int,  # ReserveSlotKey (u32)
    "condition_info": int      # ConditionKey (u32)
}
```

### SubItem

Variant type with a type tag.

```python
{
    "type_id": int,       # u8 - variant tag
    "value": int | None   # key value or None
}
```

| `type_id` | Meaning | `value` |
|---|---|---|
| 0 | Item | ItemKey (u32) |
| 3 | Character | CharacterKey (u32) |
| 9 | Gimmick | GimmickInfoKey (u32) |
| 14 | None | `None` |

### SealableItemInfo

Variant type with a type tag.

```python
{
    "type_tag": int,       # u8 - variant tag
    "item_key": int,       # ItemKey (u32)
    "unknown0": int,       # u64
    "value": int | str     # depends on type_tag
}
```

| `type_tag` | Meaning | `value` type |
|---|---|---|
| 0 | Item | `int` (ItemKey) |
| 1 | Gimmick | `int` (GimmickInfoKey) |
| 2 | String | `str` |
| 3 | Character | `int` (CharacterKey) |
| 4 | Tribe | `int` (TribeInfoKey) |

### DropDefaultData

```python
{
    "drop_enchant_level": int,                # u16
    "socket_item_list": [int],                # ItemKey list (u32)
    "add_socket_material_item_list": [dict],  # SocketMaterialItem list
    "default_sub_item": dict,                 # SubItem
    "socket_valid_count": int,                # u8
    "use_socket": int                         # u8
}
```

### SocketMaterialItem

```python
{
    "item": int,   # ItemKey (u32)
    "value": int   # u64
}
```

### EnchantData

```python
{
    "level": int,               # u16
    "enchant_stat_data": dict,  # EnchantStatData
    "buy_price_list": [dict],   # ItemPriceInfo list
    "equip_buffs": [dict]       # EquipmentBuff list
}
```

### EnchantStatData

```python
{
    "max_stat_list": [dict],           # EnchantStatChange list
    "regen_stat_list": [dict],         # EnchantStatChange list
    "stat_list_static": [dict],        # EnchantStatChange list
    "stat_list_static_level": [dict]   # EnchantLevelChange list
}
```

### EnchantStatChange

```python
{
    "stat": int,       # StatusKey (u32)
    "change_mb": int   # i64
}
```

### EnchantLevelChange

```python
{
    "stat": int,       # StatusKey (u32)
    "change_mb": int   # i8
}
```

### ItemPriceInfo

```python
{
    "key": int,     # ItemKey (u32)
    "price": dict   # PriceFloor
}
```

### PriceFloor

```python
{
    "price": int,              # u64
    "sym_no": int,             # u32
    "item_info_wrapper": int   # ItemKey (u32)
}
```

### EquipmentBuff

```python
{
    "buff": int,   # BuffKey (u32)
    "level": int   # u32
}
```

### ItemInfoSharpnessData

```python
{
    "max_sharpness": int,    # u16
    "craft_tool_info": int,  # CraftToolKey (u16)
    "stat_data": dict        # EnchantStatData
}
```

### RepairData

```python
{
    "resource_item_info": int,   # ItemKey (u32)
    "repair_value": int,         # u16
    "repair_style": int,         # u8
    "resource_item_count": int   # u64
}
```

### ItemBundleData

```python
{
    "count_mb": int,  # u64
    "key": int        # GimmickInfoKey (u32)
}
```

### MergedPrefabVisualData

```python
{
    "scale": [float, float, float],  # [f32; 3], (1, 1, 1) on prefab-origin rows
    "prefab_names": [int],           # StringInfoKey list (u32)
    "animation_path_list": [int],    # StringInfoKey list (u32)
    "equip_slot_list": [int],        # u16 list
    "tribe_gender_list": [int],      # StringInfoKey list (u32)
    "unk_pre_is_craft_material": int,# u32, 0xeac5e173 (the empty-string hash) on every element read
    "is_craft_material": int,        # u8, flag tail byte 1 (meaning open)
    "use_gimmick_prefab": int,       # u8, flag tail byte 2 (meaning open)
    "unk_post_flag": int             # u8, flag tail byte 3 (meaning open)
}
```

### PageData

```python
{
    "left_page_texture_path": str,               # string
    "right_page_texture_path": str,              # string
    "left_page_related_knowledge_info": int,     # KnowledgeKey (u32)
    "right_page_related_knowledge_info": int,    # KnowledgeKey (u32)
    "unk_page_condition": bytes | None,          # 2.07: inline condition, None or its bytecode
    "unk_post_page_condition": int,              # u8, 2.07: 0 on every page
    "unk_post_right_page_related_knowledge_info": int  # u8, 2.05.01: 0, or 2 on DLC treasure-map pages
}
```

### InspectData

```python
{
    "item_info": int,                              # ItemKey (u32)
    "gimmick_info": int,                           # GimmickInfoKey (u32)
    "character_info": int,                         # CharacterKey (u32)
    "spawn_reason_hash": int,                      # u32
    "socket_name": str,                            # string
    "speak_character_info": int,                   # CharacterKey (u32)
    "inspect_target_tag": int,                     # u32
    "reward_own_knowledge": int,                   # u8
    "reward_knowledge_info": int,                  # KnowledgeKey (u32)
    "item_desc": dict,                             # LocalizableString
    "board_key": int,                              # u32
    "inspect_action_type": int,                    # u8
    "gimmick_state_name_hash": int,                # u32
    "target_page_index": int,                      # u32
    "is_left_page": int,                           # u8
    "target_page_related_knowledge_info": int,     # KnowledgeKey (u32)
    "enable_read_after_reward": int,               # u8
    "refer_to_left_page_inspect_data": int,        # u8
    "inspect_effect_info_key": int,                # EffectKey (u32)
    "inspect_complete_effect_info_key": int         # EffectKey (u32)
}
```

### InspectAction

```python
{
    "action_name_hash": int,          # u32
    "catch_tag_name_hash": int,       # u32
    "catcher_socket_name": str,       # string
    "catch_target_socket_name": str   # string
}
```

### GameEventExecuteData

```python
{
    "game_event_type": int,      # u8
    "player_condition": int,     # ConditionKey (u32)
    "target_condition": int,     # ConditionKey (u32)
    "event_condition": int       # ConditionKey (u32)
}
```

### InventoryChangeData

```python
{
    "game_event_execute_data": dict,  # GameEventExecuteData
    "to_inventory_info": int          # InventoryKey (u16)
}
```

### DockingChildData

```python
{
    "gimmick_info_key": int,                          # GimmickInfoKey (u32)
    "character_key": int,                             # CharacterKey (u32)
    "item_key": int,                                  # ItemKey (u32)
    "attach_parent_socket_name": str,                 # string
    "attach_child_socket_name": str,                  # string
    "docking_tag_name_hash": [int, int, int, int],    # [u32; 4]
    "docking_equip_slot_no": int,                     # u16
    "spawn_distance_level": int,                      # u32
    "is_item_equip_docking_gimmick": int,             # u8
    "send_damage_to_parent": int,                     # u8
    "is_body_part": int,                              # u8
    "docking_type": int,                              # u8
    "is_summoner_team": int,                          # u8
    "is_player_only": int,                            # u8
    "is_npc_only": int,                               # ConditionKey (u32)
    "is_sync_break_parent": int,                      # u8
    "hit_part": int,                                  # u8
    "detected_by_npc": int,                           # u8
    "is_bag_docking": int,                            # u8
    "enable_collision": int,                          # u8
    "disable_collision_with_other_gimmick": int,      # u8
    "docking_slot_key": str                           # string
}
```

### MoneyTypeDefine

```python
{
    "price_floor_value": int,       # u64
    "unit_data_list_map": [dict]    # MoneyUnitEntry list
}
```

### MoneyUnitEntry

```python
{
    "key": int,     # u32
    "value": dict   # UnitData
}
```

### UnitData

```python
{
    "ui_component": str,    # string
    "minimum": int,         # u32
    "icon_path": int,       # StringInfoKey (u32)
    "item_name": dict,      # LocalizableString
    "item_desc": dict       # LocalizableString
}
```
