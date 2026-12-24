//! Hand-built iteminfo rows for tests that run without the game. A row is a
//! list of named fields in file order, each holding its raw bytes, so a test
//! knows where every field sits without asking the parser.
//!
//! Test-only.

use crate::test_synthetic::lp;

/// A value's bytes as the static-info tables store it.
pub(crate) trait Put {
    fn put(&self, out: &mut Vec<u8>);
}

macro_rules! put_le {
    ($($t:ty),*) => {$(
        impl Put for $t {
            fn put(&self, out: &mut Vec<u8>) {
                out.extend(self.to_le_bytes());
            }
        }
    )*};
}
put_le!(u8, i8, u16, u32, u64, i64, f32);

/// `[u32 len][bytes]`.
impl Put for &str {
    fn put(&self, out: &mut Vec<u8>) {
        out.extend(lp(self));
    }
}

/// Bytes already laid out.
impl Put for Vec<u8> {
    fn put(&self, out: &mut Vec<u8>) {
        out.extend(self);
    }
}

/// The little-endian bytes of the listed values, back to back.
macro_rules! le {
    ($($v:expr),* $(,)?) => {{
        let mut out: Vec<u8> = Vec::new();
        $($crate::item_info::test_rows::Put::put(&$v, &mut out);)*
        out
    }};
}
pub(crate) use le;

/// The fixed block that follows `[key][row index]`: field name and width.
const FIXED: &[(&str, usize)] = &[
    ("is_blocked", 1),
    ("max_endurance", 2),
    ("max_stack_count", 8),
    ("apply_drop_stat_type", 1),
    ("item_importance_kind", 1),
    ("is_dyeable", 1),
    ("is_editable_grime", 1),
    ("discardable", 1),
    ("unk_post_discardable", 1),
    ("is_packed_in_vehicle", 1),
    ("is_housing_only", 1),
    ("is_destroy_when_broken", 1),
    ("hide_from_inventory_on_pop_item", 1),
    ("is_blocked_store_sell", 1),
    ("enable_equip_in_clone_actor", 1),
    ("is_save_game_data_at_use_item", 1),
    ("is_preserved_on_extract", 1),
    ("is_has_item_use_data_inventory_buff", 1),
    ("is_preorder_item", 1),
    ("is_wild", 1),
    ("is_tower_shield_item", 1),
    ("is_shield_item", 1),
    ("is_logout_at_use_item", 1),
    ("enable_alert_system_to_ui", 1),
    ("unk_pre_packed_item_flag", 1),
    ("is_editor_usable", 1),
    ("use_map_icon_alert", 1),
    ("is_equip_quick_slot_visible", 1),
    ("use_immediately", 1),
    ("apply_max_stack_cap", 1),
    ("can_disassemble", 1),
    ("is_register_trade_market", 1),
    ("use_drop_set_target", 1),
    ("delete_by_gimmick_unlock", 1),
    ("is_all_gimmick_sealable", 1),
    ("item_type", 1),
    ("knowledge_obtain_type", 1),
    ("item_tier", 1),
    ("usable_alert_type", 1),
    ("item_charge_type", 1),
    ("unk_post_apply_drop_stat_type", 1),
    ("look_detail_mission_info", 4),
    ("look_detail_game_advice_info_wrapper", 4),
    ("convert_item_info_by_drop_npc", 4),
    ("unpacked_item_info", 4),
    ("unk_pre_respawn_a", 4),
    ("broken_item_prefix_string", 4),
    ("equip_type_info", 4),
    ("material_key", 4),
    ("map_icon_path", 4),
    ("packed_item_info", 4),
    ("gimmick_info", 4),
    ("destroy_effec_info", 4),
    ("equipable_level", 4),
    ("minimum_extract_enchant_level", 2),
    ("category_info", 2),
    ("gimmick_unlock_message_local_string_info", 4),
    ("knowledge_info", 4),
    ("max_drop_result_sub_item_count", 4),
    ("equipable_hash", 4),
];

/// The rest of the fixed block, behind the one-byte-or-five `default_sub_item`.
const FIXED_AFTER_SUB_ITEM: &[(&str, usize)] = &[
    ("discard_offset_y", 4),
    ("extract_multi_change_info", 4),
    ("material_match_info", 4),
    ("shared_cool_time_group_name_hash", 4),
    ("unk_pre_max_endurance_a", 4),
    ("max_charged_useable_count", 4),
    ("unk_post_max_charged_a", 4),
    ("unk_post_max_charged_b", 4),
];

/// The variable part, each field with the bytes of its empty form.
fn variable_part() -> Vec<(&'static str, Vec<u8>)> {
    let absent = || vec![0u8];
    let empty = || vec![0u8; 4];
    vec![
        ("item_name", absent()),
        ("item_desc", absent()),
        ("item_desc2", absent()),
        ("item_memo", empty()),
        ("filter_type", empty()),
        ("charged_sound_name", empty()),
        ("charged_sound_param", empty()),
        ("unk_texture_path", empty()),
        ("emoji_texture_id", empty()),
        ("occupied_equip_slot_data_list", absent()),
        ("item_tag_list", absent()),
        ("item_use_info_list", absent()),
        ("item_icon_list", empty()),
        ("equip_passive_skill_list", absent()),
        ("gimmick_tag_list", absent()),
        ("sealable_item_info_list", absent()),
        ("sealable_character_info_list", absent()),
        ("sealable_gimmick_info_list", absent()),
        ("sealable_gimmick_tag_list", absent()),
        ("sealable_tribe_info_list", absent()),
        ("sealable_money_info_list", absent()),
        ("transmutation_material_gimmick_list", absent()),
        ("transmutation_material_item_list", absent()),
        ("transmutation_material_item_group_list", absent()),
        ("multi_change_info_list", absent()),
        ("reserve_slot_target_data_list", absent()),
        ("drop_default_data", absent()),
        // Present with no elements, the way the game writes an empty one.
        ("enchant_data_list", le![1u8, 0u32]),
        // Only on rows with an equip type or item type 74.
        ("unk_pre_gimmick_visual", Vec::new()),
        ("price_list", empty()),
        ("docking_child_data", absent()),
        ("docking_child_data_list", absent()),
        ("inventory_change_data", absent()),
        ("fixed_page_data_list", absent()),
        ("dynamic_page_data_list", absent()),
        ("inspect_data_list", absent()),
        ("inspect_action", absent()),
        ("unk_pre_cooltime_flag", vec![1]),
        ("cooltime", vec![0; 8]),
        ("unk_post_cooltime_a", vec![0; 8]),
        ("unk_post_cooltime_b", vec![0; 8]),
        ("sharpness_data", absent()),
        ("hackable_character_group_info_list", absent()),
        ("item_group_info_list", empty()),
        ("pattern_description_data_list", absent()),
        ("item_bundle_data_list", absent()),
        ("money_type_define", absent()),
        ("unk_pre_respawn_block", absent()),
        ("respawn_time_seconds", vec![0; 8]),
        ("repair_data_list", absent()),
        ("merged_prefab_visual_list", empty()),
        // Slot 0 in use, the other eleven unused.
        ("inventory_info_list", [vec![2, 0], [0xFF, 0].repeat(11)].concat()),
    ]
}

/// An iteminfo row without its `[key][row index]` head.
#[derive(Clone)]
pub(crate) struct ItemRow {
    pub fields: Vec<(&'static str, Vec<u8>)>,
}

impl ItemRow {
    /// An ordinary item: zeros, every list and optional empty, and the values
    /// most rows carry (`item_importance_kind` 2, a payload-free sub item).
    pub fn plain() -> Self {
        let zeros = |f: &[(&'static str, usize)]| f.iter().map(|&(n, w)| (n, vec![0u8; w])).collect::<Vec<_>>();
        let mut fields = zeros(FIXED);
        fields.push(("default_sub_item", vec![18]));
        fields.extend(zeros(FIXED_AFTER_SUB_ITEM));
        fields.extend(variable_part());
        ItemRow { fields }.with("item_importance_kind", le![2u8])
    }

    /// Replace the bytes of field `name`.
    pub fn with(mut self, name: &str, bytes: Vec<u8>) -> Self {
        let f = self.fields.iter_mut().find(|f| f.0 == name).unwrap_or_else(|| panic!("no field {name}"));
        f.1 = bytes;
        self
    }

    /// A row whose fixed integer fields all hold [`numbered`] values, so a
    /// field read from another field's place shows.
    pub fn numbered() -> Self {
        let mut row = Self::plain();
        for &(name, width) in FIXED.iter().chain(FIXED_AFTER_SUB_ITEM) {
            row = row.with(name, numbered(name).to_le_bytes()[..width].to_vec());
        }
        // The row has an equip type, so this field is present.
        row.with("unk_pre_gimmick_visual", le![0u32])
    }

    pub fn bytes(&self) -> Vec<u8> {
        self.fields.iter().flat_map(|f| f.1.clone()).collect()
    }
}

/// The value [`ItemRow::numbered`] gives a fixed field: unlike every other
/// field's, and within the field's width.
pub(crate) fn numbered(name: &str) -> u64 {
    let mut all = FIXED.iter().chain(FIXED_AFTER_SUB_ITEM);
    let i = all.clone().position(|f| f.0 == name).unwrap_or_else(|| panic!("no fixed field {name}")) as u64;
    if all.nth(i as usize).unwrap().1 == 1 { 100 + i } else { 1000 + i }
}
