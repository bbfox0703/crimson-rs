# Dev Log

Append-only history of what shipped, **newest first**. One entry per merged PR, or per PR group that
landed together. **Reading tip:** grep `^## ` for the index, then read from the top.

- **Anchor:** the date the PR merged and its number, `## YYYY-MM-DD (#N) — Title`. There is no
  build number in this repo; `git log --merges` maps a PR to its merge commit. An entry written before
  its PR exists leaves the number out (`## YYYY-MM-DD — Title`); `git blame` on the heading finds the PR.
- **When:** in the same PR as the change, as its last commit, so the history never lags the code. A
  doc-only PR gets an entry too when it changes a rule or a workflow; a typo fix does not.
- **What goes in:** what changed and why, what was measured and how sure it is, what was ruled out or
  is still not established, the test count, and whether the C# editor (CrimsonAtomtic) has anything to
  do. Code comments say what code does; the story of how it got there lives here.
- **Never rewrite an old entry.** If one turns out wrong, say so in a new entry and name the old one.
- **Two PCs:** after `git pull` on the other machine, read the entries newer than the last one you
  saw. That is what changed while you were away, with the reasons.
- **Splitting:** when this file passes about 400 KB, move the older entries, unedited, to
  `docs/archive/dev-log-<yyyy-mm>-pre-pr-<N>.md` (cut on a date boundary), and list the new file
  under "Older entries" below and in the archived list of [`README.md`](README.md).

> **Looking for the current state?** `CLAUDE.md` says what is true now and what carries forward to
> every patch. [`validated-patches.md`](validated-patches.md) records how each game patch's drift was
> found and pinned, and [`c-abi-surface.md`](c-abi-surface.md) lists every bridge. This file records
> *what shipped when, and why*.

-----

## 2026-12-24 — Skill buffs decode in 259 more base entries; seven smaller fixes

Fixes bug 6, the last one, of the "Tests for the code CI never ran" entry below. One of its "low" items
was not low: the skill buff-tail guess went wrong on real tables, not only on made-up ones.

- **Skill buff tails:** the tail size of a buff type is found by trying sizes until the rest of the entry
  parses. With two buffs of a type not seen yet, only a tail that swallowed the second buff fitted, and
  that wrong size was then used for the whole table. Now a candidate size also applies to the later buffs
  of that type in the entry, sizes are learned first from entries with one buff and no inline condition,
  and a buff flag above 1 means a misread. No decoded entry has a flag above 0 any more.
  - Entries kept raw, before → after: 2.07.03 base 308 → 49 of 2,164, `dlc_01` 135 → 50 of 1,706; 2.05.01
    base 304 → 49 of 2,160. Decoded base buffs 3,041 → 4,537.
  - Cross-check: outside three types, every type has one size in all tables of 2.04, 2.05.01, 2.06 and
    2.07.03, base and DLC. Type 45 really varies (its tail can hold a string, `lamp`). Types 87 and 118
    changed with 2.06 and are used once per table; 118 looks like it holds inlined conditions.
  - The probe has a budget of 1,000,000 buffs per search, because a made-up 200 KB entry took 8 s without
    it (0.1 s now). The 2.07.03 base table needs about 1,100.
  - An entry that cannot be decoded and whose tail also passes the validator caps (a text over 2,000 bytes,
    a list over 50) still fails the whole table, as before; more made-up entries can now get there. Live
    data stays under half of each cap, which a test checks.
  - **Not established:** the meaning of any tail, and the exact split for a type used by one entry only.
  - The round trip was byte-identical before and is now. Only `buff_level_list` / `buff_raw_fallback` of
    `parse_skillinfo_from_*` in Python change; the C ABI does not expose buffs.
- **Skill format:** an old-format table whose first buff is null is probed on its next entry.
- **Undecoded ranges** of a save block stay inside the block.
- **Row ranges:** an offset past the file costs its own row only, not the row before it too
  (`entry_ranges`, and the palette table, which had its own copy).
- **`globalgameevent`:** a row is read up to the next one, so a short row has group 0 instead of bytes of
  its neighbour. The other parsers that slice to the end of the file read only the row head.
- **Dye palette:** a pre-2.06 palette of one color keeps its `ConditionInfoKey`.
- **`crimson_paver_read_from_file`** returns `BODY_PARSE` for a stamp it cannot read, as the bytes variant
  does; it returned `IO`. The doc of the bytes variant said trailing bytes are tolerated; they are not.
- **`decrypt_pack_entry`** accepts the block numbered 2^32 - 1. The test compares it with OpenSSL's output.
- **Tests:** 1,042 passed, 0 failed, 48 ignored, with the live 2.07.03 install and saves and without them.
  The skill tests now fail when more than 5 % of the entries stay raw (it was 20 %).
- **CrimsonAtomtic:** no signature changed. A caller of `crimson_paver_read_from_file` that treats `IO` as
  "unknown stamp" should look for `BODY_PARSE`.

## 2026-12-24 — Save encoder: three odd bodies come back whole or are refused

Fixes bug 5 of the "Tests for the code CI never ran" entry below. No known save has any of these shapes;
each was reproduced by a failing test on a hand-built body first.

- **List element stored away from its wrapper:** it was written again inline, so its payload ended up in
  the body twice. It is refused now, as a locator child stored that way already was.
  `ObjectLocatorWrapper::inline_payload` records which one it is. A transplant of such an element into
  another save is refused too, although a copy there would lose nothing.
- **Offset hidden in pad:** a block that carries undecoded pad was refused only when its length changed, so
  two edits that cancel out moved the pad with a stale offset in it. The encoder now compares the block
  with the original one: every field and pad in the same place, and the same pad bytes. An edit that moves
  nothing still goes through, and a block without pad skips the comparison.
- **Mask byte count outside 1..=16:** the decoder still sizes the mask from the schema, but keeps the stated
  count, and the encoder writes it back. `mask_byte_count` in the Python dict is the stated value.
- **`encode_body`** (Rust only) takes the whole original body instead of its prefix and schema bytes.
- **Reviewed** by two independent readers of the encoder and of its callers: no wrong output found.
- **Tests:** 1,036 passed, 0 failed, 48 ignored, with the live 2.07.03 install and saves and without them.
- **CrimsonAtomtic:** nothing to do beyond the refresh an entry below asks for; codes and signatures are
  unchanged.

## 2026-12-24 — PackGroupBuilder writes only archives that read back

Fixes bug 4 of the "Tests for the code CI never ran" entry below, and the `crimson_skillinfo_load_*` gap
the next entry names. Both were reproduced by a failing test first.

- **Now read back:** sibling names that differ inside a multi-byte character (they panicked; shared
  prefixes are cut between characters), a directory with a leading `/`, an empty file behind a chunk over
  the limit, and a group of only empty files (one empty `0.paz` for them to name).
- **Now refused when added (`InvalidInput`):** a directory segment that with its `/` passes 255 bytes, a
  directory path over 4,096 bytes (the reader's limit), and a NUL, which would split the extension table.
- **Found on the way:** a path some thousand directories deep overflowed the call stack and ended the
  process, Python included. Building and freeing the name trie are loops now; the deepest accepted path
  builds on a 128 KiB stack. A file refused for its size no longer starts a chunk that is never written
  (needs a file over 4 GiB; traced, not run), and more than 2 GiB of names is an error.
- **Skill tables:** an index with no rows next to a non-empty body is `BODY_PARSE` in the C ABI, and an
  error in `parse_skillinfo_from_bytes`.
- **Measured:** the PAMT is byte-identical before and after for 68,824 names sampled from 57 live groups.
  No live PAMT needs any of this: 2,201,349 files in 74 groups have no empty file, no non-ASCII name, no
  leading `/`, no zero-size chunk, and no path segment over 124 bytes.
- **Not established:** whether the game accepts an empty file or an empty chunk.
- **Tests:** 1,035 passed, 0 failed, 48 ignored, with the live 2.07.03 install and without it.
- **CrimsonAtomtic:** nothing to do beyond the refresh the next entry asks for.

## 2026-12-24 — A dye slot or DLC table that does not read is an error, not an empty result

Fixes bug 3 of the "Tests for the code CI never ran" entry below. Both paths returned OK with 0 when a
table listed rows and none of them parsed, which is what a layout drift looks like. They now go through
`check_rows`, the check the other table loaders already run, and return `BODY_PARSE`.

- **`crimson_item_part_prefab_load_*` (all four):** the dye slot table is checked before the join. It also
  has to come with its matching 2.06+ header now, as for the dye slot bridge itself.
- **`crimson_{characterinfo,faction_info,factionnode}_merge_dlc_from_bytes`:** the shared merge checks how
  many rows were read, not how many were added, so merging a DLC twice, or one whose keys the base table
  all has, is still OK with 0. The handle is unchanged on refusal. One DLC faction too short for its group
  keys refuses that DLC's table, as it does for the base table. `crimson_knowledgeinfo_merge_dlc_from_bytes`
  shares the code but could not hit this: its rows come from the header alone.
- **Not affected:** a table that lists no rows (`partprefabdyeslotinfo.dlc_01` is one) is still OK.
- **Swept:** an independent read of every loader and merge in `src/c_abi` found one more of this kind, not
  fixed: `crimson_skillinfo_load_*` accepts a header with a zero count next to a non-empty body and gives a
  handle with 0 skills. It takes a zeroed or damaged header; found by reading, not run.
- **Still not caught:** rows dropped one at a time in a table that otherwise reads. The live tests pin
  those counts.
- **Tests:** 1,030 passed, 0 failed, 48 ignored, with the live 2.07.03 install and without it.
- **CrimsonAtomtic:** refresh the vendored copy; no API change. Its callers already treat a failed load or
  merge as "skip this table" and note the failure, so a drift now shows up there.

## 2026-12-24 — Transplant refuses an element whose class the two saves define differently

Fixes bug 2 of the "Tests for the code CI never ran" entry below. `crimson_save_transplant_list_element`
documents that both saves must define the element's classes alike and that a difference returns
`MUTATION_INVALID`, but only the re-decode after the insert stood behind that, and bytes laid out for one
definition often still decode under another. The call now compares the definitions first.

- **What is compared:** every class the element carries (its own, nested list elements, inline children):
  field name, type, kind, size and order. Classes around the list, or of parts the element does not have,
  do not count. The target is untouched on refusal, also inside a deferred batch, where the refusal used
  to come from the commit and undid the whole batch.
- **It happens with real saves:** across the private fixtures and this PC's live saves, 29 of 120 classes
  have more than one definition, `ItemSaveData`, `MercenarySaveData` and `InventorySaveData` among them.
  Moving a `_mercenaryDataList` element from a save whose schema has 108 classes to one with 105 returned
  OK before and is refused now; the other direction and `_inventorylist` were refused already. Between
  saves of one shape both lists still transplant.
- **Stricter than before:** an element whose class only gained or lost a field its bytes do not show could
  be accepted and is refused now. `crimson_save_list_insert_element_template` carries elements across
  patches.
- **Tests:** 1,027 passed, 0 failed, 48 ignored, with the live 2.07.03 install and without it.
- **CrimsonAtomtic:** refresh the vendored copy. The signature and codes are unchanged, but a transplant
  between saves of different patches can now return `MUTATION_INVALID` (-19) where it returned OK.

## 2026-12-24 — Inserting into an emptied object list writes its count where the game does

Fixes bug 1 of the entry below. A list with no elements has an all-zero header, which the decoder
labelled `zero4_count_u32`; the insert paths then wrote the new count at byte +4 instead of +1. The
decoder now labels a header with count 0 `zero1_count_u24`, so every insert path is right at once.

- **Which position is right:** in 80 real saves (the private fixtures and this PC's live saves) all
  430,387 object lists are `zero1_count_u24` and none is `zero4_count_u32`. None is empty either: the
  game marks such a list absent.
- **Who was affected:** a list our own edits had emptied, then filled again by
  `crimson_save_transplant_list_element`, `crimson_save_list_insert_element` or
  `crimson_save_list_insert_element_template`. Each failed the new test before the fix, on a list emptied
  by a remove and on one empty at load. Our decoder read the result back, so no call reported it. Inside
  one deferred batch the old label was kept and the count was right.
- **Not established:** what the game does with a save holding the wrong count, or with a present, empty
  list, which removing the last element still leaves. Neither was tried in the game.
- **Visible change:** the block JSON and the Python dict name an empty list's variant `zero1_count_u24`.
- **Tests:** 1,026 passed, 0 failed, 48 ignored, with the live 2.07.03 install and without it.
- **CrimsonAtomtic:** refresh the vendored copy; no API change. A save already written with a wrong count
  is not repaired by loading it.

## 2026-12-24 — Tests for the code CI never ran: production line coverage 31.6% → 99.1% without the game

Test code only; no production code changed.

- **Why:** most tests need the live install or the private saves and return early without them, so a
  green CI said little. Measured with `-C instrument-coverage`, lines in test code left out: of 17,971
  production lines (`--features c_abi`) a run without install, fixtures and live saves reached 5,683
  (31.6%), and a run with all of them 14,027 (78.1%). `c_abi/mod.rs` (7.7%), the save decoder and
  encoder, iteminfo and the table bridges were the largest gaps.
- **What:** `src/test_synthetic.rs` writes static-info tables (2.06 and older row heads) and save files
  by hand from the documented layouts, without the crate's encoders. 568 new tests use it or stand alone, in the
  modules they test and in `c_abi/save_abi_tests.rs`, `c_abi/bridge_tests.rs`,
  `item_info/test_rows.rs` and `skill_info/test_rows.rs`. Coverage is now 17,802 lines (99.1%) without
  the install and 17,840 (99.3%) with it.
- **Checked by mutation:** 253 deliberate faults in the newly covered code. 170 were caught at once; the
  tests were strengthened for the rest, except faults that change nothing observable and three left on
  purpose: the source of `inventory_key` for two record kinds (the doc and the code disagree) and one
  term of `yaw_from_quat` that shows only on tilted rotations.
- **Left uncovered:** 169 lines, mostly `gamedata_layout.rs` (reads the install), errors that need more
  than 4 GiB of input, and defensive branches. The Python bindings (`python.rs`, `python_traits.rs`) are
  not in these numbers: no test compiles them.
- **Bugs found, reproduced, not fixed and not pinned by a test:**
  1. **Inserting into an empty object list writes the count in the wrong place.** The all-zero header of
     a present, empty list is classified `zero4_count_u32`, so `update_object_list_count_in_header` puts
     the count at byte +4 instead of +1. Remove a list's only item and transplant it back: the body
     differs from the original in those two bytes. Our decoder reads it back as one element; a reader of
     tag + u32 count sees 16,777,216. Reproduced with `crimson_save_transplant_list_element`; the insert
     and element-template paths use the same helper and were not run. Not tried in the game.
  2. `crimson_save_transplant_list_element` returns OK with shifted values when the target save declares
     a field narrower than the source does; the doc promises `MUTATION_INVALID`.
  3. `crimson_item_part_prefab_load_*` returns OK with 0 items when the dye slot table does not parse,
     and `*_merge_dlc_from_bytes` returns OK with `added` 0 when a DLC table lists rows but none parse.
     Both would hide a layout drift.
  4. `PackGroupBuilder`: two sibling names that differ inside a multi-byte character panic; a leading
     `/`, a 255-byte directory segment below the root, or an empty file after a chunk larger than the
     limit builds a PAMT that does not parse; a group of only empty files is refused as "no files".
  5. Encoder, on bodies no known save has: a list element whose payload is away from its wrapper is
     re-emitted twice; an offset hidden in pad goes stale when two edits keep the block's length; an
     implausible mask byte count is replaced.
  6. Low: `compute_undecoded_ranges` can report a range outside its block; one bad row offset also drops
     the valid row before it (`entry_ranges`); a short `globalgameevent` row reads into the next one;
     two skill buff-tail heuristics (an old-format table whose first buff is null, an unseen buff type);
     a pre-2.06 palette of one color loses its condition; `crimson_paver_read_from_file` returns `IO`
     where the bytes variant returns `BODY_PARSE`; `decrypt_pack_entry` refuses the last block before the
     counter wraps.
- **Tests:** 1,024 passed, 0 failed, 48 ignored, with the live 2.07.03 install and without it. Not run on
  Linux, which is what CI uses.
- **To measure again:** `rustup component add llvm-tools`, build with
  `RUSTFLAGS="-C target-feature=+crt-static -C instrument-coverage"` into its own `CARGO_TARGET_DIR`, run
  the test exe with `CRIMSON_GAME_ROOT`, `CRIMSON_FIXTURES_DIR` and `LOCALAPPDATA` set to a folder that
  does not exist, then `llvm-profdata merge` and `llvm-cov export -format=lcov`.
- **CrimsonAtomtic:** nothing to do for this change. Bug 1 can affect a save it edits; it needs the fix.

## 2026-12-17 — 2.07.03: the item-remove script works in the game

Correction to the "Not established" line of the 2.07.03 entry below: the maintainer ran
`INJECT_ITEM_REMOVE_NO_DEC`, with its new AOB (the seven hooked bytes `48 89 53 10 4C 89 D8`), in
2.07.03, and it works. The other CE scripts have not been reported on for 2.07.03. No code changed;
CrimsonAtomtic: nothing to do.

## 2026-12-17 — Crimson Desert 2.07.03: exe only; the item-remove AOB is its seven hooked bytes

Paver `2/7/3`, build `0xb0b8a548`, `dlc_01` revision 16, Steam build 27471360, installed 2 h 22 min after
2.07.02. No code changed in this repo.

- **How it was checked:** the patch rewrote groups `0010`, `0013`, `0014`, `meta` and the exe, not `0008`
  (base or `dlc_01`). The archived tables and English PALOC are byte-identical to 2.07.02, and so are
  the export (`ok=8,369 leftover=0 fail=0`), all 65 key snapshots (`gamedata-keys-2.07.03/`) and the key
  array `dump_item_keys.py` read from the running game (8,369 = its owner's count, the header order).
  `keys-2.07.03*.txt` equal the 2.07.02 files; CE item IDs are unchanged.
- **AOBs:** against the 2.07.02 exe, every main-section point stayed where it was (+0), and the
  pet-friendship AOB is MULTI as before. `INJECT_ITEM_REMOVE_NO_DEC` was MISSING. Its point moved +0x1052A0
  inside the Denuvo section, and the store after the hook, a plain `mov dword [r11],0` since 2.07, is
  obfuscated again (`mov ebx,[rel]; add ebx,0x76B70001; mov [r11],ebx`). The table's AOB
  (`?? 89 ?? 10 ?? 89 ?? ?? C7 ?? 00 00 00 00 48 83`) needed that store. The seven hooked bytes and the
  code in the 0x50 bytes before them are unchanged, and the script replays only those seven bytes, so the
  AOB became `48 89 53 10 4C 89 D8`: one hit in the 2.07, 2.07.01, 2.07.02 and 2.07.03 exes, and one in
  the running game (AOBMaker `live hook-state`, read-only). Its `raw AOB` comment was regenerated from the
  2.07.03 exe, and `update_ce_aob.py --write --accept` rewrote the comments of 22 AOBs. AOBMaker's
  `ct check` gives the same result as `update_ce_aob.py` (CHECK 1, MULTI 1, OK 22).
- **CE table:** `update_ce_table.py` set the stamp and the credits header to 2.07.03; nothing else moved.
- **Saves:** slot102 and slot107, written on 2.07.03, decode with no undecoded range; slot102 has the
  schema of the 2.07.01 `slot0`.
- **Archive:** `X:` and the Google Drive copy hold 2.07.03 (verified by hash); the Google Drive copy dropped
  2.07, which stays on `X:`, and keeps 2.07.01, 2.07.02 and 2.07.03.
- **Tests:** 456 passed, 0 failed, 48 ignored, with the live 2.07.03 install.
- **Not established:** that the CE scripts, `INJECT_ITEM_REMOVE_NO_DEC` included, behave in 2.07.03; that
  is only seen in the game.
- **CrimsonAtomtic:** nothing to do. No API or behaviour change, and the version gate passes 2.07.03.

## 2026-12-17 — Crimson Desert 2.07.02: content only; three row pins moved; the CE table's credits version is stamped

Paver `2/7/2`, build `0x019cf167`, `dlc_01` revision 15, Steam build 27464221 (2026-12-17). No parser code
changed, and `PARSER_MIN_GAMEDATA_PATCH` stays 0.

- **How it was checked:** the 2.07.02 tables, English PALOC and exe are archived and compared with 2.07.01
  by hash. Unlike 2.07.01, group `0008` was rewritten: 245 of 277 base static-info files, 173 of 223
  `dlc_01` files and 28 of 45 English PALOC files are byte-identical. Every changed table still parses and
  round-trips; only row-count pins and two `KNOWN_BODY` rows tripped.
- **iteminfo:** five base rows were added at rows 1,171–1,175 (1007082–1007086, Christmas tree and gift box
  props), also in `iteminfo.dlc_01`, and one DLC-only row (1007081 `Item_BlackMarket_Ocean_SmuggleBox`).
  No existing base row changed; 80 `iteminfo.dlc_01` rows changed values at the same size.
  `export_for_ce.py` gives base `ok=7,073`, `dlc_01` `ok=1,296`, `leftover=0 fail=0`.
- **Pins moved:** `globalgameevent` 191 → 194 rows. The `RoyalSupply` group (0x4241) was reworked:
  `RoyalSupply_Dem` (0x4309) and `_Del` (0x430a) were removed, and `_Her_Dem`, `_Her_Dem_Del`,
  `_Her_Dem_Del_Var`, `_Her_Var` and `_Her_Dem_Var` added. Every row is still in a known group, and the group
  key and paloc offsets read as before. The two `KNOWN_BODY` tables now pin `_Her_Dem` and
  `_Her_Dem_Del_Var` in place of the removed rows. `itemgroupinfo` 1,688 → 1,689, `stringinfo` 33,861 →
  33,866.
- **Key lists:** `gamedata-keys-2.07.02/` (65 files, 237,171 keys); also changed: stageinfo +3,
  gimmickinfo +5, `storeinfo.dlc_01` 247 → 315, `stringinfo.dlc_01` +25. `storeinfo` (+99 KB) and
  `factionnode` (−27 KB) changed inside rows only. `dump_item_keys.py`, at the title screen, read 8,369
  keys (owner count 8,369) equal to the header order, and wrote `keys-2.07.02.txt` /
  `keys-2.07.02-dlc_01.txt` (7,073 + 1,296) and `keys.txt`.
- **CE table:** 7,193 CE item IDs moved (every base key after row 1,170, and the DLC-only ones).
  `update_ce_table.py` rewrote the 16 item defines in two scripts and the dropdowns, with 0 warnings, and
  the ranges keep their members. Names: the English "Ledgermain" items became "Legerdemain"; a few
  items were renamed in Italian, Brazilian Portuguese, Spanish and Traditional Chinese.
- **Credits version:** the maintainer added the game version to the table's last group header
  (`"Crimson Desert v2.07.01 / <site> / CE 7.6+"`). `update_ce_table.py` now sets it with the stamp and
  reports it, and leaves a header without a version alone.
- **AOBs:** against the 2.07.01 exe: 22 OK, the pet-friendship AOB MULTI as before, and
  `INJECT_ITEM_REMOVE_NO_DEC` CHECK. It moved +0x2FE280 inside the Denuvo section. Read side by side,
  the instructions from 0x50 bytes before the hook to the function's `int3` are the same, apart from
  rip-relative addresses; the 72% context score comes from the filler after it. It was accepted and the
  comments of 22 AOBs regenerated.
- **Paths:** My-Cheat-Tables renamed its `Crimson Desert` folder to `Crimson Desert Enhanced`. The docs and
  the usage lines of `update_ce_table.py`, `update_ce_aob.py` and `dump_item_keys.py` follow.
- **Saves:** two saves written on 2.07.02 (slot102, slot107) decode with no undecoded range (1,078 and
  1,091 blocks), and slot102 has the same schema as the 2.07.01 `slot0`.
- **Archive:** `X:` and the Google Drive copy hold 2.07.02 (verified by hash). The Google Drive copy
  dropped 2.06.01, which stays on `X:`, and now keeps 2.07, 2.07.01 and 2.07.02.
- **Tests:** 456 passed, 0 failed, 48 ignored, with the live 2.07.02 install (7 failed before the pins moved); strict clippy clean.
- **Not established:** that the CE scripts behave in 2.07.02, which is only seen in the game.
- **CrimsonAtomtic:** refresh the vendored copy for the moved test pins; no API change, and the version
  gate passes 2.07.02. A save that holds `RoyalSupply_Dem` or `_Del` (0x4309 / 0x430a) now shows an
  unnamed global game event key.

## 2026-12-11 — Crimson Desert 2.07.01: content only; the item key dump ends at the array's count

Paver `2/7/1`, build `0xa35cf97b`, `dlc_01` revision 14, Steam build 27311695 (2026-12-11). The patch
notes list a crash fix and a shotgun sound fix. No parser code changed, and `PARSER_MIN_GAMEDATA_PATCH`
stays 0.

- **How it was checked:** the 2.07.01 tables, English PALOC and exe are archived and compared with 2.07
  by hash. The patch did not rewrite base group `0008`: all 277 base static-info files and the 45 English
  PALOC files are byte-identical. In `dlc_01` three files differ by one byte each: one condition was
  rekeyed 0xF8007 → 0xF8008 (`conditioninfo.dlc_01` header and body) and the `gameeventhandler.dlc_01`
  reference to it followed. The condition is `QuestKey(…_DragonKillCastle) || QuestKey(…_FlameKnights)`;
  neither key is in the base table, so why it moved is open.
- **Export and CE table:** `export_for_ce.py` gives `ok=8,363 leftover=0 fail=0`, and its output
  (items.jsonl, `ce_item_data.tsv`, all 15 languages) is byte-identical to the 2.07 export, so CE item
  IDs are unchanged. `update_ce_table.py` changed only the stamp (`game ver. 2.07.01`). All 65 key
  snapshots in `gamedata-keys-2.07.01/` equal 2.07's.
- **AOBs:** `update_ce_aob.py` against the 2.07 exe: 22 OK (most moved +0xD0), the pet-friendship AOB
  MULTI as on 2.07, and `INJECT_ITEM_REMOVE_NO_DEC` CHECK. That one moved −0x36BC00 inside the Denuvo
  section. The 7 hooked bytes and the 14 instructions before them are unchanged, and the AOB has one hit;
  the 72% context score comes from the Denuvo filler after the function's `ret`. It was accepted and every
  `ORIGINAL CODE` comment regenerated. The stub target of `INJECT_FAST_ENEMY_KILL_CHK2` lost one
  obfuscated sequence (`mov esi,[rel]; add esi,-0x50; lea r14,[rdi+rsi]` became `lea r14,[rdi+0x18]`); the
  script hooks the stub, not that body.
- **Archive:** the Google Drive copy (`bin_backup`, `exe-backup`) is now kept on both PCs with the three
  newest versions only; 2.06 left `bin_backup` there and stays on `X:`. The machine notes in
  `scripts/CLAUDE.md` say so, and step 0 of the runbook copies a new version there.
- **Keys:** `keys-2.07.01.txt` / `keys-2.07.01-dlc_01.txt` (7,068 + 1,295) equal the header order and the
  2.07 lists; `keys.txt` is unchanged.
- **Why the CE dump ran past the end:** it stopped only at a null object pointer (`+0x20`), and the heap
  after the array is not cleared. Read from the running game (`ReadProcessMemory` only): elements
  8,363 and 8,364 are leftover data (object pointer `0x34FFA82E2051`, not aligned; `+0x2C` = 0x5F83, where
  every element has 0), then `0xFF` fill. The array's owner holds `[u64 data][u32 count = 8,363][u32
  capacity = 10,602]`. All 8,363 elements pass three checks (object pointer 0x40-aligned, `+0x08`
  pointer 0x10-aligned, `+0x2C` zero) and the first leftover fails all three. `+0x18` is a u8 table id
  (the documented u16 read the next byte too), and 8,202 elements carry 1 = 6,907 overrides + 1,295
  DLC-only.
- **The fix, in two dumpers:** `Dump in-game item key array.CEA` (My-Cheat-Tables) now walks while the
  checks pass, finds the owner by scanning for the array's address, and writes nothing when the two ends
  differ. The new `scripts/dump_item_keys.py` does the same from outside the game, read-only, then
  compares the dump with the header order and writes the `data\keys*.txt` files; two to three minutes,
  two scans of writable memory. Its dump equals the first 8,363 lines of the maintainer's CE dump. The
  CEA's Lua was run in Lua 5.5 (lupa) with CE's read functions backed by the same read-only access and
  gave the same 8,363 keys, but it has not been run in Cheat Engine itself.
- **Tests:** 456 passed, 48 ignored, with the live 2.07.01 install.
- **Title screen:** after a restart, at the title screen, `dump_item_keys.py` found the array at a new
  address with the same 8,363 keys and owner count, in 1 min 42 s (2 min 34 s in a save).
- **Not established:** that the CE scripts behave in 2.07.01; that is only seen in the game.
- **CrimsonAtomtic:** nothing to do. No API or behaviour change, and the version gate passes 2.07.01.

## 2026-12-11 — update_ce_aob.py: the CE table's AOBs checked offline against a new build

The CE table's AOB scripts were re-checked by hand on every patch, in the running game, and their
`ORIGINAL CODE` comments rewritten by hand. `scripts/update_ce_aob.py` does the checking and the
comment rewriting offline, from two `CrimsonDesert.exe` files on disk.

- **Why offline works:** Denuvo does not encrypt the code on disk. The table's comments, captured in
  the running 2.06.01 game, equal the 2.06.01 exe's bytes at the same RVA in every block that belongs
  to that build. Denuvo renames the PE sections per build (`.shared` → `.bss` for the main code), so
  code is found by the executable flag.
- **What it checks per `aobscanmodule`:** hit count in both exes; the overwritten instructions (from
  `readmem` / `reassemble` / `db`) start, end and decode the same at the new point; the 16
  instructions on each side, as shapes with code and data addresses masked. An AOB without a hit is
  relocated from masked instruction windows (near the old point, then the whole exe) and gets a
  suggested unique AOB. `--write` regenerates the comment blocks (same instruction counts; the lines
  between the INJECTING markers keep CE's own wording) and the addresses in the `// <instruction>`
  line above each `reassemble`. It never touches an AOB or code.
- **Format:** Iced's NASM formatter plus AOBMaker's `// signed:` rule (ported from its
  `SignedImmediateAnnotator`) reproduces 2,698 of 2,709 lines of the 2.06.01 blocks from the 2.06.01
  exe. The 11 others are one block pasted in CE's syntax.
- **2.06.01 → 2.07 run:** 19 `OK` (main code moved up by +0xBA80 to +0x2C030); `MULTI` 1 (pet
  friendship: two hits in both builds, the first one's frame grew `rbp+548` → `+598`, outside the
  patched bytes); `CHECK` 1 (`INJECT_FAST_ENEMY_KILL_CHK2`, in the second executable section, moved
  −0x5650AE, identical up to the function's `ret`); `MISSING` 1 (`INJECT_ITEM_REMOVE_NO_DEC`, moved
  −0x897550 to `+D6425B0`: the obfuscated `mov ebx,0CEB2DBE4` / `add ebx,[rel …]` store after it
  became `mov dword [r11],0`, and the AOB's last byte was that constant; its 7 patched bytes are the
  same); `BROKEN` 1 (`INJECT_GET_HP_1_3`, no hit on 2.06.01 either, disabled in the table). The
  comments of 21 scripts were rewritten (the 19 plus the two checked by hand); every rewritten line
  matches the 2.07 exe. The maintainer then fixed `INJECT_ITEM_REMOVE_NO_DEC`'s AOB by hand.
- **Stub hooks:** a function Denuvo moved into its section keeps a stub at its old main-section
  address, a 5-byte `jmp` to the moved body followed by filler that differs per build, and the main
  section's callers call the stub. `INJECT_FAST_ENEMY_KILL_CHK2` (stub `+1A13ED0` → `+B4897A0`, 6
  main-section callers) now hooks the stub. A Lua block finds it through two caller AOBs that end in
  the `call` (each unique in 2.06.01 and 2.07, and both builds' calls reach their stubs) and
  registers the hook name at the call target. The cave calls the original body, then runs the old
  rules. That gives the same result as the old mid-function hook, because the store it patched
  (`[stat+08]`) is the function's last write before `ret`. The HP-only test now reads the stat's
  `u16` kind at `[obj+0]` (the `statusinfo` row: 0 Hp, 25 Stamina, 26 Mp, consistent with the old
  address-nibble test, which matches when the per-character stat array, stride 0x90, is
  256-aligned); `i_fek_hp_check = 0` restores the nibble test. The maintainer checked it in the
  game on 2.07.
- **`INJECT_ITEM_REMOVE_NO_DEC` stays in the Denuvo section.** The same rewrite (stub `+277E5F0` →
  `+D6424F0`, 7 main-section callers; the cave ran only when the result word was 0, the store's only
  path) did not catch dropping an item in the game: 20 sugar cubes dropped below 19 were not kept.
  The old hook inside the function body does catch it. So the drop path presumably reaches the
  function from inside the Denuvo section, through one of its 2 direct callers there (`+C9EAEB9`,
  `+D617357`), but this is not traced. The maintainer notes that the Black Desert engine keeps a
  client and a server item count, and that changing only the client one never works. The script
  was restored to its committed form.
- `update_ce_aob.py` reads the Lua block (`local hook = …` / `local callers = {…}`), checks
  every caller, compares the jumped-to function as a whole (95–97 % the same, 2.06.01 → 2.07), and
  writes the whole comment block (caller, stub between the markers, function body).
- **Not established:** that the other scripts behave in 2.07; that is only seen in the game. For
  the stub hook, also not established:
  - that `[obj+0]` is the stat kind. This is inferred from the code: `movzx edx,word [rcx]` indexes
    the status definition table.
  - whether the stat function's 2 direct callers inside the Denuvo section (`+B455A98`,
    `+B483F72`) handle anything the script needs. They skip the stub, the way the item drop did.
- **Exe archive:** the 2.07 exe is kept at `X:\Crimson Desert\exe-backup\2.07\bin64\`; the runbook
  (`scripts/CLAUDE.md`, step 0) now keeps each new build's exe.
- `iced-x86` is a one-off `uv run --with` package, not a project dependency. No Rust change; tests
  unchanged. CrimsonAtomtic: nothing.

-----

## 2026-12-11 — 2.07: the dlc_01 keys that left with the patch

The 2.07 entry below (#137) counted the removed DLC items but not the other `dlc_01` tables. The
CrimsonAtomtic session found six missions a 2.06.01 save still holds that no 2.07 table names; a diff
of every key snapshot (`data/gamedata-keys-2.06.01/` against `-2.07/`) found the rest.

- **Gone from the game:** `missioninfo.dlc_01` −6 (1004818–1004823, `Mission_MiniGame_Ceelo*`),
  `gimmickinfo.dlc_01` −16 (the cliff buildings' gimmicks, beside the 16 items already recorded). No
  2.07 table, base or DLC, holds these keys, so they read as unnamed keys in an older save.
- **Only the DLC copy removed:** `questinfo.dlc_01` −5 (`Contents_MiniGame_*_Mission`), `skill.dlc_01`
  −5 (75087–75091), `storeinfo.dlc_01` −8 (`Store_*_General`). The base tables still hold all 18, so
  names resolve with or without the DLC merge.
- **Added:** `questinfo.dlc_01` +1, `storeinfo.dlc_01` +2, `gimmickinfo` +4 / `.dlc_01` +37, `skill` +1.
- `validated-patches.md`'s 2.07 row now lists these. Doc only; no code or test changed.
- **CrimsonAtomtic:** nothing beyond what it already did (MissionKey coverage baseline 5 → 11).

-----

## 2026-12-11 — Crimson Desert 2.07: an inline condition in iteminfo's PageData

2.07 (paver `2/7/0`, `dlc_01` revision 13, Steam build 27279318) moved one iteminfo layout: every
`PageData` element gained an inline condition and a `u8` before its trailing byte. Nothing else crimson-rs
reads changed shape. Details and the evidence are in the 2.07 row of
[`validated-patches.md`](validated-patches.md).

- **Pinned how:** per-row size deltas from the 2.06.01 and 2.07 headers, byte diffs of single rows, and the
  page counts from a 2.06.01 sibling build. Only one page has a condition (1000604
  `Quest_WantedPaper_0103`, `CompleteMission(Mission_Dem_Wanted_Criminal_Henrik)`); its 12-byte bytecode
  equals the form `conditioninfo` holds for `CompleteMission` rows. That fixes the order [condition][u8].
- **Code:** `item_info::InlineCondition` (`None`, or the bytecode). The bytecode has no length and each
  condition function has its own argument layout, so a row holding one is read by trying lengths 1–1024
  until the row parses: against the header's row end in `parse_iteminfo_with_header`, and in body-only reads
  by the next row also reading (`item_info::read_item` / `read_item_tracked`, now used by every body-only
  caller). `ItemInfo::read_from` alone fails on such a row. Python: `unk_page_condition` is `None` or
  `bytes`; `export_for_ce.py` writes it to `items.jsonl` as hex.
- **Gate:** `PARSER_TARGET_GAMEDATA_MINOR` 6 → 7, patch floor 0; a 2.06.x install no longer passes.
- **Content:** base rows 2,183–2,365 and 2,805–2,814 reordered (same keys); `iteminfo.dlc_01` lost 16
  DLC-only rows, so DLC-only items are 1,295 and 1,349 CE IDs moved (CE table updated, 0 warnings).
  Pins moved: `itemgroupinfo` 1,688 rows, `stringinfo` 33,861. The CE dump of the running game agrees with
  the header order on all 8,363 keys (`keys-2.07.txt`, `keys-2.07-dlc_01.txt`; two garbage keys after them cut).
- **Not established:** what the new `u8` after the condition means (0 everywhere), and whether a probe can
  pick a wrong length on some future row (it takes the shortest length that reads; the bytecode would have
  to end in bytes that also read as the fields after it).
- **Tests:** 456 passed, 48 ignored (+3, the `InlineCondition` probe); strict clippy clean. Two 2.07 saves
  (slot102, slot107) decode with no undecoded range (1,078 and 1,091 blocks): no save-body drift seen.
- **Dependencies:** `serde_json` 1.0.149 → 1.0.157 in `Cargo.lock` for RUSTSEC-2026-0649 / -0650 / -0659
  (published 2026-12-06), which failed `cargo audit`. No feature set builds it, so no code changed.
- **CrimsonAtomtic:** refresh the vendored copy and the minor-7 gate. 1,349 CE item IDs changed (the 193
  reordered base rows and 1,156 DLC-only rows).

## 2026-12-03 — The marriage editing rule binds the UI, not the C ABI

The maintainer's rule (an ordinary NPC's Divorced → no relationship, nothing else) is the C# editor's
UI policy. The C ABI stays open: what a user writes to an NPC's or a witch's marital data is their own
responsibility. The doc said only "what an editor may write", which could read as the ABI refusing the
rest.

- **Checked:** no code path in `src/` treats `_npcMaritialStateDataList` or the witches' keys
  (1002938–1002941) specially; the save writers accept any value on any block.
- **Docs:** "Marriage (2.04+)" in [`c-abi-surface.md`](c-abi-surface.md) now says so, and lists what a
  direct write does not handle: the second affinity copy, the witches' quests, and an NPC with no
  `FieldNPCSaveData` row.
- **Code:** none. **Tests:** unchanged (453 passed, 48 ignored).
- **CrimsonAtomtic:** nothing to do; the UI keeps the rule.

## 2026-12-01 — Marriage states confirmed from saves; a divorce can be reset

The maintainer married Kliff to Dalia, travelled together and divorced, keeping a save at each
stage. They are in `crimson-rs-private` (`saves/2.06.01/marriage/`, merged as `be3a166`, `f732de1` and `659ad1e`). This corrects the entry below, which had no save with a
relationship.

- **Confirmed:** Dating = 1 from the first flirt (affinity 20), Married = 2 after the wedding (affinity
  100), Divorced = 3. `_isParty` is travelling together, and stayed set after a divorce made on the way. A
  divorce clears the affinity in both copies and leaves trust at 100. `_affinityList` follows the marital list's order, Kliff first.
- **New:** trust and affinity are kept a second time in `FriendlySaveData`, keyed by `_characterKey`, for
  35 of the 234 NPC rows. Dalia had no `FieldNPCSaveData` before the first flirt.
- **Side effect:** three witch romance quests (Bari, Areciel, Elowen) and their missions go from state 2 to
  3 with the wedding and back to 2 with the divorce, so state 3 is a suspension. No inventory item, house
  entry or playable-side field changed with either.
- **Residence:** the spouse moved into Kliff's only house without any field changing for it, so it seems to
  follow from the house's owner.
- **Not established:** the residence with several houses, and which of the two affinity copies the game
  reads. Damiane's and Oongka's affinity slots follow from
  the order alone.
- **Editing (the maintainer's decision):** offer Divorced → no relationship for ordinary NPCs only. No
  marrying, no ending a marriage, nothing on the four witches ("Marriage" in
  [`c-abi-surface.md`](c-abi-surface.md)). The existing batch call does it. Tried in the game: the edited save loads and
  Dalia can be courted again (Dating, affinity 20). A second wedding was not tried.
- **Seen with it:** a second NPC, "Stranger" (4012 `NHW_MiddleCitizen_4012`), was in the tavern after the
  reset. It stands there in the unedited divorced save too, with Dalia, so the edit did not cause it. The
  maintainer did not see it at the counter in the married save. Its save record exists only after talking
  to it. Why it is there (a stand-in, the time of day) was not traced.
- **Without the reset:** in the unedited divorced save Dalia is at the tavern and offers no affinity
  interaction.
- **Docs:** the Marriage section had been inserted inside the faction section in #134; it now follows it.
- **Code:** tests only, `marriage_stages_fixture` and `marriage_divorce_reset_fixture` (both skip without
  the private repo).
- **Tests:** 453 passed, 48 ignored (+2); strict clippy clean.
- **CrimsonAtomtic:** nothing to vendor. Show the state; write only the reset above.

## 2026-12-01 — Marriageable characters through the C ABI

The maintainer asked whether the 2.04 romance system can be read: current marriages, and who can be
married. Both can; only the second needed code.

- **New:** `crimson_characterinfo_lookup_marriageable` (`_isMarriageable`, one byte of the characterinfo
  row's fixed head; `MARRIAGEABLE_AT`). Merged DLC rows are included. Additive.
- **How the byte was pinned:** the order of the loader's read-error messages in the 2.06.01 executable
  puts `_isMarriageable` 25th after `_staticInfoIndex`, and the byte there is a bool on every row, the same
  per character in all six versions from 2.04 to 2.06.01. It is set on humans and orcs plus one dwarf row,
  on no row named `Child`, and on the four witches' `_Store` rows.
- **Measured (2.06.01):** 2,680 characters (2,621 base, 59 DLC-only), all with a PALOC name (396 distinct).
  No base `Faction_Graymane` row has it. Of the 233 NPCs in one live save, 134 have a marriageable row.
- **Marital state:** already decodable, `FieldNPCSaveData._npcMaritialStateDataList`, one entry per
  playable character ("Marriage" in [`c-abi-surface.md`](c-abi-surface.md)). Single 0 / Dating 1 /
  Married 2 / Divorced 3 is the order the game registers the names in; only Married = 2 has a second
  source, the condition `MaritalState(Married)`.
- **Not established:** no save with a relationship exists yet, so no value but the absent default was
  seen. `_isParty`, the order of the `_affinityList` entries and the spouse's residence were not traced,
  nor which interaction uses the marriage conditions.
- **Tests:** 451 passed, 48 ignored (+1), with the live 2.06.01 install; strict clippy clean.
- **CrimsonAtomtic:** re-vendor to use it. Show the state if wanted, but do not write it before a before /
  after pair of saves confirms the values.

## 2026-12-01 — Every item icon through the C ABI

Asked for by CrimsonAtomtic. 2.06.01 gives 1007080 `PS_Portal_Lantern` three icons (lit, auto, default),
but group `0012` ships a texture only for the default one, and `crimson_iteminfo_lookup_icon_path_hash`
returns entry 0, the lit one.

- **New:** `crimson_iteminfo_icon_count` and `crimson_iteminfo_icon_at` (icon hash plus the length of the
  entry's `gimmick_state_list`), in list order. Both loaders fill the list. `lookup_icon_path_hash` and
  the summary struct are unchanged.
- **Measured on 2.06.01**, base + DLC-only items (8,379): list length 1 on 8,193, 2 on 168, 3 on 12, 0 on
  6. All 12 three-icon items list state counts 1, 2, 0; every entry of a one- or two-icon item has 0, so
  the state count cannot rank the two. No `icon_path` is 0, and DLC rows of shared keys carry the base
  list. `0012` (base) holds only `itemicon_prefab_cd_t0000_lantern_0011.dds` of the three.
- **Not established:** what the second icon of the 168 two-icon items is for. Whether a texture exists
  is not in the table; the caller checks the archive.
- **Tests:** 450 passed, 48 ignored (+2), with the live 2.06.01 install; strict clippy clean.
- **CrimsonAtomtic:** re-vendor, then walk the list and take the first icon whose texture exists.

## 2026-12-01 — Crimson Desert 2.06.01: content only

Paver `2/6/1`, build `0x79e93f75`, `dlc_01` revision 12, Steam build 27031466 (2026-11-30). No parser
code changed, and `PARSER_MIN_GAMEDATA_PATCH` stays 0: a 2.06 install reads the same.

- **How it was checked:** the 2.06.01 tables and English PALOC are archived and compared with 2.06 file
  by file. 482 of 497 static-info files are byte-identical, `skill` among them; the other 15 were
  compared row by row (list in [`validated-patches.md`](validated-patches.md)). iteminfo round-trips
  byte-identically, base (7,068) and `dlc_01` (8,218).
- **The one red test:** `live_pair_roundtrip` pins the stringinfo row count, 33,855 → 33,860. The five
  new rows are the lantern's strings; every row parsed and the pair round-trips.
- **Content:** item 1007080 `PS_Portal_Lantern` got a new model and icons, and its entitlement text
  changed from "PlayStation Portal Exclusive Bonus" to "Grotevant Lantern". Eleven vehicle characters
  (twelve in the DLC) flip one byte at row offset 63; its meaning was not looked into. CE item IDs, item
  names in all 15 languages and `ce_item_data.tsv` are unchanged, and `update_ce_table.py` found nothing
  to move in the CE table.
- **Keys:** the CE dump holds base and DLC in one list, 8,382 lines. The first 8,379 equal the header
  order; the last three (70340603, 1015379660, 2420407230) lie past the array end and are in no header.
  The repo keeps `keys.txt` as the base segment (unchanged) plus `keys-2.06.01.txt` and
  `keys-2.06.01-dlc_01.txt`. Of the 65 tables in `gamedata-keys-2.06.01/` only `stringinfo` and
  `stringinfo.dlc_01` differ from 2.06.
- **CE table stamp:** an unchanged table gave no sign that it had been checked. `update_ce_table.py` now
  overwrites the first record on every run with the game version from `meta/0.paver` and the date
  (`… game ver. 2.06.01 (checked 2026-12-01) …`), and running it is a standard step of the runbook
  even when nothing moved. The stamp covers the item data; AOBs are not checked.
- **Saves:** `slot2`, written on 2.06.01, has the schema of the 2.06 `slot1` (105 types) and decodes with
  no undecoded range.
- **Tests:** 448 passed, 48 ignored, with the live 2.06.01 install.
- **Not established:** why the dumper ran past the end. Its stop is a null object pointer at `+0x20`, so
  those three slots had a non-null one; the game was not running to look at them.
- **CrimsonAtomtic:** nothing to do. No API or behaviour change, and the version gate already passes 2.06.01.

## 2026-11-29 — Python goes through uv

The maintainer removed the global Python from one PC (the `X:` one); `uv` manages every Python
environment, 3.12 by default. The repo's `.venv` pointed at the removed interpreter and no longer ran.

- **Environment:** `.venv` recreated by uv (3.12.16). `.python-version` pins 3.12. `maturin` is the
  one dev dependency (`[dependency-groups]`), and `uv.lock` is committed. Of the packages the old
  global install had, no repo code imports the others except `pillow`, in `decode_worldmap_dds.py`;
  that one runs with `uv run --with pillow`.
- **`[tool.uv] cache-keys`:** uv's default key is `pyproject.toml` alone. Measured without the setting:
  after a Rust source change `uv run` kept the old `.pyd`, and with the `.pyd` deleted it failed with
  `ModuleNotFoundError`. With the Rust sources, `Cargo.toml` / `Cargo.lock` and `.cargo/config.toml` as
  keys, `uv run` rebuilds on a change (about 7 s; a temporary edit of `PARSER_MIN_GAMEDATA_PATCH` showed
  up in `PARSER_TARGET` and went away on restore) and costs about 0.2 s otherwise. A deleted or
  overwritten `.pyd` still goes unnoticed; `uv run maturin develop --release` fixes that.
- **Docs:** `CLAUDE.md`, `scripts/CLAUDE.md`, the READMEs, `docs/api.md`,
  `docs/historical-parser-setup.md` and the usage lines of the active scripts use `uv run` /
  `uv pip`. `scripts/archive/`, `docs/archive/` and old entries are untouched. The lint note no longer
  asks for `PYO3_PYTHON`: with no Python on `PATH`, bare `cargo clippy` with the `python` feature
  passes, and so does `uv run cargo clippy`. It also said CI does not pin Python; CI pins 3.12.
- **Lua:** 5.4 is removed on that PC. Nothing in this repo runs a Lua interpreter; CE scripts run in
  Cheat Engine (Lua 5.3).
- **Checked:** `uv sync --locked` in a fresh copy of the tree, `export_for_ce.py` (8,379 ok, header
  order agrees), live iteminfo round-trip byte-identical (7,068 items), the sibling-parser recipe in
  PowerShell, strict clippy, and 448 tests with no game data. The live test suite was not rerun: no
  Rust source changed.
- **Not established:** whether the other PC has uv. It needs it before its next `git pull` is usable
  with these commands; its old `.venv` can go (`uv venv --clear`, then `uv sync`).
- **CrimsonAtomtic:** nothing from this change. Its own Python tooling is that repo's to move.

## 2026-11-28 — Scalar tags in the block JSON, a missioninfo Python binding, an open PAMT handle

Three requests from CrimsonAtomtic's audit, each replacing a workaround on the C# side.

- **`scalar_tag` (B2-24).** The save editor guessed an absent scalar's type from `type_name`, using
  an alias table and a "`*Key` of size 4 is u32" rule, and could not edit an unknown typedef.
  - Every fixed-size scalar field (`meta_kind` 0 / 2, non-zero size) in
    `crimson_save_get_block_json` now carries `"scalar_tag"`, present or absent. Other fields omit
    it.
  - The tag comes from `ScalarValue::tag()`, which is also the `<tag>` after a present value. For an
    absent field it decodes a zeroed value of the schema type
    (`save::scalar_tag(type_name, size)`), so the two cannot disagree. Python's
    `decode_save_body_blocks` adds the same key, and its `value_type` now reads `tag()` too.
  - Measured on the newest live save:
    - 970,900 absent scalars tagged.
    - 188 fields that occur both absent and present report the same tag in both.
    - In every block the count of tagged absent scalars in the JSON equals the count in the
      decoded tree.
    - The Python dicts give the same 970,900, with no untagged scalar and no `value_type` /
      `scalar_tag` mismatch.
  - Test: `scalar_tag_tests::live_absent_scalars_carry_the_present_tag`, plus two unit tests.
- **`parse_missioninfo_from_bytes(body, header, paloc=None, namespace=0x101)` (B6-25).**
  CrimsonAtomtic's `dump_challenges.py` called the missioninfo C ABI through ctypes with the body
  only. That returns BODY_PARSE on 2.06 since `check_rows`.
  - Each row is `{key, name, paloc_key}`. With a PALOC it also carries `display_name`.
  - A header that is not the 2.06 shape or does not match the body raises `ValueError`, through the
    new `mission_info::parse_mission_info_pair`, which never falls back to the anchor scan.
  - `mission_info::paloc_key` now builds the PALOC key for both the C ABI display lookup and Python.
    `mission_info` compiles under `python` as well as `c_abi`.
  - On 2.06 the English titles are in `stringtable/binary__/eng/quest.paloc`.
  - Live 2.06: 6,872 rows, the header's count. `Challenge_SealedArtifact_Living_VII` is key
    1,000,913, titled "Feast for the Road".
  - That row is added to both `KNOWN` lists. New tests: `mission_info_pair_live` and
    `paloc_key_is_hash_high_namespace_low`. The `.pyi` stub and `docs/api.md` describe the binding.
- **Open PAMT handle (B1-14).** Icon extraction pulls thousands of files from `0012`, and
  `crimson_paz_extract_file` parsed the manifest twice per file, once for the size and once for the
  fill.
  - New: `crimson_paz_open`, `crimson_paz_handle_extract_file`, `crimson_paz_handle_list_dir` and
    `crimson_paz_close`. They have the same shapes and codes as the free functions, minus `IO`.
  - A `BUFFER_TOO_SMALL` size query keeps the extracted bytes on the handle, and the fill call for
    the same file takes them. A different file never receives them; the test interleaves two files.
  - Live: 48 files spread over all of `0012` (41 of them partial) extract byte-identical through one
    handle and through the free function. Listings match `crimson_paz_list_dir`, and a missing file
    or directory is `NOT_FOUND` both ways.
  - The speed-up was not measured.
- **Tests:** 448 passed, 48 ignored, with the install and fixtures; the same 448 pass with neither.
  Strict clippy and all four feature combinations are clean. The wheel was rebuilt and checked live
  from Python.
- **CrimsonAtomtic:** to act.
  - Read `scalar_tag` instead of the alias table.
  - Switch `dump_challenges.py` to `crimson_rs.parse_missioninfo_from_bytes`.
  - Move bulk extraction to the PAMT handle.
  - Nothing existing changed shape: the JSON only gains a key, and the free PAZ functions are as
    before.

## 2026-11-28 — Comment rules applied repo-wide; pyo3 0.30 and patched dependencies

After the audit batches, at the maintainer's request: the comment rules of the UE5CEDumper repo,
adapted here.

- **The rule** is now in `CLAUDE.md` under Working conventions ("Code comments"): present tense, and
  no history in a comment. That means no fix narrative, audit or review tags, commit hashes, PR
  numbers or "found on <date>"; that goes here or in the document this points to. Also:
  - no line numbers into the repo;
  - no restating the next line;
  - no enumerations that must be kept in sync;
  - no unenforced "only" / "every caller" claims;
  - no plan wording.

  Facts about the game data stay when they are the reason for the code. Counts that pin a patch
  belong in a test or here. The maintainer asked for no bug tags at all, which is stricter than
  UE5CEDumper's `[TAG]` + date.
- **Gate:** `repo_doc_budget::comments_cite_no_lines_or_audit_tags` (CI) fails on a source comment
  that cites `foo.rs:12` or carries an `audit X-NN` tag. It found 123 before the pass and 0 after.
  History phrasing beyond those two patterns is left to review: the leftover "used to" / "fix" hits
  are "used to compute", "fixed" and "fixture".
- **The pass:**
  - Seven subagents split the source by file (`src/c_abi/mod.rs`; the big `c_abi` files; the dye /
    item / quest bridges; the other bridges; core / archive / save; the table parsers; scripts and
    the Python stub). They edited comments only.
  - Each group was checked before its commit: with comments stripped, HEAD and the new file have
    identical code in every changed file. Seven commits, roughly 2,000 comment lines removed net.
  - `scripts/archive/` was left as historical tooling.
  - Docs that were wrong about the code got corrected along the way. Transplant within one handle is
    allowed. A failed `end_deferred_redecode` moves the version forward. The allowed-gem list is a
    union of two lists. factionnode has a display-name lookup. Several test docs now describe what
    their tests actually assert.
  - `#[ignore]` reasons and two code consistency fixes followed: stringinfo keeps the first row for a
    duplicate hash, as every other bridge does, and the house / royal-supply extern docs gained the
    summary line the symbol index reads.
- **Where the removed history went:**
  - `src/item_info/item.rs`'s 516-line per-patch layout history is archived verbatim in
    `docs/archive/iteminfo-layout-history.md`. The nine `validated-patches.md` / `api.md` pointers to
    that header now point there.
  - Measurements and RE findings that no document recorded are collected in
    `docs/archive/comment-pass-2026-11-28-notes.md` (44 entries).
  - Unreconciled, and noted there: the appearance-key hit count, 16 of 122 in the old probe doc vs 9
    of 122 in `save-editor-keys-plan.md`.
- **Dependencies (CI):** the new `cargo audit` job failed on its first run.
  - pyo3 0.27.2 had RUSTSEC-2026-0176 / 0177; it is now 0.30.1, with no code change.
  - anyhow 1.0.102 and rustix 1.1.4 were unsound; now 1.0.105 and 1.1.6.
  - chacha20 0.10.0 was yanked; now 0.10.2.
  - The rebuilt wheel round-trips live iteminfo, skill, PAPGT and all 74 PAMTs byte for byte and
    reads the English PALOC (222,887 entries). CI is green on `a037809`.
- **Measured on this PC:** 441 passed, 48 ignored, with the install and fixtures; the same 441 pass
  with neither. Strict clippy and all four feature combinations are clean.
- **CrimsonAtomtic:** nothing to do. No signature or behaviour changed, apart from stringinfo's
  first-wins on a duplicate hash; 2.06 has none.

## 2026-11-28 — Audit P10: docs, tooling, RustCrypto versions, last tests; every finding settled

The tenth and last fix batch, on the same branch as the entries below. Status table after it: 133
fixed, 14 not fixing (each with its reason in the table), 2 merged, none open.

- **Dependencies (I-21):**
  - `hmac` 0.12 → 0.13 and `sha2` 0.10 → 0.11, at the maintainer's request. `Cargo.lock` had two
    RustCrypto generations (digest 0.10 / crypto-common 0.1 beside chacha20's cipher 0.5 /
    crypto-common 0.2), and `cargo tree -d` now reports no duplicate crate.
  - `hmac` 0.13 moved `new_from_slice` to `KeyInit`, so the code imports it. The HMAC-checking save
    tests pass on the live saves and the fixtures.
  - CI gained a `cargo audit` job; it is not required and was not run locally.
- **Docs and comments matching the code:**
  - `hashlittle`, not `hashlittle2` (62 places). paz / paloc / pamt / paver docs (A-18).
  - The `BString` rule in `CLAUDE.md`, `row_head` key widths, checked size arithmetic in the
    stringinfo index (B-12).
  - The `CrimsonItemInfoSummary` table and the 28 item-flag bits in `c-abi-surface.md` (C-13).
  - Stale bridge comments (C-15).
  - A subagent did D-11, E-14, F-13 and G-16, comments and docs only: 54 files, every `.rs` hunk a
    comment. Its fixes include 2.06 row counts, the save docs agreeing that a no-op re-encode is
    byte-identical, and the macro example no longer making the symbol index list six phantom rows
    (369 symbols now).
  - `tools/README.md` records `git-crypt.exe`: 0.8.0, its SHA256, upstream, and why it stays
    (I-20). Whether it equals an official release asset is not established.
  - `store_info.hexpat` is marked as the pre-2.04 layout (I-23).
- **Code:**
  - A checksummed PAPGT with bytes after its name buffer is an error (A-10).
  - The unused `[u8; 22]` / `[u8; 9]` impls are gone, and `api.md` documents
    `MergedPrefabVisualData` (H-18).
  - `set_object_list_present` refuses to make present an absent list read without its `0x01` marker
    (G-09).
- **Tests:**
  - **F-04:** the fixture saves re-encode, unedited, byte for byte.
    - The 1.10 crash fixture, written by the old editor, re-encodes with exactly its two stale
      self-referential payload offsets moved 241 bytes on, and every other byte unchanged. That is
      the relocation the old editor missed, now a regression test.
  - **G-07:** a two-thread test runs batch open / abort beside item enumeration on one handle.
  - **D-07:** nine live table tests (store, faction, quest, stage, mission, knowledge, character, sub
    level, quest gauge) assert rows parsed == rows the 2.06 header lists, instead of a floor. All
    nine hold.
- **Correction:** `eddc8cb`'s message claims the D-07 change, but the edit never reached the files.
  The script that applied it hung on a backtracking regex, and its lost output read as a pass. It
  landed in `4528735`; `eddc8cb` holds only G-07 and G-09.
- **Not fixing**, each recorded in the status table: E-04 (per-row drop signal), E-05, G-07's
  per-mutation deferred tests, G-10 (CRET format change), G-14, H-11, H-16, I-11, I-19, I-22, F-09,
  D-06's other tables.
- **Measured on this PC:** 440 passed, 48 ignored, with the install and fixtures; the same 440 pass
  with neither. Strict clippy and all four feature combinations are clean. The wheel was rebuilt.
- **CrimsonAtomtic:**
  - `set_object_list_present` can return `MUTATION_INVALID` for an unmarked absent list; no
    game-written save has one.
  - The symbol index dropped six phantom house_info rows. These were never real exports.
  - No signature changed.

## 2026-11-28 — Audit P9: code nits (header widths, stringinfo layout, dye FFI hygiene, script lookup)

The ninth batch, on the same branch as the entries below: the nit-level code findings. Status table
after it: 116 fixed, 22 partly, 7 open (doc and tooling items), 2 not fixing, 2 merged.

- **2.06 headers:**
  - `static_header::WIDTHS` covers all 15 count/key width pairs (adds `(1,8)`, `(1,12)`, `(4,12)`).
    Unit tests detect every pair, and refuse gaps, overlaps, short rows, a lying count and a NUL in a
    name (B-04).
  - A header name with a NUL is refused: a C caller would read it cut short while `required`
    reported the full length (B-11).
  - `dump_gamedata_keys.py` tries the same 15 pairs in the same order and checks row packing (B-07).
    Its 2.06 snapshot is unchanged.
- **stringinfo layout (C-11):** a body-only read decided legacy vs 2.06 from the first word alone,
  so a 2.06 table whose first hash is 0 would swap every hash with its row index. It now takes 2.06
  as soon as one of the first eight rows has a non-zero first word; a legacy first word is always 0.
  - The first version of this fix, `5f1366f`, keyed on the row indices counting 0, 1, 2.
  - A DLC table's row index is not the row's position, so `stringinfo.dlc_01` read as legacy.
  - The item prefab DLC merge then added 3 items instead of 89. The live merge test caught it before
    the push, and `370672e` fixed it.
- **Dye / prefab:**
  - `.pac` paths match in any case, and a backslash separator becomes `/` (E-06). Coverage stays
    909 of 917 dyeable items, so neither explains the 8 unresolved ones; the live test prints it.
  - The item handle keeps the first row for a duplicate key (E-10).
  - A name-join merge no longer opens the prefab path it ignores (E-11).
  - The slot marker `0xFF`, the row pad and the palette pad are checked; every 2.06 row still parses
    (E-13).
  - FFI hygiene: raw-pointer helpers are `unsafe fn`, out-params are zeroed before a lookup can fail,
    and the three `write_str_to_buf` copies became one (E-15).
  - Test shifts are range-checked first (E-16). The key-invariant test reads the 0008 table alone and
    pins its row count to the header's.
- **Opaque handles:** the 27 C ABI handles that hold `HashMap` / `Vec` drop `#[repr(C)]`, which had
  no effect (A-19 / B-11 / E-15). Also gone: a stale `allow(unused_imports)` and the never-built
  `Compression::Partial` (A-19).
- **Smaller fixes:**
  - The name-only macro's byte loader uses `slice_from_raw_or_empty` (B-11).
  - `live_titles` keeps the first row, as the bridges do (D-10).
  - The inventory enumerator also accepts a `u32` `_slotNo` (G-14, partly; name matching and the
    playable-character list are unchanged, and the player-owned filter test passes on the 2.06 save).
- **Scripts (I-18):** one install lookup in `gamedata_layout.py`. It has `GAME_DIR_CANDIDATES` and
  `game_dir_candidates()`, which puts `CRIMSON_GAME_ROOT` first, plus `find_game_dir()`.
  `export_for_ce`, `extract_gamedata_bin`, `dump_gamedata_keys`, `update_ce_table` and
  `decode_dyeslot_113` use it.
- **Documented, behaviour kept for ABI stability:**
  - `quick_slot_index` is always 0 since 2.04, and what `IS_IMPORTANT_ITEM` means (C-16).
  - The two `lookup_dye_slot_material` functions take `dye_slot_no` as `uint32_t` (slot info) vs
    `uint8_t` (item) (E-09).
  - `position_for_rgb` returns the first match (E-12). No 2.06 palette repeats an RGB (measured over
    all 10), so the answer is unique there.
- **Measured on this PC:** 436 passed, 48 ignored, with the install and fixtures; the same 436 pass
  with neither. Strict clippy and all four feature combinations are clean. The wheel was rebuilt, and
  iteminfo round-trips body and header byte for byte.
- **CrimsonAtomtic:**
  - Out-params are now zeroed on errors where they used to keep the caller's value.
  - A 2.06 table with a NUL in a row name now fails to load.
  - A slot-info or palette row with a changed constant byte drops out, and the live tests would flag
    it.
  - No signature changed. The `dye_slot_no` widths are documented: the item function's parameter
    must be declared `byte`.

## 2026-11-28 — Audit P8: save pad, skill caps, PAMT dicts, CI builds, newest save, key snapshots

The eighth batch, on the same branch as the entries below: the remaining low findings. Status table
after it: 100 fixed, 21 partly, 24 open (mostly nits and doc items), 2 not fixing, 2 merged.

- **Save pad (F-08):** `encode_body` refuses a block whose length changed while it carries pad bytes.
  Pad bytes are trailing pad, or a wrapper prefix other than one `0x01`. Pad is written back verbatim
  and relocated only by the block's own shift, so an offset inside it goes stale once bytes move
  inside the block. Blocks that only move still relocate, and the 1.10 fixture's relocation test
  still passes.
  - **Measured:** every live and fixture save has 0 trailing-pad bytes, and every wrapper prefix is
    the single byte `01` (3,387 to 3,921 per save). The absence-marker test now pins the prefix too.
  - Rejecting every block with a non-empty prefix, as first considered, would have blocked all edits.
- **Skill validator caps (C-04):** the caps stay; real data past one would fail the whole table.
  - They are now named constants (lists 50, `dev_*` strings 2,000 B).
  - A live test fails once the largest value passes half a cap. 2.06 has list 13 and text 349 B.
- **PAMT dicts (H-04):** `serialize_pamt` raises `ValueError` when a directory's
  `file_start_index` / `file_count` do not match the files laid out in directory order. Those
  mismatches used to point directories at each other's files. The stub marks the decoded fields as
  read-only (`path`, `name`, `compression`, `crypto`, `is_partial`). All 74 live PAMTs (base and
  `dlc_01`) round-trip byte for byte.
- **CI (I-09, H-18, I-11):**
  - The lint job checks `--features c_abi` alone and `--features python` alone, and installs
    Python 3.12.
  - A new `windows native dll` job builds the shipped MSVC release dll and lib. It fails if the dll
    imports anything beyond system DLLs (`dumpbin /dependents`); locally that is
    `bcryptprimitives`, `KERNEL32`, `ntdll` and `api-ms-win-core-synch`.
  - `permissions: contents: read`.
  - The Rust toolchain stays on floating stable on purpose.
  - Not a required check; it has not run on GitHub yet.
- **CLAUDE.md correction:** the Windows abi3 `.pyd` does import `python3.dll` (`dumpbin` on the
  maturin build). The old line said it never does.
- **Live save tests (I-06):**
  - `test_fixtures::newest_live_save` picks the save with the latest mtime. The format and mutation
    tests use it instead of a pinned `slot107`, which can hold an old patch's save; the running tests
    lost their `slot107` names.
  - On this PC the newest is `slot1`, and 18 save tests pass on it.
  - The `#[ignore]` probes keep their slots.
- **Key snapshots (I-15):** `dump_gamedata_keys.py` adds `faction` and `stringinfo`. It also dumps
  every installed DLC's copy of each table, plus `iteminfo`, as `<table>.<dlc>.txt`. The 2.06 re-run
  left the 30 existing files unchanged and added 35 (65 files, 237,011 keys).
- **Faction (D-06, partly):** a row too short for its group keys now empties the table, so the loader
  returns `BODY_PARSE`. It used to report group 0, which reads as "no group".
  - The module doc said the three bytes before the keys are zero on every row. On 2.06, 5 of 135 rows
    hold 1..3 in bytes 1-2 (`Faction_Graymane` among them), so the zero check the audit suggested
    would have flagged the live table as drift.
  - The other fixed-offset reads are unchanged: factionnode, character, global game event, relation
    group.
- **Stub (H-16, partly):** `parse_iteminfo_tracked` / `_lossy` document that `string_key` is empty
  on 2.06 and that the lossy scan's 2.06 anchor is weak. They still take no header.
- **Measured on this PC:** 433 passed, 48 ignored, with the install and fixtures; the same 433 pass
  with neither. Strict clippy is clean, and so are all four feature combinations (none, `c_abi`,
  `python`, both). The wheel was rebuilt.
- **CrimsonAtomtic:**
  - A length-changing edit on a block carrying pad now fails with `MUTATION_INVALID`; no
    game-written save has such a block.
  - The faction loader returns `BODY_PARSE` on a drifted table.
  - No signature changed.

## 2026-11-28 — Audit P7: loaders report tables they cannot read, unverified saves, no leaked strings

The seventh batch, on the same branch as the entries below. Theme: a C ABI call that could not do its
job now says so instead of returning `OK`. Status table after it: 94 fixed, 19 partly, 32 open (mostly
nits and doc items), 2 not fixing, 2 merged.

- **Table loaders (B-02, E-04):**
  - Every table loader runs `check_rows` (`src/c_abi/mod.rs`) before it hands out a handle. That covers
    the `_with_header`, `_load_from_file`, body-only, `(pabgb, pabgh)`, name-only-macro and dye
    loaders, about 60 call sites. They return `BODY_PARSE` with no handle in three cases:
    - a non-empty header that is not a 2.06 header matching the body;
    - a header whose rows none read;
    - a non-empty body read without a header that gives no row.
  - All three used to return `OK` with 0 rows, or noise rows from the body scan.
  - The DLC merges check the DLC header against its body the same way. They used to return `OK`
    with `added == 0`.
  - `sibling_header` ignores the extension's case and reports read errors other than "not found"
    as `IO`. It used to turn both into "no header".
  - **Not caught:** single rows dropped inside an otherwise readable table. The live tests pin those
    counts (E-04 stays partly fixed).
  - **Pre-2.06 data:** a header in an older layout now returns `BODY_PARSE` instead of being ignored.
    The parsers target the latest patch only.
- **Unverified saves (F-10):** `crimson_save_write_to_file` returns the new `HMAC_UNVERIFIED` (−28) and
  writes nothing when the save's HMAC failed on load. Writing computes a fresh HMAC, so it used to make
  a damaged or tampered save valid, even with no edit. The new `crimson_save_set_allow_hmac_rewrap(h, 1)`
  opts in. Python's `write_save*` is unchanged.
- **No leaked strings (A-16, C-19):** `CString::data` is a `Cow`. It borrows when the bytes are UTF-8
  and owns a lossy copy otherwise; the raw bytes are still written back. The lossy copy used to be
  `Box::leak`ed, once per load in a long-running host. 2.06 iteminfo and the English PALOC have no
  such strings, so this was latent. The PALOC handle keeps the first entry for a duplicate key
  (`collect` kept the last), matching its enumeration and the other bridges.
- **Test (E-03):** the palette-knowledge live test fails on `UNSUPPORTED_VERSION` instead of skipping.
  On a latest-only parser that code means drift.
- **New tests:**
  - `load_check_tests`: the `check_rows` cases, and `sibling_header` case handling.
  - `hmac_rewrap_tests`: on the 1.10 fixture.
  - `cstring_tests`: non-UTF-8 is owned and round-trips.
- **Measured on this PC:** 431 passed, 48 ignored, with the install and fixtures; the same 431 pass
  with neither. Strict clippy and the bare-default build are clean. The C ABI live tests (251) all
  still get `OK` on the 2.06 tables, DLC merges included. Python, after `maturin develop --release`:
  - live iteminfo round-trips body and header byte for byte (7,068 rows, every name present);
  - the English PALOC parses (222,887 entries).
- **CrimsonAtomtic** (read-only look at its P/Invoke calls):
  - It loads every table with its header (`_with_header`, `_with_pabgh` or the `(pabgb, pabgh)`
    loaders), so the new checks change nothing on 2.06.
  - New exports: `crimson_save_set_allow_hmac_rewrap`, and the error code −28.
  - A save that fails HMAC can no longer be written until the editor opts in. It should surface
    `HMAC_UNVERIFIED` rather than treat it as a write failure.
  - A loader can now return `BODY_PARSE` where it used to return an empty handle.
  - No existing signature changed.

## 2026-11-28 — Fork guards drop the upstream remote

- `scripts/setup-fork-guards.ps1` now removes the `upstream` remote instead of keeping it with a
  disabled push URL. The `potter420/crimson-rs` parent was last pushed on 2026-04-25 and nothing is
  fetched from it, so the remote only offered a wrong target. The summary prints `STILL PRESENT` if
  the removal did not happen. `CLAUDE.md` says the same.
- **Checked on this PC:**
  - `gh repo set-default` resolves to `bbfox0703/crimson-rs`, and `gh pr create --dry-run` calls
    only `bbfox0703` APIs.
  - The pre-push hook refuses both the https and the SSH potter420 URLs and passes origin. GitHub
    also answers 403: this account cannot write to the parent.
  - The parent has no PRs from `bbfox0703`.
  - This clone's `pre-push` was a Git LFS hook, which kept the fork-guard hook from installing. It is
    saved as `.git/hooks/pre-push.lfs-backup`, and the repo tracks no LFS files. The other PC may
    have the same; the script's summary says `NOT installed` when it does.
- **Not done:** the fork is still attached on GitHub, so the web UI still offers the parent as a PR
  base. Self-serve "Leave fork network" is permanent and drops the 128 PR pages this log refers to
  by `#N`. Support-assisted detachment keeps them. That is the maintainer's call.
- **Other PC:** pull, then re-run the script once.
- **Tests:** none affected. **CrimsonAtomtic:** nothing to do.

## 2026-11-28 — Audit P6: archive builder and flags, bridge detection, save layout and rollback, scripts

The sixth batch, on the same branch as the entries below: the low / nit code findings left after P5.
Status table after it: 89 fixed, 19 partly, 37 open (mostly nits and doc items), 2 not fixing,
2 merged.

- **Archive and crypto:**
  - `PackGroupBuilder` writes its own `encrypt_info` into the PAMT header instead of a hardcoded
    `[2,14,97]`, so a ChaCha20 pack now reads back through its own PAMT (A-04; new round-trip test).
    Sizes and counts go through checked conversions, and a trie segment longer than 255 bytes is
    refused (A-15).
  - `Papgt::add_entry` returns `io::Result` and refuses a NUL in a name and a 256th entry (A-15).
    Python raises `ValueError`.
  - ChaCha20 pack and save crypto use `try_apply_keystream`, so a counter overflow is an error, not
    a panic (A-06 / F-06). A known-answer test pins the pack cipher (A-14). How the game carries the
    counter past 2³² is still unknown; we refuse instead of guessing.
  - Presence bytes other than 0/1 and a flagged array with flag 1 and count 0 are errors. Both used to
    read and then write back different bytes (A-10 / C-10; real data has only 0 and 1).
  - A paver stamp longer than 10 bytes that is not a DLC list is an error, not a 10-byte reading with
    the DLC count in `build` (A-17). `BinaryRead` no longer panics on an offset past the end.
  - The version gate is a function: `paver::parser_supports` and the C ABI
    `crimson_parser_supports(major, minor, patch)` (A-13).
- **Bridges:**
  - Width detection on 2.06 checks that the header and body keys agree (`detect_named_pair`), so the
    first width that happens to fit no longer wins (B-08).
  - `EntrySources::next_merge` only peeks, so a failed merge no longer uses up a source number (B-10).
  - A DLC merge with an empty header returns `BODY_PARSE`. It used to scan the 2.06 body without one
    and add noise rows (D-05).
  - `crimson_iteminfo_lookup_string_key` returns `NOT_FOUND` for an empty name (C-06).
  - `artifact_by_mission` is built from sorted pairs, so the lowest ItemKey wins, and the DLL no
    longer writes to stderr (C-12).
- **Dye, prefab and save:**
  - The equal-split fallback for dye colour records applies only when the span is exactly
    `count × 8` (E-02).
  - The prefab join reports an extraction failure instead of caching it as "no prefab" and falling
    back to a same-named base prefab during a DLC merge (E-05). A DLC merge still uses the PAMT
    parsed at load time.
  - `encode_body` checks that the blocks are back to back, from the end of the TOC to `stream_size`,
    before it relocates anything (F-11). The reader still checks bounds only.
  - A length-changing mutation that panics restores the blocks it backed up, then resumes the panic
    (G-05).
- **Python writers:**
  - `serialize_papgt` from a dict refuses overlapping or out-of-range name offsets and NUL in names
    (H-05).
  - The iteminfo writers re-parse each written row and raise `ValueError` when one no longer reads
    back as one item. Example: `equip_type_info` changed without its conditional field (H-12). They
    do not recompute the condition.
- **Scripts and tests:**
  - `test_full_roundtrip` and the item_info tests read iteminfo from the live install, not from
    whatever `export_for_ce.py` last left in `out\` (I-08).
  - `update_ce_table.py`: an empty `inventory_info_list` no longer raises `IndexError`, the
    `--props-bin` example no longer names a version the parser cannot read, and `read_paver` honours
    `CRIMSON_GAME_ROOT` (I-17).
  - `setup-fork-guards.ps1` stops when `gh` or `git` fails, and its summary says when it left an
    existing `pre-push` hook alone (I-19). The hook still does not cover `gh` API calls.
- **Not fixing:** D-04. The PALOC lookup by key also names rows that exist only in the DLC, so
  limiting it to keys in the base table would lose them.
- **Already fixed:** B-03, in `d541ce2` (an unknown layout now panics).
- **Found while testing:** on this PC `.git/hooks/pre-push` is a Git LFS hook, so the fork-guard hook
  has never been installed here. The repo tracks no LFS files. Until that hook is replaced, only
  `remote.pushDefault` and the disabled upstream push URL guard this clone.
- **Measured on this PC:** 426 passed, 48 ignored, with the install and fixtures; the same 426 pass
  with neither. Strict clippy and the bare-default build are clean. Python: the iteminfo and PAPGT
  round-trips are identical, and the H-05 / H-12 checks raise.
- **CrimsonAtomtic:**
  - New export: `crimson_parser_supports`.
  - `*_merge_dlc_from_bytes` with `header_len == 0` returns `BODY_PARSE`.
  - `crimson_iteminfo_lookup_string_key` returns `NOT_FOUND` for rows without a name.
  - The prefab load fails when a prefab cannot be extracted, instead of leaving those items empty.
  - A save whose blocks are not contiguous is refused on write.
  - No existing C signature changed.

## 2026-11-28 — Audit P5: reader bounds, 2.06 header checks, save FFI, Python writers, test data

The fifth batch, on the same branch as the entries below: the medium findings left after P1–P4 and
the low-severity code bugs. Status table after it: 69 fixed, 16 partly, 61 open (low / nit), 1 not
fixing, 2 merged.

- **Binary readers:**
  - Unknown PAMT compression / crypto nibbles are errors instead of reading as "none" (A-05).
  - The chunk-bounds sum is u64 and `check_remaining` uses `checked_add` (A-08).
  - A negative PAPGT name-buffer length is rejected (A-09).
  - `CArray` reserves at most what the remaining bytes can hold (A-11 / C-07).
  - `from_legacy_layout` checks its widths and finds row ends by binary search, not O(n²) (B-09).
  - Skill format detection checks ranges before slicing (C-05).
  - Object-list headers are bounds-checked to their 18 bytes first; the marker variant checked +17
    and sliced +18 (F-07).
  - `scalar_from_bytes` keeps a wrong-length slice as raw bytes (F-12).
- **2.06 header consistency:** iteminfo's header rows must tile the body (C-08; stringinfo already
  checked every offset), and `to_legacy_layout` refuses a row whose header and body keys disagree
  (B-06 / C-09; 0 such rows in 2.06).
- **Save FFI:**
  - In a deferred batch, a just-toggled scalar is length-checked against its schema size, not a stale
    0..0 range (G-08).
  - `crimson_save_write_to_file` writes a temp file, syncs, then renames (G-12).
  - Transplant clones the source element before borrowing the target, so copying within one save is
    sound (G-15).
  - Layout asserts for the remaining save-ABI structs (G-13).
  - faction `get_entry` zeroes `out_key` (D-09).
- **Python:**
  - New `serialize_iteminfo_with_header` writes a 2.06 `(body, header)` pair, so length-changing
    edits and renames survive (H-02). Unedited, it round-trips both live files byte for byte.
  - `inspect_legacy_patches` takes the header to match 2.06 row names (H-01).
  - `serialize_pamt` recomputes the header checksum (H-03).
  - Fixed-size list writers check lengths (H-10).
  - `serialize_skillinfo` refuses a dict without `row_indices` (H-19).
- **Test helpers (I-02):** the 28 per-module `find_table_bytes` copies (every step `.ok()?`) now
  call `gamedata_layout::extract_bin`, which fails on drift. The header helpers that turned a missing
  2.06 header into a silent body-only scan fail too. −643 / +126 lines.
- **Test data off the volatile archives:**
  - The cross-version skill test reads 2.04, 2.05.01 and 2.06 skill tables from
    `crimson-rs-private/gamedata/` (`test_fixtures::gamedata`), not from `X:`. 2.04.08 and 2.05 are
    byte-identical to those, so they are not copied.
  - The private repo got the six files, a README with their hashes, and binary attributes.
  - CLAUDE.md now says: `X:` / `G:` are volatile and no test may depend on them; per-version test data
    goes into the private repo, limited to what the tested pattern needs.
- **Measured on this PC:** 419 passed, 48 ignored, with the install and fixtures; the same 419 pass
  with neither. Strict clippy, the bare-default build and the `python`-only build are clean.
- **Not established / still open:** the 61 open rows (mostly nits) and the 16 partly fixed ones in
  the status table.
- **CrimsonAtomtic:**
  - No signature changed.
  - The save is now written through a temp file and a rename.
  - A transplant within one save is now allowed.
  - Header-inconsistent 2.06 tables now return errors instead of partial data.

-----

## 2026-11-28 — Audit P4: C ABI symbol index, doc drift, dead code, Python stub; status table

The fourth batch from the audit verification's fix order, on the same branch as the entries below.

- **Status table:** [`code-audit-2026-11-28-verification.md`](code-audit-2026-11-28-verification.md)
  gains a "修正狀態總表": one row per finding with its status (fixed / partly / open / not fixing /
  merged) and the fixing commit. After this batch: 45 fixed, 17 partly, 84 open (mostly the low / nit
  items no batch has taken yet), 1 not fixing (A-07, refuted), 2 merged, plus the new findings.
- **C ABI catalog (A-18, C-14, D-11, E-14, G-16):**
  - 272 of the 311 directly exported `crimson_*` functions were named nowhere in
    [`c-abi-surface.md`](c-abi-surface.md). A "Symbol index" now lists all 373, the macro-generated
    ones included, each with its rustdoc's first sentence.
  - `repo_doc_budget::c_abi_surface_lists_every_symbol` fails on any export the doc does not
    mention. Negative-controlled: dropping one line fails it and names the symbol.
- **Doc and comment drift (C-01, C-13, D-08, F-13, I-07, I-10, I-11):**
  - The CLAUDE.md and runbook CI / test-thread notes match the current CI and the fixed TailSizeCache
    cause.
  - `.cargo/config.toml` no longer cites the deleted wheel workflow, and `toc.rs` describes
    `stream_size` correctly.
  - The stale version labels in tests are gone.
  - `CrimsonItemInfoSummary`'s comments had `_reserved` at offset 71 of 72; it is 75 of 80. Every
    field's offset is now a build-time assert.
  - The globalgameevent paloc key accepts the 1..=20 digits its length field declares. It used to
    take only 14, on a premise no snapshot held; all 2.06 keys are still 14.
- **Dead code (C-17, F-14, I-12):**
  - Module-wide and "until Phase B.2" `allow(dead_code)` hid dead code from the strict lint.
  - Removed them, and with them `SkillGroupKey`, the pre-1.13 `PrefabData` /
    `GimmickVisualPrefabData`, `into_lookup_map` and `scalar_as_i128`.
  - string_info keeps a test-only allow for its round-trip writers.
- **Python (H-13, H-14, H-15):**
  - The `.pyi` matches the runtime: six missing functions declared, `ItemInfo` corrected to its 124
    real keys, nested fields and `MergedPrefabVisualData` added, plus a `py.typed` marker.
  - `crimson_rs.__version__` and `PARSER_TARGET` (`(2, 6, 0)`) let a script catch a stale wheel.
  - `docs/api.md`'s Language table was a wrong bit set; it now matches `enums.py`. ICE/AES are marked
    as rejected, and the field count is corrected.
- **Measured on this PC:** 413 passed, 48 ignored, with the install, fixtures and archive; the same
  413 pass with none of them. Strict clippy, the bare-default build and the `c_abi`- and
  `python`-only builds all compile clean.
- **Not established / still open:** the doc items the reports list beyond the symbol catalog
  (individual function docs in D-11, E-14, F-13, G-16) and every ⬜ row in the status table.
- **CrimsonAtomtic:** nothing changes for it. Documentation and test guards only, plus
  `CrimsonItemInfoSummary` offsets now asserted at their existing values.

-----

## 2026-11-28 — Audit P3: untrusted-input bounds, live tests, script guards

The third batch from the audit verification's fix order, on the same branch as the two entries
below.

- **Trie names (A-01):** `TrieStringBuffer::get_string` recursed up the parent chain, so a
  self-parent (possible in the ≤ 2.03 absolute encoding) or a deep chain overflowed the stack and
  aborted; caching every node's full string was also quadratic memory. It now walks the chain in a
  loop and refuses more than 4,096 links or a name over 4,096 bytes, and it caches prefixes only up
  to 512 bytes. A 4,096-deep chain resolves, and one link more errors.
- **Sizes from untrusted headers (A-02, A-03, F-05, H-17):**
  - PAMT dir/file counts reserve at most what the remaining bytes hold.
  - `extract_file` checks the entry against the `.paz` length before allocating.
  - `decompress` refuses a declared size beyond LZ4's 255:1 or zlib's 1032:1 before allocating it,
    caps zlib output, and requires exactly the declared size (a short LZ4 stream used to come back
    `Ok`). `decompress_partial` and the save loader apply the same LZ4 bound.
  - Python `decompress_data(b"\0", 3, 1 << 40)` is now an error instead of a process abort.
- **DDS per-mip header (A-12):** above 32,768 px a side, 32 mips or 128 bpp, the header is not
  decoded per mip, and the size math is checked. Direct3D caps textures at 16,384 px.
- **Save TOC and nesting (F-02, F-03):**
  - A TOC count the body cannot hold is an error. It used to be a ~128 GiB `with_capacity`, followed
    by entries read out of the data section.
  - A locator child whose payload is already being decoded higher up, or nesting past 16, is refused.
    The cycle used to crash the process in 0.48 s; game saves nest at most 5 deep (21 saves measured).
- **Live tests (C-02, C-18 / I-04, I-02, I-03, I-05):**
  - A new test writes back every row of the live `iteminfo` and `iteminfo.dlc_01` (7,068 / 8,218,
    all byte-identical).
  - The cross-version skill test now reads 2.04–2.06 from the version archive
    (`CRIMSON_GAMEDATA_BIN`): all round-trip, 303–308 raw fallback each. Its old `G:` path no longer
    existed, so it had always skipped.
  - `lib.rs` tests honour `CRIMSON_GAME_ROOT`.
  - The shared `gamedata_layout` helpers panic on an unreadable PAMT, a missing static-info directory
    or a failed extraction instead of reporting "no install".
  - The save round-trip tests also cover all nine fixture saves.
- **Scripts and the doc-size test (I-13, I-14, I-16):**
  - `extract_gamedata_bin.py` refuses a non-empty version folder unless `--force`.
  - `dump_gamedata_keys.py` requires `--version`; its old default overwrote the committed 1.08
    snapshot, and runbook step 7 now shows the flag.
  - The CLAUDE.md size test counts CRLF as LF, as git stores it.
- **Measured on this PC:** 412 passed, 48 ignored, with the live install, the fixtures and the
  version archive; the same 412 pass with none of them (what CI runs). Strict clippy and the
  bare-default `cargo check` are clean.
- **Not established / still open:**
  - About 20 per-module `find_table_bytes` helpers and the PALOC helpers still turn any failure into
    "skip".
  - The F-03 exponential-time case is bounded by the nesting cap (≤ 2^16 walks) but was not timed.
  - P4 (doc and comment drift) is not started.
- **CrimsonAtomtic:** no signature changed. Corrupt or crafted archives and saves now return errors
  where they used to abort the process or come back short.

-----

## 2026-11-28 — Audit P2: dye slot count, save-edit safety net, pack helpers

The second batch from the audit verification's fix order, on the same branch as the P0/P1 entry
below.

- **Dye slot count (E-01):** `crimson_item_part_prefab_resolve_dye_slot_count` returned the first
  row's `slot_count`, which counts that mesh's sub-meshes, not dye slots. On 2.06 the two agree on
  392 of 1,703 rows (item 121013: one row, one sub-mesh, three dye slots). It now returns the number
  of `_dyeSlotNo` values the item offers, the popcount of the union of its rows' dye slot bits
  (= `crimson_item_part_prefab_lookup_dye_slot_bits`). The live test checks all 59 resolved items in
  1..1M against that popcount and pins 121013 at 3. `..._lookup_slot_count` and the wrapper's docs
  now say what they count; `DyeExtraLayer::flag` records the 2.06 values (1, 2, 19; never 0).
- **Encoder refuses an incomplete decode (F-01):** the encoder rebuilds a block from its decoded
  fields, so bytes the decoder could not place vanished. One changed absence-marker byte in the 1.10
  fixture left 809 undecoded bytes and `Body::write` returned `Ok` with a body 809 bytes short.
  `encode_body` now fails on undecoded ranges, `Unknown` fields, placeholder list elements and
  locator children away from their wrapper (which the decoder counted as decoded). The C ABI maps
  that to `MUTATION_INVALID` with rollback. All 30 fixture and live saves decode with none of these
  and still re-encode byte for byte; a fixture test pins both.
- **Each commit's re-decode is checked (G-02):** after a length-changing edit or a deferred
  batch's `end_*`, the re-decoded tree must decode completely, or the edit rolls back with
  `MUTATION_INVALID`. That is what the transplant docs had promised for a definition mismatch.
- **No mixed-class lists (G-11):** insert, transplant and template insert return the new
  `ELEMENT_CLASS_MISMATCH` (−27) for an element whose class differs from the list's. Measured first:
  no game save mixes classes in a list (0 of 213,171 lists in 21 saves).
- **Templates (G-10, part):** exporting a placeholder element returns `BODY_PARSE`.
- **Pack helpers (H-06 to H-09):**
  - `pack_mod` and `create_pack_group*` refuse a `group_name` already in `0.papgt`. They used to
    replace that entry. On 2.06 `0036` to `0040` are listed (the optional language groups) with no
    folder on disk, and the docs' example was `"0036"`, the vanilla French group.
  - They also refuse a name that is not four digits, so `..` or an absolute path can't escape the
    target folder.
  - The in-place writers (`create_pack_group*`, `validate_game_dir`) copy `0.papgt` to
    `0.papgt.bak-<timestamp>` first, and `validate_game_dir --dry-run` only reports.
  - A pack that fails partway removes its half-built group folder.
  - Smoke-tested on a scratch copy of the live `0.papgt`. Examples now use `"0099"`.
- **Measured on this PC:** 405 passed, 48 ignored, with the live install and fixtures; the same 405
  pass with no game data (what CI runs). Strict clippy and the bare-default `cargo check` are clean.
- **Not established / still open:**
  - The template compares a scalar's kind and size but not its type name; CRET v1 does not record
    it, so a fix needs a format bump.
  - G-10's kind-4 default and zero4-header points are not changed.
  - The Python pack helpers have no automated tests, only the smoke run above.
  - P3 and later in the verification doc are not started.
- **CrimsonAtomtic:** no signature changed. New codes −27 (`ELEMENT_CLASS_MISMATCH`, alongside −26
  from the batch below) and more `MUTATION_INVALID` on saves that do not decode fully. Its
  `ResolveDyeSlotCount` wrapper now gets the real dye slot count (nothing in its UI calls it today).
  The maintainer handles that repo separately, after this round of fixes.

-----

## 2026-11-28 — Code audit, its verification, and the P0/P1 fixes

- **Audit:** [`code-audit-2026-11-28-plan.md`](code-audit-2026-11-28-plan.md) split the crate into
  nine blocks (A–I), and one report per block lists 149 findings. A second, independent pass,
  [`code-audit-2026-11-28-verification.md`](code-audit-2026-11-28-verification.md), checked every
  finding against the code and against live data (the 2.06 install, the `X:` version archive, the
  private fixtures): 115 confirmed, 32 partly right, 1 refuted (A-07), 1 still needs a run (G-09). It
  also found one defect the audit missed (NEW-1, below) and ends with a fix order. P0 and the four P1
  items shipped here; P2 and later are not started.
- **CI runs the `c_abi` tests** (P0; A-14 / D-03 / E-08 / I-01). `cargo test --lib` without features
  compiled in 111 of the 399 tests; every gamedata bridge and the save ABI are behind `c_abi`. All of
  them pass on a machine with no install, fixtures or saves (4.6 s), so the Linux runner can take
  them. The job name, which is the required check on `main`, is unchanged.
- **Skill on 2.06 (NEW-1):** 2.06 also inlined conditions into skill. `BuffData.field_60`, a
  `u32 ConditionInfoKey` through 2.05.01, is now `00` or `01` + bytecode, and the parser kept reading
  a `u32`. 1,683 of 2,163 entries (78%) fell to the raw fallback while the byte round-trip, the
  `_probe_skill_entry_failures` probe and `validated-patches.md` all said clean. The bytecode's length
  depends on each function's argument layout, which is not decoded, so it is probed like the subclass
  tail: a length counts only if the rest of the entry then parses to its end (memoized branch points,
  no recursion on long buff lists). Measured: raw fallback 308 of 2,163, the 2.04–2.05.01 level
  (303–304). 3,018 of 3,028 decoded buffs match 2.05.01 in every other field; the other 10 are real
  2.06 changes (nested buffs inside raw tails, one longer list). The 2.06 table still round-trips byte
  for byte. The live skill test now fails above 20% raw fallback. Python gains
  `field_60_condition` and the format string `"inline_condition"`.
- **2.06 name-only bridges (D-01, D-02):** the mission, quest, stage, knowledge, gimmick, questgauge
  and sublevel `_with_header` parsers rebuilt the old body and anchor-scanned it, dropping mission
  2,444, stage 3,198, gimmick 140 and quest 1 row, and adding 2 junk stage keys. They now return the
  header's rows (`static_header::header_row_names`); a pre-2.06 pair still scans. characterinfo's
  `lookup_string_key`, `lookup_display_name` and `resolve_portrait` now match the key as given before
  stripping the cat-byte, so the 359 hashed 32-bit rows resolve (their names sit at PALOC
  `(full_key << 32) | 0x30`). No hashed key's lo24 is another row's key, so nothing that resolved
  before changes.
- **Save editing (G-01, G-03, G-04, G-06):**
  - `crimson_save_list_all_items` and `_list_field_positions` take the save lock. CrimsonAtomtic calls
    them from `Task.Run` beside bulk mutations.
  - `mutation_version` now moves with every mutation inside a deferred batch, and forward on
    abort or a failed commit. Reads see the in-progress tree, and the old "restore on abort" could
    hand a later state a number a mid-batch snapshot already carried.
  - Making a present object list present again is a no-op (it used to replace the elements with one
    default element).
  - Length-changing list edits refuse a list whose header count exceeds its decoded elements, with
    the new `LIST_PARTIALLY_DECODED` (−26).
- **Measured on this PC:** 404 passed, 48 ignored, with the live install and the private fixtures;
  the same 404 pass with no game data, which is what CI now runs. Strict clippy and the bare-default
  `cargo check` are clean.
- **Not established:** the skill condition probe accepts the first length that fits; it agrees with
  2.05.01 on every buff that could be checked, but a buff whose condition is new in 2.06 has no older
  value to check against. The full condition bytecode grammar is not decoded. The P2+ findings in the
  verification doc (dye slot count semantics, transplant/encoder safety net, `pack_mod` safety,
  untrusted-input bounds, test and doc drift) are still open.
- **CrimsonAtomtic:** no signature changed, nothing must change to keep working. It should map the
  new error code −26 (`LIST_PARTIALLY_DECODED`) where it reports save-edit failures. The bridges
  above now return more rows and more names, and snapshot readers see extra version bumps (more
  refreshes, never stale data). Refresh the vendored copy when convenient.

-----

## 2026-11-28 — Start the dev log; every CLAUDE.md under 40 KB

- **Dev log:** this file. Each PR adds an entry here, newest first, the way the sibling UE5CEDumper
  repo keeps its `docs/dev-log.md` (there anchored on build numbers; here on PR numbers). `CLAUDE.md`
  adds the rule to Working conventions. The entries below backfill the 2.06 work, PRs #115–#127, all
  merged on 2026-11-27, from their PR descriptions; nothing before #115 is backfilled.
- **Size rule:** every `CLAUDE.md` stays at or under 40 KB (40,960 bytes), the limit UE5CEDumper
  uses, because each one is loaded into every turn that touches its directory. A new test,
  `claude_md_files_stay_under_40_kb`, fails `cargo test --lib` (so CI) on any `CLAUDE.md` past it.
- **Moved, not rewritten** (links retargeted; a few "see the 2.0x row in `scripts/CLAUDE.md`" phrases
  now say "the table above"):
  - `scripts/CLAUDE.md` 107,049 → about 30 KB. The "Validated patches" table (64 KB) and the ItemInfo
    per-patch list went to [`validated-patches.md`](validated-patches.md), the save-side probe catalog
    to [`save-side-probes.md`](save-side-probes.md), and the runtime item-object study to
    [`runtime-item-objects.md`](runtime-item-objects.md).
  - Root `CLAUDE.md` 27,010 → about 18 KB. The per-patch paragraphs (2.06 back to 2.03, and the
    absence markers) went to "Patch summaries" in `validated-patches.md`, replaced by four bullets of
    what is true now; the full document list went to the new [`README.md`](README.md) index, and
    `CLAUDE.md` keeps six rows.
- **Not touched:** `data/CLAUDE.md` (13 KB) and `scripts/archive/CLAUDE.md` (2 KB) are under the limit.
- **Tests:** see the PR.

-----

## 2026-11-27 (#127) — Per-machine Claude memory moved into the repo

- **What changes:** two Working conventions in `CLAUDE.md`, "Shared knowledge goes in the repo, not in
  Claude memory" and "Verify a root cause before stating it" (moved from one PC's memory with the three
  cases behind it), and the X:-drive PC's version archive (`X:\Crimson Desert\gamedata-bin`,
  1.03.01–2.06) in the Machine notes of `scripts/CLAUDE.md`.
- **Why:** Claude memory lives under `~/.claude/projects/…` on one machine, so the other PC never saw it.
- Doc-only; no code change.

-----

## 2026-11-27 (#126) — README / CLAUDE.md catch-up with the dye work

- **What changes:** the README's dye line (the item → dye-row join goes through the item's `.prefab`
  meshes; the 12-byte mask is one flag per dye slot number; palette unlock keys and theme names), its
  DLC line, and a correction note on the 2.01 row's old "four groups of three" reading; the 3-byte
  slot-mask bullet in `CLAUDE.md`.
- Doc-only; no code change.

-----

## 2026-11-27 (#125) — Dye palette: each color's unlock KnowledgeKey and the theme's name

- **What changes:** every 2.06 color record carries an inlined `CheckKnowledge(<KnowledgeKey>)`. On all
  10 rows, positions 0–8 (the gray ramp) need `Knowledge_Grey_DyeColor_<n>`, and positions 9–108 come in
  five blocks of 20 that need `Knowledge_<Theme>_DyeColor_<1..5>`: 60 keys in all. The row trailer is a
  localizable string, PALOC key `(key << 32) | 0x231` ("Hernandian Dye"; the three Dem rows all read
  "Demenissian Dye"). The row head is the theme's map-icon StringInfoKey, not a condition.
- **New C ABI (additive):** `crimson_dye_color_group_info_palette_knowledge_at` (`NOT_FOUND`,
  `OUT_OF_RANGE`, and `UNSUPPORTED_VERSION` for a pre-2.06 `ConditionInfoKey` record) and
  `crimson_dye_color_group_info_lookup_display_name`.
- **Not established:** what makes a theme appear at a dyer. `Knowledge_<Theme>_DyeColor`
  (2147483445..454) is not referenced by this table, and no `Knowledge_Collection_Prop_Dyewater_*` key is.
- **Tests:** 398 passed (with `CRIMSON_FIXTURES_DIR`); strict clippy and `cargo check --lib` clean.
- **Downstream:** for CrimsonAtomtic's "known dye colors" editor.

-----

## 2026-11-27 (#124) — Optional DLC merge for the item → dye-row join

- **What changes:** `crimson_item_part_prefab_merge_dlc_from_bytes` (the `iteminfo.dlc_01` and
  `stringinfo.dlc_01` bodies plus `dlc/dlc_01/0009/0.pamt`; DLC prefabs tried first) and
  `crimson_item_part_prefab_lookup_source` (0 = base, n = the n-th merged DLC). The merge builds the
  whole join before touching the handle, so a missing PAMT or an unparsable table changes no answer.
- **Without the DLC nothing changes:** skip the call and every lookup answers from the base items.
- **Measured (2.06):** the DLC tree has no dye rows of its own (`partprefabdyeslotinfo.dlc_01` is an
  empty 2-byte header); its 432 prefabs share no name with a base prefab; `stringinfo.dlc_01` adds 3,280
  strings and conflicts with none of the 33,855 shared ones. The merge adds 89 items, 82 of the 85
  DLC-only dyeable ones; with it, 991 of 1,002 dyeable items resolve.
- **Tests:** 396 passed; strict clippy and `cargo check --lib` clean. The live DLC test skips without
  the DLC, and a base-only test checks that a failed merge changes nothing.

-----

## 2026-11-27 (#123) — Join items to dye rows through their prefab meshes

- **What changes:** a `partprefabdyeslotinfo` row is one `.pac` mesh, keyed by
  `calculate_checksum(lowercase(pac path))` (1,703 / 1,703 rows on 2.06). The join is now item →
  `.prefab` (group 0009) → `.pac` paths → checksum → rows, and an item's dye slot numbers are the union
  of its rows' masks.
- **Why:** the old name join resolved 70 of 917 dyeable items and was wrong on 5 of them (spear 1001163
  resolved to a horse-saddle hook mesh). The prefab join resolves 909; the other 8 use meshes with no
  dye row. Body-type armor works now.
- **New C ABI (additive):** `crimson_item_part_prefab_load_from_{bytes,file}_with_prefab_pamt`,
  `_lookup_dye_slot_bits`, `_lookup_channel_dye_slot_bits` and `_lookup_dye_slot_material`, each with an
  optional tribe/gender filter: 14 of the 526 multi-variant items offer different numbers per body
  variant (133172: male 0..4, female 0..2).
- **Saves:** in 2.06 slot102, 111147's `_dyeSlotNo` 0/1/7 fall inside its union; in the 1.10 fixture
  every `_dyeSlotNo` is a 2.06 channel number.

-----

## 2026-11-27 (#122) — The 2.01+ dye mask is one flag per dye slot number

- **What changes:** the 12-byte `partprefabdyeslotinfo` mask is not four groups of three bytes. Each
  `mat_indices[ch]` byte is the dye slot number (0..12) of material channel `ch` (`0xFF` = unused), and
  `mask[n] == 1` means dye slot `n` is dyeable. The save's `ItemDyeSaveData._dyeSlotNo` stores the same
  number.
- **Evidence:** every set bit is one of the slot's own `mat_indices` (6,585 / 6,585 slots on 2.01,
  6,955 / 6,955 on 2.06); `mask12[mat_indices[ch]] |= mask3[ch]` reproduces 6,228 of the 6,552
  comparable 2.00 → 2.01 slots exactly; channels sharing a number share one material name (0 conflicts).
- **Not established:** no save written by 2.01 or later with a dyed item that maps to a dye-table
  prefab was available.
- **New C ABI (additive):** `..._lookup_slot_active_channels`, `..._lookup_slot_dye_slot_bits`,
  `..._lookup_slot_extra_layer_dye_slot_bits`, `..._lookup_dye_slot_bits`, `..._lookup_dye_slot_material`.
  The 3-byte `..._lookup_slot_mask` stays, as a partial read.
- **Tests:** 388 passed; strict clippy clean.

-----

## 2026-11-27 (#121) — Save fixtures to crimson-rs-private; factionrelationgroup decoded

- **Fixtures:** the real saves (1.09, 1.10 and the 1.10 length-change repro sets) moved from
  `tests/fixtures/saves/` under git-crypt to the private `bbfox0703/crimson-rs-private` repo, cloned next
  to this one. `src/test_fixtures.rs` finds them (`CRIMSON_FIXTURES_DIR`, else
  `../crimson-rs-private/saves`) and skips with a note without them. CI never had the git-crypt key, so
  it skipped these tests before and still does. `*.save` is gitignored.
- **factionrelationgroup:** a row is `_isBlocked` plus four count-prefixed group lists, one per
  FactionRelationType (Neutral, War, Agreement, BloodAlly). The old "list1" / "list2" were War and
  BloodAlly; the bytes read as padding were `_isBlocked` and the two empty lists. The matrix is
  symmetric, covers all 10 pairs of the 5 groups, matches the game, and is unchanged since 1.03.01.
  New `crimson_factionrelationgroup_lookup_relation` (`NOT_FOUND` for a group with itself).
- **Tests:** 386 passed with the private repo cloned; strict clippy and `cargo check --lib` clean.

-----

## 2026-11-27 (#120) — README: faction surface, DLC merge, 2.06 inlined conditions

- Resolver count 34 → 35, the faction line, the optional DLC merge, and the 2.06 per-patch row
  (2,564 inlined `conditioninfo` rows; characterinfo head +2 bytes).
- Doc-only; no code change.

-----

## 2026-11-27 (#119) — Optional dlc_01 merge for factionnode, knowledge, faction, characterinfo

- **What changes:** `*_merge_dlc_from_bytes` adds the DLC rows whose key the handle lacks, after the
  existing entries, so indices don't move; a shared key keeps the base row (on 2.06 base and `dlc_01`
  agree on every field these bridges expose). `*_entry_source` returns 0 for base, n for the n-th DLC.
- **Why opt-in:** Steam installs `dlc/dlc_01` only for owners (depot 5001841, DLC app 5001840). Without
  it nothing changes.
- **Measured (2.06):** the DLC adds 142 faction nodes, 795 knowledge rows, 11 factions and 287
  characters; with both factionnode and knowledge merged every node has a place name
  (`Node_Ocean_IliyaIsland` → "Iliya Island"). The six `Contribution_*` items are all base items.
- **Tests:** 386 passed; strict clippy and `cargo check --lib` clean.

-----

## 2026-11-27 (#118) — Faction node place names; 2.06 inlined conditions

- **What changes:** every factionnode row names a `knowledgeinfo` row whose title is the place name
  (a `u32` at byte 11 after the key on 2.04–2.05.01, byte 8 after `[key][row index]` on 2.06; pinned on
  all 1,120 rows of five versions). New `crimson_factionnode_lookup_knowledge_key` and
  `crimson_factionnode_lookup_display_name` (any of the 15 languages).
- **Found on the way:** the knowledge scanner rejected an apostrophe, which hid
  `Knowledge_King's_Tomb_Cave`; it now reads 6,839 rows, matching the header. The 2.06 dye record tail is
  an inlined `CheckKnowledge` condition, so the parser now walks variable-length records. 2,564 anonymous
  `conditioninfo` rows were inlined as `01` + bytecode in ten tables ("Inlined conditions (2.06)" in
  `scripts/CLAUDE.md`).
- **Not established:** no owning-faction or region field on a node; what was ruled out is documented.
- **Tests:** 382 passed; strict clippy and `cargo check --lib` clean.

-----

## 2026-11-27 (#117) — Character faction membership and faction group names

- **What changes:** characterinfo's FactionKey (`u32`, byte 149 after the key on 2.04–2.05.01, byte 151
  after `[key][row index]` on 2.06; checked on all 7,315 rows of five versions). New
  `crimson_characterinfo_lookup_faction_key` / `_faction_member_count`. Faction rows' group and
  relation-group keys, with `crimson_faction_info_lookup_group_keys`,
  `_lookup_group_display_name` (PALOC `(group << 32) | 0x214`, 16965 → "Greymanes") and
  `_lookup_display_name`.
- **Why:** a save records relations between factions but not which faction an NPC belongs to.
- **Documented:** `_relationTypeRaw` 0 Neutral, 1 War, 2 Agreement, 3 BloodAlly, 4 ByGroup.
- **Tests:** 379 passed; strict clippy and `cargo check --lib` clean.

-----

## 2026-11-27 (#116) — Faction table bridge for FactionKey names

- **What changes:** `faction_info` parses `faction.pabgb` (135 rows on 2.06, plus `faction.dlc_01`); new
  `crimson_faction_info_load_from_bytes` / `_free` / `_entry_count` / `_lookup_string_key`.
- **Why:** CrimsonAtomtic looked FactionKey up at character.paloc's type byte, and factions share the
  1,000,000+ key range with characters, so FactionKey 1000000 (`Faction_Graymane`) read as "Hernandian
  Guard". Faction rows carry no localized name of their own.
- **Tests:** 379 passed; strict clippy clean.

-----

## 2026-11-27 (#115) — Crimson Desert 2.06: row names moved into the table headers

- **What changes:** 2.06 (paver `2/6/0`, build `0xe1bd9840`, `dlc_01` revision 11, Steam build
  26949954) lists `[key][u32 len][name][u32 offset][u32 size]` per row in every `.staticinfoheader`, and
  every body row opens `[key][u32 row index]`. `binary::static_header` reads it; iteminfo's `string_key`
  became a zero-width `HeaderName` filled from the header; skill and stringinfo round-trip the 2.06
  layout; the other table parsers rebuild the old layout in memory.
- **New C ABI (additive):** nine `*_load_from_bytes_with_header` loaders, because the eight body-only
  bridges find no rows in a 2.06 body alone and iteminfo needs the header for item names.
- **Field drift:** `dyecolorgroupinfo` color records grew from 8 to 22 bytes (explained in #118).
- **Content:** base iteminfo −1005744 (row 3,340) / +1007080 (row 6,076), so CE item IDs 3,340–6,075
  moved down by one; the 1,311 DLC-only IDs kept theirs.
- **Tests:** 377 passed; `_probe_skill_entry_failures` 2163 / 2163; `export_for_ce.py` 8,379 ok; every
  live save, 2.06 included, decodes with no trailing pad.
- **Downstream:** CrimsonAtomtic had to switch those nine loader calls.

-----

## Older entries

Not backfilled. For PRs before #115, read `git log --merges` and the PR descriptions on GitHub. The
per-patch drift history (1.03 → 2.06) is in [`validated-patches.md`](validated-patches.md).
