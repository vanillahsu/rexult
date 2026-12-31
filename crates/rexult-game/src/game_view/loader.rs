//! 啟動時載入遊戲靜態資料與初始世界狀態（`Loaded::load`）。

use super::{Loaded, MISC_BASE};
use rexult_data::flex::Flex;
use rexult_data::game::{GameDir, GameKind};
use rexult_data::map::{ShapeInfos, WorldMap};
use rexult_data::names::FrameNames;
use rexult_data::palette::Palette;
use rexult_data::render::MapRenderer;
use rexult_data::walk::Collision;
use std::sync::Arc;

impl Loaded {
    pub(super) fn load(game: &GameDir) -> Result<Self, String> {
        let e = |e: rexult_data::Error| e.to_string();
        let infos = ShapeInfos::load(game).map_err(e)?;
        let mut map = WorldMap::load(game).map_err(e)?;
        map.add_initial_state(game, &infos).map_err(e)?;
        // 只開一次 PALETTES.FLX（原本重複讀取解析了 3 次）。
        let pal_flex = Flex::open(game.file("PALETTES.FLX").map_err(e)?).map_err(e)?;
        let pal = Palette::from_flex(&pal_flex, 0).map_err(e)?;
        // 第 8 個調色盤是受傷時閃的紅色（Exult `PALETTE_RED`）；讀不到就不閃。
        let red = Palette::from_flex(&pal_flex, 8).ok();
        let palettes: Vec<Palette> = (0..13).filter_map(|i| Palette::from_flex(&pal_flex, i).ok()).collect();
        let shapes = Flex::open(game.file("SHAPES.VGA").map_err(e)?).map_err(e)?;
        let col = Arc::new(Collision::build(&map, &infos));
        let mut renderer = MapRenderer::new(&shapes, infos.clone(), pal);
        map.potion_frames = renderer.shape_frames(340).clamp(2, 255) as u8;
        if let Ok(t) = game.file("XFORM.TBL").map_err(e).and_then(|p| Flex::open(p).map_err(e)) {
            renderer.set_xforms(&t);
        }
        if let Ok(f) = game.file("SPRITES.VGA").map_err(e).and_then(|p| Flex::open(p).map_err(e)) {
            renderer.set_sprites(&f);
        }
        map.place_npcs(Some(3));
        map.keep_waiting();
        map.settle_heights(&col);
        let r = &renderer;
        map.apply_poses(&|s, f| r.has_frame(s, f));
        // 主角起始影格在 npc.dat 裡是特殊姿勢，改成面向南的站姿。
        if let Some(a) = map.npcs.first_mut() {
            a.facing = 16;
            a.stand(&|s, f| r.has_frame(s, f));
        }
        map.sync_npc_objects();
        let (weights, volumes) = game
            .file("WGTVOL.DAT")
            .ok()
            .and_then(|p| std::fs::read(p).ok())
            .map(|b| b.chunks(2).map(|c| (c[0], c.get(1).copied().unwrap_or(0))).unzip::<u8, u8, Vec<u8>, Vec<u8>>())
            .unwrap_or_default();
        let mut names = vec![String::new(); 0x400];
        // 雜項名稱的範圍和 Exult 相同：黑門到 0x600、蛇島到 0x686。
        let misc_end = if game.kind == GameKind::SerpentIsle { 0x686 } else { 0x600 };
        let mut misc_names = vec![String::new(); misc_end - MISC_BASE];
        let mut messages = vec![String::new(); MISC_BASE - 0x400];
        if let Ok(entries) = game.file("TEXT.FLX").map_err(e).and_then(|p| rexult_data::text::read_text_flx(p).map_err(e)) {
            for t in entries {
                if t.index < 0x400 {
                    names[t.index] = t.text;
                } else if t.index < MISC_BASE {
                    messages[t.index - 0x400] = t.text;
                } else if (MISC_BASE..misc_end).contains(&t.index) {
                    misc_names[t.index - MISC_BASE] = t.text;
                }
            }
        }
        let frame_names = FrameNames::for_game(game.kind);
        let monsters = Arc::new(rexult_data::monsters::read_monsters(game).unwrap_or_default());
        let base_npcs = map.npcs.len();
        let base_npcs_state = map.npcs.iter().map(|n| (n.follow, n.schedule_type)).collect();
        let base_innate = super::status::compute_innate(&map.npcs, base_npcs);
        let weapons = rexult_data::monsters::read_weapons(game).unwrap_or_default();
        let armor = rexult_data::monsters::read_armor(game).unwrap_or_default();
        let ready = rexult_data::monsters::read_ready(game).unwrap_or_default();
        let mut shots = rexult_data::monsters::read_weapon_shots(game).unwrap_or_default();
        rexult_data::monsters::mark_charged(&mut shots, &|s| infos.get(s).class);
        let looks = rexult_data::projectile::Looks::load(game).unwrap_or_default();
        let powers = rexult_data::monsters::read_powers(game).unwrap_or_default();
        let explosives = rexult_data::monsters::read_explosives(game).unwrap_or_default();
        let ammo_family = rexult_data::monsters::read_ammo_family(game).unwrap_or_default();
        let ammo_damage = rexult_data::monsters::read_ammo_damage(game).unwrap_or_default();
        let damage_types = rexult_data::monsters::read_damage_types(game).unwrap_or_default();
        let hit_flags = rexult_data::monsters::read_hit_flags(game).unwrap_or_default();
        let immunity = Arc::new(rexult_data::monsters::read_armor_immunity(game).unwrap_or_default());
        let weapon_sfx = rexult_data::monsters::read_weapon_sfx(game).unwrap_or_default();
        let weapon_usecode = rexult_data::monsters::read_weapon_usecode(game).unwrap_or_default();
        let swing_styles = rexult_data::monsters::read_swing_styles(game).unwrap_or_default();
        let equip = rexult_data::monsters::read_equip(game).unwrap_or_default();
        let spell_items = rexult_data::monsters::read_spell_items(game).unwrap_or_default();
        let shared_infos = Arc::new(infos.clone());
        let shared_weapons = Arc::new(weapons.clone());
        let shared_armor = Arc::new(armor.clone());
        let shared_weights = Arc::new(weights.clone());
        Ok(Self {
            map,
            renderer,
            red,
            palettes,
            col,
            infos,
            shared_infos,
            shared_weapons,
            shared_armor,
            shared_weights,
            weights,
            volumes,
            misc_names,
            messages,
            frame_names,
            names,
            monsters,
            weapons,
            armor,
            shots,
            looks,
            weapon_sfx,
            weapon_usecode,
            spell_items,
            swing_styles,
            ammo_family,
            ammo_damage,
            damage_types,
            hit_flags,
            immunity,
            powers,
            explosives,
            equip,
            ready,
            base_npcs,
            base_npcs_state,
            base_innate,
        })
    }
}
