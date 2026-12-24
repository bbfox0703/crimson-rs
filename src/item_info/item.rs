use super::inline_condition::read_item_probed;
use super::keys::*;
use super::structs::*;
use crate::binary::*;
use crate::py_binary_struct;

// ── ItemInfo row layout ─────────────────────────────────────────────────────
//
// The parser reads the latest patch's layout only; what each patch changed and
// how it was pinned is in `docs/validated-patches.md`.
//
//   - **Row head.** The name is not in the row: the `.staticinfoheader` lists
//     `[key][u32 len][name][u32 offset][u32 size]` per row (see
//     `binary::static_header`), and the row opens `[key][u32 row index]`.
//     `string_key` is therefore a `HeaderName`, which takes no bytes in the row
//     and is filled in from the header by `parse_iteminfo_with_header`. In the
//     base table the row index equals the row's position; in `iteminfo.dlc_01`
//     it does not, and its meaning there is open.
//   - **A fixed block, then the variable part.** `is_blocked` through
//     `unk_post_max_charged_b` sit at fixed offsets on every row, u8s first,
//     then (mostly) u32s. The struct below is in file order, not topic order.
//   - **Empty lists and strings cost one byte.** Most top-level lists are
//     `CFlaggedArray` (`0x00`, or `0x01` + a `CArray`), the three display texts
//     are `OptLocalizableString`, and `drop_default_data`, `sharpness_data` and
//     `inspect_action` are `COptional`. Lists inside elements keep the plain
//     count prefix.
//   - **Some fields cannot be ordered from the data.** Where two fields are
//     always equal or always zero (`is_dyeable` / `is_editable_grime`,
//     `material_key` / `material_match_info`, the zero u8s and u32s of the
//     fixed block), the struct keeps an order that round-trips but is not
//     proven.
//   - Fields named `unk_*` have no known game name and are named for their
//     position.

py_binary_struct! {
    pub struct ItemInfo<'a> {
        // 2.06: the name lives in the `.staticinfoheader`; no bytes here.
        pub string_key: HeaderName<'a>,
        pub key: ItemKey,
        // The row's index: its position in the base table, not in `dlc_01`.
        pub row_index: u32,
        pub is_blocked: u8,
        pub max_endurance: u16,
        pub max_stack_count: u64,
        pub apply_drop_stat_type: u8,
        // Three-valued: 0 marks an important item, 2 the rest; 1 is rare.
        pub item_importance_kind: u8,
        pub is_dyeable: u8,
        pub is_editable_grime: u8,
        pub discardable: u8,
        // 1 on the items whose `item_type` is 102 or 103, mostly gimmick attach
        // and puzzle parts (`Item_gimmick_puzzle_antumbra_tokamak_*`,
        // `Item_gimmick_attach_*`), and 0 elsewhere.
        pub unk_post_discardable: u8,
        // Set on the `Trade_*_PackedInVehicle` items.
        pub is_packed_in_vehicle: u8,
        pub is_housing_only: u8,
        pub is_destroy_when_broken: u8,
        pub hide_from_inventory_on_pop_item: u8,
        pub is_blocked_store_sell: u8,
        pub enable_equip_in_clone_actor: u8,
        pub is_save_game_data_at_use_item: u8,
        pub is_preserved_on_extract: u8,
        pub is_has_item_use_data_inventory_buff: u8,
        pub is_preorder_item: u8,
        pub is_wild: u8,
        pub is_tower_shield_item: u8,
        pub is_shield_item: u8,
        pub is_logout_at_use_item: u8,
        pub enable_alert_system_to_ui: u8,
        // A flag of its own, not a byte of `packed_item_info`: reading it as one
        // puts the keys that follow one byte out of step.
        pub unk_pre_packed_item_flag: u8,
        pub is_editor_usable: u8,
        pub use_map_icon_alert: u8,
        // Boolean: marks items that take part in the equip quick bar. Every
        // weapon, armor piece, accessory and tool-slot tool reads 1; quest
        // items, recipes, consumables and cosmetic items read 0.
        pub is_equip_quick_slot_visible: u8,
        pub use_immediately: u8,
        pub apply_max_stack_cap: u8,
        pub can_disassemble: u8,
        pub is_register_trade_market: u8,
        pub use_drop_set_target: u8,
        pub delete_by_gimmick_unlock: u8,
        pub is_all_gimmick_sealable: u8,
        pub item_type: u8,
        pub knowledge_obtain_type: u8,
        pub item_tier: u8,
        pub usable_alert_type: u8,
        pub item_charge_type: u8,
        // Boolean of unknown role.
        pub unk_post_apply_drop_stat_type: u8,
        pub look_detail_mission_info: MissionKey,
        pub look_detail_game_advice_info_wrapper: GameAdviceInfoKey,
        pub convert_item_info_by_drop_npc: ItemKey,
        pub unpacked_item_info: ItemKey,
        // 0 on nearly every item; an ItemKey-shaped value on the
        // `Wood_Branch_*` gathering-node tiers.
        pub unk_pre_respawn_a: u32,
        pub broken_item_prefix_string: LocalStringInfoKey,
        pub equip_type_info: EquipTypeKey,
        pub material_key: u32,
        pub map_icon_path: StringInfoKey,
        pub packed_item_info: ItemKey,
        pub gimmick_info: GimmickInfoKey,
        pub destroy_effec_info: EffectKey,
        pub equipable_level: u32,
        pub minimum_extract_enchant_level: u16,
        pub category_info: CategoryKey,
        pub gimmick_unlock_message_local_string_info: LocalStringInfoKey,
        pub knowledge_info: KnowledgeKey,
        pub max_drop_result_sub_item_count: u32,
        pub equipable_hash: u32,
        pub default_sub_item: SubItem,
        pub discard_offset_y: f32,
        pub extract_multi_change_info: MultiChangeKey,
        pub material_match_info: MaterialMatchKey,
        pub shared_cool_time_group_name_hash: u32,
        pub unk_pre_max_endurance_a: u32,
        pub max_charged_useable_count: u32,
        pub unk_post_max_charged_a: u32,
        pub unk_post_max_charged_b: u32,
        pub item_name: OptLocalizableString<'a>,
        pub item_desc: OptLocalizableString<'a>,
        pub item_desc2: OptLocalizableString<'a>,
        pub item_memo: CString<'a>,
        pub filter_type: CString<'a>,
        // Empty except on the `iteminfo.dlc_01` ship cannons, which read
        // "env_walla_ship_combat_cannon_ready" / "SoundNameOnMaxCharged". Named
        // from those rows.
        pub charged_sound_name: CString<'a>,
        pub charged_sound_param: CString<'a>,
        // Jenkins hashes of a string that lives in `stringinfo`; the empty
        // string hashes to 0xeac5e173.
        pub unk_texture_path: StringInfoKey,
        pub emoji_texture_id: StringInfoKey,
        pub occupied_equip_slot_data_list: CFlaggedArray<OccupiedEquipSlotData>,
        pub item_tag_list: CFlaggedArray<u32>,
        pub item_use_info_list: CFlaggedArray<ItemUseKey>,
        pub item_icon_list: CArray<ItemIconData>,
        pub equip_passive_skill_list: CFlaggedArray<PassiveSkillLevel>,
        pub gimmick_tag_list: CFlaggedArray<CString<'a>>,
        pub sealable_item_info_list: CFlaggedArray<SealableItemInfo<'a>>,
        pub sealable_character_info_list: CFlaggedArray<SealableItemInfo<'a>>,
        pub sealable_gimmick_info_list: CFlaggedArray<SealableItemInfo<'a>>,
        pub sealable_gimmick_tag_list: CFlaggedArray<SealableItemInfo<'a>>,
        pub sealable_tribe_info_list: CFlaggedArray<SealableItemInfo<'a>>,
        pub sealable_money_info_list: CFlaggedArray<ItemKey>,
        pub transmutation_material_gimmick_list: CFlaggedArray<GimmickInfoKey>,
        pub transmutation_material_item_list: CFlaggedArray<ItemKey>,
        pub transmutation_material_item_group_list: CFlaggedArray<ItemGroupKey>,
        pub multi_change_info_list: CFlaggedArray<MultiChangeKey>,
        pub reserve_slot_target_data_list: CFlaggedArray<ReserveSlotTargetData>,
        // Absent where it would be all defaults (no sockets, tag-18 sub item).
        pub drop_default_data: COptional<DropDefaultData>,
        pub enchant_data_list: EnchantDataList,
        pub unk_pre_gimmick_visual: u32 => equip_type_info.0 != 0 || item_type == 74,
        pub price_list: CArray<ItemPriceInfo>,
        pub docking_child_data: COptional<DockingChildData<'a>>,
        // Empty except on the `Item_wagon_wheel_*` items, one element per wheel
        // socket. `docking_child_data` above is a separate, singular field.
        pub docking_child_data_list: CFlaggedArray<DockingChildData<'a>>,
        pub inventory_change_data: COptional<InventoryChangeData>,
        pub fixed_page_data_list: CFlaggedArray<PageData<'a>>,
        pub dynamic_page_data_list: CFlaggedArray<PageData<'a>>,
        pub inspect_data_list: CFlaggedArray<InspectData<'a>>,
        pub inspect_action: COptional<InspectAction<'a>>,
        // Reads 1 on every item.
        pub unk_pre_cooltime_flag: u8,
        pub cooltime: i64,
        pub unk_post_cooltime_a: i64,
        pub unk_post_cooltime_b: i64,
        pub sharpness_data: COptional<ItemInfoSharpnessData>,
        pub hackable_character_group_info_list: CFlaggedArray<CharacterGroupKey>,
        pub item_group_info_list: CArray<ItemGroupKey>,
        pub pattern_description_data_list: CFlaggedArray<PatternDescriptionData<'a>>,
        pub item_bundle_data_list: CFlaggedArray<ItemBundleData>,
        pub money_type_define: COptional<MoneyTypeDefine<'a>>,
        // Absent on base-table items; some `iteminfo.dlc_01` rows carry it.
        pub unk_pre_respawn_block: COptional<UnkPreRespawnBlock>,
        pub respawn_time_seconds: i64,
        pub repair_data_list: CFlaggedArray<RepairData>,
        // Prefab and gimmick-visual entries in one list (see
        // `MergedPrefabVisualData`).
        pub merged_prefab_visual_list: CArray<MergedPrefabVisualData>,
        // InventoryKey slots; 0xFF marks an unused slot. Slot 0 is the item's
        // inventory, which `crimson_iteminfo_lookup_inventory_info` returns.
        pub inventory_info_list: [u16; 12],
    }
}

/// Parse a 2.06 iteminfo table: the rows its `.staticinfoheader` lists, in
/// order, each with `string_key` filled in from the header. Fails on a header
/// that is not the 2.06 shape, a row whose key disagrees with the header, or a
/// row the parser does not consume exactly.
pub fn parse_iteminfo_with_header<'a>(
    body: &'a [u8],
    header: &'a [u8],
) -> std::io::Result<Vec<ItemInfo<'a>>> {
    use std::io::{Error, ErrorKind};
    let rows = crate::binary::static_header::parse_named_header(header, 2, 4)
        .ok_or_else(|| Error::new(ErrorKind::InvalidData, "not a 2.06 iteminfo header"))?;
    // The rows must tile the body: a skipped row or bytes after the last row
    // would otherwise be lost on write-back.
    if !crate::binary::static_header::rows_are_packed(&rows, body.len()) {
        return Err(Error::new(
            ErrorKind::InvalidData,
            "iteminfo header rows do not tile the body (gap, overlap or trailing bytes)",
        ));
    }
    let mut out = Vec::with_capacity(rows.len());
    for (i, r) in rows.iter().enumerate() {
        let row = body.get(r.range()).ok_or_else(|| {
            Error::new(ErrorKind::UnexpectedEof, format!("row {i} ({}) runs past the body", r.name))
        })?;
        let (mut item, off) = read_item_probed(0, |o| ItemInfo::read_from(row, o), |end| end == row.len())
            .map_err(|e| Error::new(e.kind(), format!("row {i} ({}): {e}", r.name)))?;
        if off != row.len() {
            return Err(Error::new(
                ErrorKind::InvalidData,
                format!("row {i} ({}): {} of {} bytes read", r.name, off, row.len()),
            ));
        }
        if u64::from(item.key.0) != r.key {
            return Err(Error::new(
                ErrorKind::InvalidData,
                format!("row {i}: key {} in the row, {} in the header", item.key.0, r.key),
            ));
        }
        item.string_key = HeaderName { data: r.name };
        out.push(item);
    }
    Ok(out)
}

/// Read the row at `*offset` of an iteminfo body read without its header, and
/// move `*offset` past it. Use this instead of `ItemInfo::read_from`, which
/// fails on a row that holds an inline condition. Without the header the row's
/// end is not known, so a condition's length is accepted when the next row
/// also reads, or the body ends there.
pub fn read_item<'a>(data: &'a [u8], offset: &mut usize) -> std::io::Result<ItemInfo<'a>> {
    let read = |o: &mut usize| ItemInfo::read_from(data, o);
    let (item, end) = read_item_probed(*offset, read, |end| {
        end == data.len() || read_item_probed(end, read, |_| true).is_ok()
    })?;
    *offset = end;
    Ok(item)
}

/// [`read_item`] that also records the byte range of every field it reads.
pub fn read_item_tracked<'a>(
    data: &'a [u8],
    offset: &mut usize,
    path: &mut String,
    ranges: &mut Vec<FieldRange>,
) -> std::io::Result<ItemInfo<'a>> {
    let base = path.clone();
    let read = |o: &mut usize| {
        let (mut p, mut r) = (base.clone(), Vec::new());
        ItemInfo::read_tracked(data, o, &mut p, &mut r).map(|item| (item, r))
    };
    let probed = read_item_probed(*offset, read, |end| {
        end == data.len() || read_item_probed(end, |o| ItemInfo::read_from(data, o), |_| true).is_ok()
    });
    let ((item, found), end) = match probed {
        Ok(v) => v,
        Err(e) => {
            // Read once more into the caller's buffers, so `offset` and `path`
            // show where the read stopped.
            let _ = ItemInfo::read_tracked(data, offset, path, ranges);
            return Err(e);
        }
    };
    ranges.extend(found);
    *offset = end;
    Ok(item)
}

#[cfg(test)]
mod tests {
    use super::*;

    // The live install's tables; the tests skip without one.
    fn try_load_binary() -> Option<Vec<u8>> {
        crate::binary::gamedata_layout::extract_bin(&crate::binary::gamedata_layout::body("iteminfo"))
    }

    #[test]
    fn test_parse_first_item() {
        let Some(data) = try_load_binary() else {
            eprintln!("skipping: no game install");
            return;
        };
        let mut offset = 0;
        let item = read_item(&data, &mut offset).unwrap();
        assert_eq!(item.key, ItemKey(2200));
        assert_eq!(item.row_index, 0);
        // 2.06: the name comes from the header, not the row.
        assert_eq!(item.string_key.data, "");
    }

    #[test]
    fn test_parse_with_header() {
        let header = crate::binary::gamedata_layout::extract_bin(&crate::binary::gamedata_layout::header("iteminfo"));
        let (Some(data), Some(header)) = (try_load_binary(), header) else {
            eprintln!("skipping: no game install");
            return;
        };
        let items = parse_iteminfo_with_header(&data, &header).unwrap();
        assert_eq!(items[0].key, ItemKey(2200));
        assert_eq!(items[0].string_key.data, "Pyeonjeon_Arrow");
        assert!(items.iter().enumerate().all(|(i, it)| it.row_index as usize == i));
    }

    /// Every row of the live install's iteminfo, base and `dlc_01`, writes back
    /// byte for byte. The DLC half matters: some fields are populated only in
    /// the DLC table. Skips without an install; the DLC half skips without
    /// `dlc_01`.
    #[test]
    fn live_iteminfo_rows_write_back_byte_for_byte() {
        use crate::binary::BinaryWrite;
        use crate::binary::gamedata_layout::{body, extract_bin, extract_dlc_bin, header};
        let tables = [
            ("iteminfo", extract_bin(&body("iteminfo")), extract_bin(&header("iteminfo"))),
            (
                "iteminfo.dlc_01",
                extract_dlc_bin("dlc_01", &body("iteminfo.dlc_01")),
                extract_dlc_bin("dlc_01", &header("iteminfo.dlc_01")),
            ),
        ];
        for (name, b, h) in tables {
            let (Some(b), Some(h)) = (b, h) else {
                eprintln!("skipping {name}: not installed");
                continue;
            };
            let rows = crate::binary::static_header::parse_named_header(&h, 2, 4).expect("2.06 header");
            let items = parse_iteminfo_with_header(&b, &h).unwrap();
            assert_eq!(items.len(), rows.len(), "{name}: rows");
            for (item, row) in items.iter().zip(&rows) {
                let mut out = Vec::new();
                item.write_to(&mut out).unwrap();
                assert!(out == b[row.range()], "{name}: row {} ({}) differs on write-back", item.key.0, row.name);
            }
            eprintln!("{name}: {} rows write back byte for byte", items.len());

            // A header that drops the last row does not tile the body and is
            // refused.
            let mut short = ((rows.len() - 1) as u16).to_le_bytes().to_vec();
            for r in &rows[..rows.len() - 1] {
                short.extend_from_slice(&(r.key as u32).to_le_bytes());
                short.extend_from_slice(&(r.name.len() as u32).to_le_bytes());
                short.extend_from_slice(r.name.as_bytes());
                short.extend_from_slice(&r.offset.to_le_bytes());
                short.extend_from_slice(&r.size.to_le_bytes());
            }
            assert!(parse_iteminfo_with_header(&b, &short).is_err(), "{name}: short header");
        }
    }
}

/// The row layout on hand-built rows; nothing here needs the game.
#[cfg(test)]
mod row_tests {
    use super::*;
    use crate::item_info::inline_condition::InlineCondition;
    use crate::item_info::test_rows::{ItemRow, le, numbered};
    use crate::test_synthetic::{lp, row, table_206};

    /// Bytecode with a `01` in it, as real conditions have.
    const CODE: [u8; 6] = [1, 3, 0x73, 1, 0, 9];

    /// `(body, header)` of a table with one row per entry.
    fn table(rows: &[(u64, &str, &ItemRow)]) -> (Vec<u8>, Vec<u8>) {
        let rows: Vec<_> = rows.iter().map(|&(k, n, r)| row(k, n, r.bytes())).collect();
        table_206(&rows, 2, 4)
    }

    fn written(item: &ItemInfo) -> Vec<u8> {
        let mut out = Vec::new();
        item.write_to(&mut out).unwrap();
        out
    }

    fn sealable(tag: u8, key: u32, unknown: u64, value: Vec<u8>) -> Vec<u8> {
        le![tag, key, unknown, value]
    }

    fn stat_data() -> Vec<u8> {
        let one = |stat: u32, v: i64| le![1u32, stat, v];
        le![one(1, -5), one(2, 6), one(3, 7), 1u32, 4u32, -8i8]
    }

    fn enchant(level: u16) -> Vec<u8> {
        le![level, stat_data(), 1u32, 11u32, 12u64, 13u32, 14u32, 1u32, 15u32, 16u32, 17u32]
    }

    fn docking(gimmick: u32, slot_key: &str) -> Vec<u8> {
        let head = le![gimmick, 22u32, 23u32, "Parent", "Child", 24u32, 25u32, 26u32, 27u32, 28u16, 29u32];
        let flags = le![31u8, 32u8, 33u8, 34u8, 35u8, 36u8, 37u32, 38u8, 39u8, 40u8, 41u8, 42u8, 43u32, 44u8];
        le![head, flags, slot_key, 45u8, 46u32, 47u32, 48u32, 49u32, 50u32, 51u8]
    }

    fn page(left: &str, condition: &[u8], flags: [u8; 2]) -> Vec<u8> {
        le![left, "right", 61u32, 62u32, condition.to_vec(), flags.to_vec()]
    }

    fn inspect() -> Vec<u8> {
        let a = le![71u32, 72u32, 73u32, 74u32, "Socket", 75u32, 76u32, 77u8, 78u32, 3u8, 79u64, "Look"];
        le![a, 80u32, 81u8, 82u32, 83u32, 84u8, 85u32, 86u8, 87u8, 88u32, 89u32, 0.5f32, 1.25f32]
    }

    /// Every list and optional populated, every element field a value of its own.
    fn full_row() -> ItemRow {
        let unit = le!["UiMoney", 90u32, 91u32, 92u32, 4u8, 93u64, "Coin", 5u8, 94u64, "Shiny"];
        let prefab = le![
            [1.0f32, 2.0, 3.0].iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>(),
            1u32, 101u32, 1u32, 102u32, 2u32, 103u16, 104u16, 1u32, 105u32, 106u32, 1u8, 2u8, 3u8,
        ];
        ItemRow::numbered()
            .with("default_sub_item", le![9u8, 7000u32])
            .with("discard_offset_y", le![-1.5f32])
            .with("item_name", le![2u8, 0x1234_5678_9ABCu64, "Name"])
            .with("item_desc", le![3u8, 5u64, "Desc"])
            .with("item_desc2", le![4u8, 6u64, "Desc2"])
            .with("item_memo", lp("memo"))
            .with("filter_type", lp("Filter"))
            .with("charged_sound_name", lp("sound"))
            .with("charged_sound_param", lp("param"))
            .with("unk_texture_path", le![201u32])
            .with("emoji_texture_id", le![202u32])
            .with("occupied_equip_slot_data_list", le![1u8, 1u32, 203u32, 2u32, 4u8, 5u8])
            .with("item_tag_list", le![1u8, 2u32, 204u32, 205u32])
            .with("item_use_info_list", le![1u8, 1u32, 206u32])
            .with("item_icon_list", le![1u32, 207u32, 208u32, 1u8, 2u32, 209u32, 210u32, 2u8])
            .with("equip_passive_skill_list", le![1u8, 1u32, 211u32, 212u32])
            .with("gimmick_tag_list", le![1u8, 2u32, "tag_a", "tag_b"])
            .with("sealable_item_info_list", le![1u8, 1u32, sealable(0, 1, 2, le![213u32])])
            .with("sealable_character_info_list", le![1u8, 1u32, sealable(3, 3, 4, le![214u32])])
            .with("sealable_gimmick_info_list", le![1u8, 1u32, sealable(1, 5, 6, le![215u32])])
            .with("sealable_gimmick_tag_list", le![1u8, 1u32, sealable(2, 7, 8, lp("seal_tag"))])
            .with("sealable_tribe_info_list", le![1u8, 1u32, sealable(4, 9, 10, le![216u32])])
            .with("sealable_money_info_list", le![1u8, 1u32, 217u32])
            .with("transmutation_material_gimmick_list", le![1u8, 1u32, 218u32])
            .with("transmutation_material_item_list", le![1u8, 1u32, 219u32])
            .with("transmutation_material_item_group_list", le![1u8, 1u32, 220u16])
            .with("multi_change_info_list", le![1u8, 1u32, 221u32])
            .with("reserve_slot_target_data_list", le![1u8, 1u32, 222u32, 223u32])
            .with("drop_default_data", le![1u8, 224u16, 1u32, 225u32, 1u32, 226u32, 227u64, 3u8, 228u32, 4u8, 1u8])
            .with("enchant_data_list", le![1u8, 2u32, enchant(1), 0xABCDu32, enchant(2)])
            .with("unk_pre_gimmick_visual", le![229u32])
            .with("price_list", le![1u32, 230u32, 231u64, 232u32, 233u32])
            .with("docking_child_data", le![1u8, docking(21, "slot_one")])
            .with("docking_child_data_list", le![1u8, 1u32, docking(234, "slot_two")])
            .with("inventory_change_data", le![1u8, 6u8, 235u32, 236u32, 237u32, 238u16])
            .with("fixed_page_data_list", le![1u8, 1u32, page("fixed", &[0], [7, 8])])
            .with("dynamic_page_data_list", le![1u8, 1u32, page("dynamic", &[0], [9, 2])])
            .with("inspect_data_list", le![1u8, 1u32, inspect()])
            .with("inspect_action", le![1u8, 239u32, 240u32, "catcher", "target"])
            .with("cooltime", le![-241i64])
            .with("unk_post_cooltime_a", le![242i64])
            .with("unk_post_cooltime_b", le![243i64])
            .with("sharpness_data", le![1u8, 244u16, 245u16, stat_data()])
            .with("hackable_character_group_info_list", le![1u8, 1u32, 246u16])
            .with("item_group_info_list", le![2u32, 247u16, 248u16])
            .with(
                "pattern_description_data_list",
                le![1u8, 1u32, 249u32, 1u32, 1u8, 2u8, 250u32, 251u32, "pattern"],
            )
            .with("item_bundle_data_list", le![1u8, 1u32, 252u64, 253u32])
            .with("money_type_define", le![1u8, 254u64, 1u32, 255u32, unit])
            .with(
                "unk_pre_respawn_block",
                le![1u8, 1u32, 0u8, 1u32, 11u32, 8u64, 10u64, 9u64, 4u32, 1u32, 256u16],
            )
            .with("respawn_time_seconds", le![257i64])
            .with("repair_data_list", le![1u8, 1u32, 258u32, 259u16, 2u8, 260u64])
            .with("merged_prefab_visual_list", le![1u32, prefab])
            .with("inventory_info_list", (300u16..312).flat_map(u16::to_le_bytes).collect())
    }

    /// Each fixed field reads its own bytes: every one holds another value.
    #[test]
    fn fixed_block_fields_read_from_their_own_positions() {
        let r = ItemRow::numbered();
        let (body, header) = table(&[(77, "Item_Numbered", &r)]);
        let items = parse_iteminfo_with_header(&body, &header).unwrap();
        let item = &items[0];
        assert_eq!((item.key, item.row_index, item.string_key.data), (ItemKey(77), 0, "Item_Numbered"));
        macro_rules! check {
            ($($f:ident $(. $t:tt)?),* $(,)?) => {
                $(assert_eq!(item.$f$(.$t)? as u64, numbered(stringify!($f)), stringify!($f));)*
            };
        }
        check!(
            is_blocked, max_endurance, max_stack_count, apply_drop_stat_type, item_importance_kind, is_dyeable,
            is_editable_grime, discardable, unk_post_discardable, is_packed_in_vehicle, is_housing_only,
            is_destroy_when_broken, hide_from_inventory_on_pop_item, is_blocked_store_sell,
            enable_equip_in_clone_actor, is_save_game_data_at_use_item, is_preserved_on_extract,
            is_has_item_use_data_inventory_buff, is_preorder_item, is_wild, is_tower_shield_item, is_shield_item,
            is_logout_at_use_item, enable_alert_system_to_ui, unk_pre_packed_item_flag, is_editor_usable,
            use_map_icon_alert, is_equip_quick_slot_visible, use_immediately, apply_max_stack_cap, can_disassemble,
            is_register_trade_market, use_drop_set_target, delete_by_gimmick_unlock, is_all_gimmick_sealable,
            item_type, knowledge_obtain_type, item_tier, usable_alert_type, item_charge_type,
            unk_post_apply_drop_stat_type, look_detail_mission_info.0, look_detail_game_advice_info_wrapper.0,
            convert_item_info_by_drop_npc.0, unpacked_item_info.0, unk_pre_respawn_a, broken_item_prefix_string.0,
            equip_type_info.0, material_key, map_icon_path.0, packed_item_info.0, gimmick_info.0,
            destroy_effec_info.0, equipable_level, minimum_extract_enchant_level, category_info.0,
            gimmick_unlock_message_local_string_info.0, knowledge_info.0, max_drop_result_sub_item_count,
            equipable_hash, extract_multi_change_info.0, material_match_info.0, shared_cool_time_group_name_hash,
            unk_pre_max_endurance_a, max_charged_useable_count, unk_post_max_charged_a, unk_post_max_charged_b,
        );
        assert_eq!(written(item), body);
    }

    /// Every list and optional carries its elements through, in the documented
    /// field order, and the row writes back byte for byte.
    #[test]
    fn populated_lists_and_optionals_read_and_write_back() {
        let r = full_row();
        let (body, header) = table(&[(5, "Item_Full", &r)]);
        let items = parse_iteminfo_with_header(&body, &header).unwrap();
        let it = &items[0];
        assert_eq!(written(it), body);

        assert!(matches!(it.default_sub_item.value, SubItemValue::Gimmick(GimmickInfoKey(7000))));
        assert_eq!(it.discard_offset_y, -1.5);
        assert_eq!((it.item_name.category, it.item_name.index), (2, 0x1234_5678_9ABC));
        assert_eq!((it.item_name.default.as_str(), it.item_desc2.default.as_str()), ("Name", "Desc2"));
        assert_eq!((it.charged_sound_name.as_str(), it.charged_sound_param.as_str()), ("sound", "param"));
        assert_eq!(it.occupied_equip_slot_data_list.items[0].equip_slot_name_index_list.items, [4, 5]);
        assert_eq!(it.item_tag_list.items, [204, 205]);
        let icon = &it.item_icon_list.items[0];
        assert_eq!((icon.icon_path.0, icon.icon_path_alt.0, icon.check_exist_sealed_data), (207, 208, 1));
        assert_eq!((&icon.gimmick_state_list.items[..], icon.unk_flag), (&[209, 210][..], 2));
        assert_eq!(it.gimmick_tag_list.items[1].as_str(), "tag_b");

        let seal = &it.sealable_item_info_list.items[0];
        assert_eq!((seal.type_tag, seal.item_key, seal.unknown0), (0, ItemKey(1), 2));
        assert!(matches!(seal.value, SealableValue::Item(ItemKey(213))));
        assert!(matches!(it.sealable_character_info_list.items[0].value, SealableValue::Character(CharacterKey(214))));
        assert!(matches!(it.sealable_gimmick_info_list.items[0].value, SealableValue::Gimmick(GimmickInfoKey(215))));
        assert!(matches!(&it.sealable_gimmick_tag_list.items[0].value, SealableValue::String(s) if s.as_str() == "seal_tag"));
        assert!(matches!(it.sealable_tribe_info_list.items[0].value, SealableValue::Tribe(TribeInfoKey(216))));

        let dd = it.drop_default_data.value.as_ref().unwrap();
        assert_eq!((dd.drop_enchant_level, dd.socket_valid_count, dd.use_socket), (224, 4, 1));
        assert_eq!(dd.socket_item_list.items, [ItemKey(225)]);
        let material = &dd.add_socket_material_item_list.items[0];
        assert_eq!((material.item, material.value), (ItemKey(226), 227));
        assert!(matches!(dd.default_sub_item.value, SubItemValue::Character(CharacterKey(228))));

        let ench = &it.enchant_data_list;
        assert_eq!(ench.items.iter().map(|e| e.level).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(ench.separators, [0xABCD]);
        let stats = &ench.items[1].enchant_stat_data;
        assert_eq!(stats.max_stat_list.items[0].change_mb, -5);
        assert_eq!(stats.stat_list_static_level.items[0].change_mb, -8);
        assert_eq!(ench.items[1].equip_buffs.items[0].level, 16);
        assert_eq!(ench.items[1].unk_post_equip_buffs, 17);
        assert_eq!(it.unk_pre_gimmick_visual, Some(229));
        assert_eq!(it.price_list.items[0].price.price, 231);

        let dock = it.docking_child_data.value.as_ref().unwrap();
        assert_eq!((dock.gimmick_info_key.0, dock.docking_tag_name_hash), (21, [24, 25, 26, 27]));
        assert_eq!((dock.docking_slot_key.as_str(), dock.summon_tag_name_hash), ("slot_one", [46, 47, 48, 49]));
        assert_eq!((dock.unk_post_summon_tag_a, dock.unk_post_summon_tag_b), (50, 51));
        assert_eq!(it.docking_child_data_list.items[0].docking_slot_key.as_str(), "slot_two");
        assert_eq!(it.inventory_change_data.value.as_ref().unwrap().to_inventory_info.0, 238);

        let p = &it.dynamic_page_data_list.items[0];
        assert_eq!((p.left_page_texture_path.as_str(), &p.unk_page_condition), ("dynamic", &InlineCondition(None)));
        assert_eq!((p.unk_post_page_condition, p.unk_post_right_page_related_knowledge_info), (9, 2));
        let ins = &it.inspect_data_list.items[0];
        assert_eq!((ins.item_desc.index, ins.item_desc.default.as_str(), ins.board_key), (79, "Look", 80));
        assert_eq!((ins.unk_post_inspect_effect_a, ins.unk_post_inspect_effect_b), (0.5, 1.25));
        assert_eq!(it.inspect_action.value.as_ref().unwrap().catch_target_socket_name.as_str(), "target");

        assert_eq!((it.cooltime, it.unk_post_cooltime_a, it.unk_post_cooltime_b), (-241, 242, 243));
        assert_eq!(it.sharpness_data.value.as_ref().unwrap().craft_tool_info.0, 245);
        assert_eq!(it.pattern_description_data_list.items[0].param_string_list.items[0].param_string.as_str(), "pattern");
        let money = it.money_type_define.value.as_ref().unwrap();
        assert_eq!((money.price_floor_value, money.unit_data_list_map.items[0].key), (254, 255));
        assert_eq!(money.unit_data_list_map.items[0].value.item_desc.default.as_str(), "Shiny");
        let respawn = it.unk_pre_respawn_block.value.as_ref().unwrap();
        assert_eq!((respawn.unk_pre_respawn_data_list.items[0].unk_d, respawn.unk_b), (9, 4));
        assert_eq!(it.respawn_time_seconds, 257);
        assert_eq!(it.repair_data_list.items[0].resource_item_count, 260);
        let vis = &it.merged_prefab_visual_list.items[0];
        assert_eq!((vis.scale, &vis.equip_slot_list.items[..]), ([1.0, 2.0, 3.0], &[103, 104][..]));
        assert_eq!((vis.is_craft_material, vis.use_gimmick_prefab, vis.unk_post_flag), (1, 2, 3));
        assert_eq!(it.inventory_info_list, std::array::from_fn(|i| 300 + i as u16));
    }

    /// `unk_pre_gimmick_visual` takes bytes only on a row with an equip type or
    /// item type 74.
    #[test]
    fn gimmick_visual_field_depends_on_equip_type_or_item_type() {
        let four = le![0x55u32];
        let equip = ItemRow::plain().with("equip_type_info", le![3u32]).with("unk_pre_gimmick_visual", four.clone());
        let gem = ItemRow::plain().with("item_type", le![74u8]).with("unk_pre_gimmick_visual", four);
        let (body, header) = table(&[(1, "Equip", &equip), (2, "Gem", &gem), (3, "Plain", &ItemRow::plain())]);
        let items = parse_iteminfo_with_header(&body, &header).unwrap();
        let got: Vec<_> = items.iter().map(|i| i.unk_pre_gimmick_visual).collect();
        assert_eq!(got, [Some(0x55), Some(0x55), None]);
        assert_eq!(items.iter().flat_map(written).collect::<Vec<_>>(), body);
    }

    /// Two conditions in one row, which needs a length for each. The header
    /// gives the row's end; without it the next row's start does.
    #[test]
    fn inline_conditions_are_read_with_and_without_the_header() {
        let r = full_row()
            .with("fixed_page_data_list", le![1u8, 1u32, page("fixed", &[&[1], &CODE[..]].concat(), [7, 8])])
            .with("dynamic_page_data_list", le![1u8, 1u32, page("dynamic", &[1, 0x44, 0x55], [9, 2])]);
        let (body, header) = table(&[(5, "Conditional", &r), (6, "Next", &ItemRow::plain())]);
        assert!(ItemInfo::read_from(&body, &mut 0).is_err(), "a plain read cannot know the lengths");

        let check = |it: &ItemInfo| {
            assert_eq!(it.fixed_page_data_list.items[0].unk_page_condition, InlineCondition(Some(&CODE[..])));
            assert_eq!(it.dynamic_page_data_list.items[0].unk_page_condition, InlineCondition(Some(&[0x44, 0x55][..])));
            assert_eq!(written(it), body[..8 + r.bytes().len()]);
        };
        check(&parse_iteminfo_with_header(&body, &header).unwrap()[0]);

        let mut off = 0;
        check(&read_item(&body, &mut off).unwrap());
        assert_eq!(off, 8 + r.bytes().len());
        let next = read_item(&body, &mut off).unwrap();
        assert_eq!((next.key, next.row_index, off), (ItemKey(6), 1, body.len()));
    }

    /// The tracked read returns the same item, its ranges tile the row, and the
    /// ranges of every top-level field cover that field's bytes and no others.
    #[test]
    fn tracked_ranges_match_the_field_layout() {
        let r = full_row()
            .with("dynamic_page_data_list", le![1u8, 1u32, page("dynamic", &[&[1], &CODE[..]].concat(), [9, 2])]);
        let (body, _) = table(&[(5, "Conditional", &r), (6, "Next", &ItemRow::plain())]);
        let end = 8 + r.bytes().len();
        let (mut off, mut path, mut ranges) = (0, "[0]".to_owned(), Vec::new());
        let item = read_item_tracked(&body, &mut off, &mut path, &mut ranges).unwrap();
        assert_eq!((off, path.as_str()), (end, "[0]"));
        assert_eq!(written(&item), body[..end]);

        let mut at = 0;
        for f in &ranges {
            assert_eq!(f.start, at, "{} leaves a gap or overlaps", f.path);
            at = f.end;
        }
        assert_eq!(at, end);

        let head = [("key", 4), ("row_index", 4)];
        let mut at = 0;
        for (name, len) in head.into_iter().chain(r.fields.iter().map(|f| (f.0, f.1.len()))) {
            let of_field = |p: &str| {
                p.strip_prefix("[0].").and_then(|p| p.strip_prefix(name)).is_some_and(|t| t.is_empty() || t.starts_with(['.', '[']))
            };
            let span: Vec<_> = ranges.iter().filter(|f| of_field(&f.path)).collect();
            assert_eq!(span.first().map(|f| f.start), Some(at), "{name} starts");
            at += len;
            assert_eq!(span.last().map(|f| f.end), Some(at), "{name} ends");
        }

        let find = |p: &str| ranges.iter().find(|f| f.path == p).unwrap_or_else(|| panic!("no range {p}"));
        let cond = find("[0].dynamic_page_data_list[0].unk_page_condition");
        assert_eq!((cond.ty, cond.end - cond.start), ("InlineCondition", 1 + CODE.len()));
        let sep = find("[0].enchant_data_list[1].__sep__");
        assert_eq!(body[sep.start..sep.end], 0xABCDu32.to_le_bytes());
        let tag = find("[0].sealable_gimmick_tag_list[0].type_tag");
        assert_eq!(body[tag.start..tag.end], [2]);
    }

    /// On a row that does not read, the tracked reader leaves `offset` and
    /// `path` where the read stopped.
    #[test]
    fn tracked_read_error_shows_the_field_it_stopped_at() {
        let r = ItemRow::plain().with("default_sub_item", le![5u8, 0u32]);
        let (body, _) = table(&[(1, "Bad", &r)]);
        let before: usize = r.fields.iter().take_while(|f| f.0 != "default_sub_item").map(|f| f.1.len()).sum();
        let (mut off, mut path, mut ranges) = (0, String::new(), Vec::new());
        let err = read_item_tracked(&body, &mut off, &mut path, &mut ranges).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData, "{err}");
        assert_eq!((off, path.as_str()), (8 + before + 1, "default_sub_item.value"));
        assert_eq!(ranges.last().unwrap().path, "default_sub_item.type_id");
    }

    /// A row cut anywhere is an error, never a shorter item.
    #[test]
    fn row_cut_at_any_byte_is_an_error() {
        let bytes = full_row().bytes();
        for cut in 0..bytes.len() {
            let (body, header) = table_206(&[row(5, "Cut", &bytes[..cut])], 2, 4);
            assert!(parse_iteminfo_with_header(&body, &header).is_err(), "cut at {cut}");
            assert!(read_item(&body, &mut 0).is_err(), "cut at {cut}");
        }
    }

    #[test]
    fn header_and_body_that_disagree_are_refused() {
        let plain = ItemRow::plain();
        let (body, header) = table(&[(1, "First", &plain), (2, "Second", &plain)]);
        let err = |b: &[u8], h: &[u8]| {
            let e = parse_iteminfo_with_header(b, h).unwrap_err();
            assert_eq!(e.kind(), std::io::ErrorKind::InvalidData, "{e}");
            e.to_string()
        };
        assert_eq!(parse_iteminfo_with_header(&body, &header).unwrap().len(), 2);
        assert!(err(&body, &header[..header.len() - 1]).contains("not a 2.06 iteminfo header"));
        assert!(err(&[&body[..], &[0]].concat(), &header).contains("do not tile"));

        // The body's second row carries another key than its header row.
        let mut other_key = body.clone();
        other_key[body.len() / 2] = 9;
        assert!(err(&other_key, &header).contains("key 9 in the row, 2 in the header"));

        // One byte more than the item takes, inside the row the header lists.
        let long = [plain.bytes(), vec![0]].concat();
        let (b, h) = table_206(&[row(3, "Long", long)], 2, 4);
        assert!(err(&b, &h).contains(&format!("{} of {} bytes read", b.len() - 1, b.len())));
    }

    /// A bytecode length may let this row read and still be wrong: here the
    /// code's zeros also read as the empty fields behind it. Without a header
    /// the row must then end where a readable row starts.
    #[test]
    fn condition_length_must_leave_a_readable_next_row() {
        let r = ItemRow::plain().with("dynamic_page_data_list", le![1u8, 1u32, page("p", &[1, 7, 0, 0], [0, 0])]);
        let (body, _) = table(&[(5, "Conditional", &r), (6, "Next", &ItemRow::numbered())]);
        let (end, code) = (8 + r.bytes().len(), InlineCondition(Some(&[7, 0, 0])));
        let short = read_item_probed(0, |o| ItemInfo::read_from(&body, o), |_| true).unwrap();
        assert_eq!(short.1, end - 2, "one byte of code reads a row too");

        let mut off = 0;
        let item = read_item(&body, &mut off).unwrap();
        assert_eq!((off, &item.dynamic_page_data_list.items[0].unk_page_condition), (end, &code));
        let mut off = 0;
        let item = read_item_tracked(&body, &mut off, &mut String::new(), &mut Vec::new()).unwrap();
        assert_eq!((off, &item.dynamic_page_data_list.items[0].unk_page_condition), (end, &code));
    }

    /// The fields inside lists and optionals keep their order: each leaf holds
    /// the value [`full_row`] puts in its place.
    #[test]
    fn nested_fields_read_from_their_own_positions() {
        let (body, _) = table(&[(5, "Item_Full", &full_row())]);
        let mut ranges = Vec::new();
        read_item_tracked(&body, &mut 0, &mut String::new(), &mut ranges).unwrap();
        let bytes = |p: &str| {
            let r = ranges.iter().find(|r| r.path == p).unwrap_or_else(|| panic!("no leaf {p}"));
            &body[r.start..r.end]
        };
        let check = |at: &str, leaves: &[(&str, u64)]| {
            for (name, want) in leaves {
                let mut got = [0u8; 8];
                let b = bytes(&format!("{at}.{name}"));
                got[..b.len()].copy_from_slice(b);
                assert_eq!(u64::from_le_bytes(got), *want, "{at}.{name}");
            }
        };
        let minus = |v: i64| v as u64;

        for (at, gimmick) in [("docking_child_data", 21), ("docking_child_data_list[0]", 234)] {
            check(at, &[
                ("gimmick_info_key", gimmick), ("character_key", 22), ("item_key", 23), ("docking_equip_slot_no", 28),
                ("spawn_distance_level", 29), ("is_item_equip_docking_gimmick", 31), ("send_damage_to_parent", 32),
                ("is_body_part", 33), ("docking_type", 34), ("is_summoner_team", 35), ("is_player_only", 36),
                ("is_npc_only", 37), ("is_sync_break_parent", 38), ("hit_part", 39), ("detected_by_npc", 40),
                ("is_bag_docking", 41), ("enable_collision", 42), ("unk_pre_disable_collision", 43),
                ("disable_collision_with_other_gimmick", 44), ("inherit_summoner", 45), ("unk_post_summon_tag_a", 50),
                ("unk_post_summon_tag_b", 51),
            ]);
            assert_eq!(bytes(&format!("{at}.attach_parent_socket_name")), b"Parent");
            assert_eq!(bytes(&format!("{at}.attach_child_socket_name")), b"Child");
        }
        check("inspect_data_list[0]", &[
            ("item_info", 71), ("gimmick_info", 72), ("character_info", 73), ("spawn_reason_hash", 74),
            ("speak_character_info", 75), ("inspect_target_tag", 76), ("reward_own_knowledge", 77),
            ("reward_knowledge_info", 78), ("board_key", 80), ("inspect_action_type", 81),
            ("gimmick_state_name_hash", 82), ("target_page_index", 83), ("is_left_page", 84),
            ("target_page_related_knowledge_info", 85), ("enable_read_after_reward", 86),
            ("refer_to_left_page_inspect_data", 87), ("inspect_effect_info_key", 88),
            ("inspect_complete_effect_info_key", 89),
        ]);
        check("inspect_action", &[("action_name_hash", 239), ("catch_tag_name_hash", 240)]);
        assert_eq!(bytes("inspect_action.catcher_socket_name"), b"catcher");
        for list in ["fixed_page_data_list[0]", "dynamic_page_data_list[0]"] {
            check(list, &[("left_page_related_knowledge_info", 61), ("right_page_related_knowledge_info", 62)]);
            assert_eq!(bytes(&format!("{list}.right_page_texture_path")), b"right");
        }

        for at in ["enchant_data_list[0].enchant_stat_data", "sharpness_data.stat_data"] {
            check(at, &[
                ("max_stat_list[0].stat", 1), ("max_stat_list[0].change_mb", minus(-5)), ("regen_stat_list[0].stat", 2),
                ("regen_stat_list[0].change_mb", 6), ("stat_list_static[0].stat", 3), ("stat_list_static[0].change_mb", 7),
                ("stat_list_static_level[0].stat", 4), ("stat_list_static_level[0].change_mb", 0xF8),
            ]);
        }
        for (at, first) in [("enchant_data_list[0].buy_price_list[0]", 11), ("price_list[0]", 230)] {
            check(at, &[
                ("key", first), ("price.price", first + 1), ("price.sym_no", first + 2),
                ("price.item_info_wrapper", first + 3),
            ]);
        }
        check("enchant_data_list[0]", &[("equip_buffs[0].buff", 15), ("equip_buffs[0].level", 16)]);
        check("sharpness_data", &[("max_sharpness", 244)]);

        check("occupied_equip_slot_data_list[0]", &[("equip_slot_name_key", 203)]);
        check("equip_passive_skill_list[0]", &[("skill", 211), ("level", 212)]);
        check("reserve_slot_target_data_list[0]", &[("reserve_slot_info", 222), ("condition_info", 223)]);
        check("inventory_change_data.game_event_execute_data", &[
            ("game_event_type", 6), ("player_condition", 235), ("target_condition", 236), ("event_condition", 237),
        ]);
        check("item_bundle_data_list[0]", &[("count_mb", 252), ("key", 253)]);
        check("money_type_define.unit_data_list_map[0].value", &[
            ("minimum", 90), ("icon_path", 91), ("unk_post_icon_path", 92), ("item_name.index", 93), ("item_desc.index", 94),
        ]);
        check("merged_prefab_visual_list[0]", &[
            ("prefab_names[0]", 101), ("animation_path_list[0]", 102), ("tribe_gender_list[0]", 105),
            ("unk_pre_is_craft_material", 106),
        ]);
        check("unk_pre_respawn_block", &[
            ("unk_a", 1), ("unk_flag", 0), ("unk_pre_respawn_data_list[0].unk_a", 11),
            ("unk_pre_respawn_data_list[0].unk_b", 8), ("unk_pre_respawn_data_list[0].unk_c", 10),
            ("item_group_list[0]", 256),
        ]);
        check("pattern_description_data_list[0]", &[
            ("pattern_description_info", 249), ("param_string_list[0].flag", 1), ("param_string_list[0].unk_flag_2", 2),
            ("param_string_list[0].unk_value[0]", 250), ("param_string_list[0].unk_value[1]", 251),
        ]);
        check("repair_data_list[0]", &[("resource_item_info", 258), ("repair_value", 259), ("repair_style", 2)]);
    }
}
