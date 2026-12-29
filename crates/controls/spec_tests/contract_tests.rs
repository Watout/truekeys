//! `specs/controls_custom.md` 黑盒契约测试套件。
//!
//! 覆盖规则编号：
//! - `RLD-01` .. `RLD-04`：持枪按 R 全程抑制附加近战打车
//! - `WHL-01` .. `WHL-04`：Tab 点按捡枪与长按开启武器轮盘
//! - `PKP-01`：INPUT_PICKUP 提示识别与短按 TOGGLE_HOLSTER 抑制
//! - `GRT-01`：F24 占用时第 5 章格栅切割备用键自动回退
//! - `WPN-01` .. `WPN-02`：小刀随身口袋放行与近战槽位排序优先小刀
//! - `INI-01` .. `INI-06`：用户预设与仓库默认配置一致性契约
//! - `MAP-01`：世界地图大地图最大缩放判定与滚轮重进室内视图门控

use crate::config::{key_code, Config, Pad, Target, WeaponOp, What};
use crate::grate;
use crate::interaction::{filter_short_pickup_holster, pickup_hint_token, Hints, Presses};
use crate::tap_hold::{uses_short_or_hold, TapHold};
use crate::weapons::{classify, is_pocket_selectable, Item, Slots, DUAL_USE_KNIFE};
use crate::worldmap::{
    at_max_world_zoom, should_enter_interior_after_zoom, should_enter_interior_before_zoom,
};

const ACTIONS_TSV: &str = include_str!("../../../data/actions.tsv");

fn action_hashes() -> Vec<u32> {
    ACTIONS_TSV
        .lines()
        .filter_map(|line| {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                return None;
            }
            let mut cols = trimmed.split('\t');
            let _idx = cols.next()?;
            let hex = cols.next()?.trim();
            let raw = hex
                .strip_prefix("0x")
                .or_else(|| hex.strip_prefix("0X"))
                .unwrap_or(hex);
            u32::from_str_radix(raw, 16).ok()
        })
        .collect()
}

fn parse_clean(ini: &str) -> Config {
    let (cfg, notes) = Config::parse(ini);
    assert!(
        notes.is_empty(),
        "预期 INI 配置零告警解析，实际告警: {notes:?}"
    );
    cfg
}

fn vk(name: &str) -> u16 {
    key_code(name).unwrap_or_else(|| panic!("未知按键名称: {name}"))
}

fn standard_rld_ini(hold_ms: u64) -> String {
    format!(
        r#"
[options]
tap_ms = 120
hold_ms = {hold_ms}

[native]
R = RELOAD MELEE_FIRE MELEE_FIRE_HOLD_ON MELEE_GRAPPLE MELEE_GRAPPLE_HOLD_ON MELEE_GRAPPLE_AUTO_GRAB CONTEXT_X ID_2AB
F23 = MELEE_ATTACK MELEE_ATTACK_HOLD_ON MELEE_ATTACK_LIGHT MELEE_ATTACK_HEAVY MELEE_ATTACK_COMBO MELEE_GRAPPLE_ATTACK MELEE_GRAPPLE_ATTACK_HOLD_ON MELEE_GRAPPLE_ATTACK_LIGHT MELEE_GRAPPLE_ATTACK_HEAVY

[foot]
R = key:F23

[aim : -]
V = key:F19
"#
    )
}

fn user_preset_ini(hold_ms: u64) -> String {
    format!(
        r#"
[options]
aim_key = Mouse2
tap_ms = 120
hold_ms = {hold_ms}

[native]
R = RELOAD MELEE_FIRE MELEE_FIRE_HOLD_ON MELEE_GRAPPLE MELEE_GRAPPLE_HOLD_ON MELEE_GRAPPLE_AUTO_GRAB CONTEXT_X ID_2AB
F23 = MELEE_ATTACK MELEE_ATTACK_HOLD_ON MELEE_ATTACK_LIGHT MELEE_ATTACK_HEAVY MELEE_ATTACK_COMBO MELEE_GRAPPLE_ATTACK MELEE_GRAPPLE_ATTACK_HOLD_ON MELEE_GRAPPLE_ATTACK_LIGHT MELEE_GRAPPLE_ATTACK_HEAVY
F24 = OPEN_WHEEL_MENU ID_34B
F24 = HUD_QUICK_SELECT_AUDIO_VOLUME_DECREASE
F21 = PICKUP
F22 = CONTEXT CONTEXT_Y LOOT TALK INTERACT_LOCKON_Y DYNAMIC_SCENARIO
F13 = FRONTEND_LB GAME_MENU_TAB_LEFT
F13 = GAME_MENU_TAB_LEFT_ALT
X = TOGGLE_HOLSTER
X = VEH_DUCK
Tab = PREV_CAMERA OPEN_VEHICLE_TRUNK_MENU EMOTE_GROUP_LINK PARACHUTE_TOGGLE_HOLSTER QUICK_EQUIP_ITEM SCRIPT_LB DANCE_MOVE_D
Tab = MINIGAME_PUZZLE_LB MINIGAME_ARCADE_BEAT_EM_UP_PICKUP MINIGAME_ARCADE_BEAT_EM_UP_DROP MINIGAME_ARCADE_HUNTER_WEAPON_PREV MINIGAME_ARCADE_TWINSHOOTER_WEAPON_NEXT INTERACT_LOCKON_STUDY_BINOCULARS_ALT POI_CYCLE_PREV
Tab = VEH_TOGGLE_HOLSTER

[common]
E = key:F22

[foot]
E = key:F22
R = key:F23
Tab = short:key:F21 hold:key:F24 hold:key:F13

[wheel : -]
Q = tap:HUD_QUICK_SELECT_PREV_ITEM
E = tap:HUD_QUICK_SELECT_NEXT_ITEM
"#
    )
}

// ============================================================================
// 2.1 RLD-01 .. RLD-04: 持枪按 R 全程抑制附加近战打车
// ============================================================================

/// RLD-01: 持枪换弹在物理按住的整个生命周期（0ms、hold_ms-1、hold_ms、hold_ms+5000ms）
/// 全程抑制附加近战别名 F23，松开绝不补发近战 tap，松开后恢复原始目标切片。
#[test]
fn test_rld_01_armed_reload_suppresses_melee_alias_across_entire_hold_lifecycle() {
    let cfg = parse_clean(&standard_rld_ini(220));
    let hints = Hints::new();
    hints.configure(&cfg, &action_hashes());
    let mut presses = Presses::default();

    let r = vk("R");
    let f23 = vk("F23");
    let chain = cfg.chain("foot", false);

    // 初始未按下时，Presses::lookup 返回原始目标 [What::Key(F23)]
    let orig = presses
        .lookup(&cfg, &chain, r)
        .expect("foot 层 R 应存在绑定");
    assert_eq!(orig.len(), 1);
    assert!(matches!(orig[0].what, What::Key(code) if code == f23));

    let t0 = 1_000;
    assert!(
        presses.armed_reload(&cfg, &chain, r, t0),
        "满足独占 RELOAD + 纯近战别名时 armed_reload 必须返回 true"
    );

    // 覆盖所有关键时间阈值边界，并在每个时间点多次调用 update_reloads（含 active=true/false 组合）
    for &dt in &[0_u64, 1, cfg.hold_ms - 1, cfg.hold_ms, cfg.hold_ms + 1, cfg.hold_ms + 5_000] {
        let t = t0 + dt;
        assert_eq!(
            presses.lookup(&cfg, &chain, r).map(|s| s.len()),
            Some(0),
            "按下后经过 {dt}ms 时 Presses::lookup 必须返回 Some(&[])"
        );

        presses.update_reloads(true, &hints, t);
        assert_eq!(
            presses.lookup(&cfg, &chain, r).map(|s| s.len()),
            Some(0),
            "经过 {dt}ms 调用 update_reloads(true) 后仍必须保持抑制 Some(&[])"
        );

        presses.update_reloads(false, &hints, t);
        assert_eq!(
            presses.lookup(&cfg, &chain, r).map(|s| s.len()),
            Some(0),
            "经过 {dt}ms 调用 update_reloads(false) 后仍必须保持抑制 Some(&[])"
        );

        // 按住期间帧结算不得提前释放或补发 tap
        assert_eq!(
            presses.finish_frame(&cfg, Some(&chain), &hints, &[r], t),
            None,
            "按住 R 期间 finish_frame 必须返回 None"
        );
    }

    // 超过 hold_ms + 5000ms 松开按键：绝不补发 F23 tap，且松开后恢复原始目标切片
    let release_t = t0 + cfg.hold_ms + 5_050;
    assert_eq!(
        presses.finish_frame(&cfg, Some(&chain), &hints, &[], release_t),
        None,
        "松开持枪换弹键 R 时 finish_frame 必须返回 None（绝不补发近战 tap）"
    );

    let restored = presses
        .lookup(&cfg, &chain, r)
        .expect("松开 R 后 Presses::lookup 必须恢复原始目标切片");
    assert_eq!(restored.len(), 1);
    assert!(matches!(restored[0].what, What::Key(code) if code == f23));
}

/// RLD-01: 短按 (< hold_ms) 松开同样不补发近战 tap，且在 hold_ms == 0 边界下亦必须生效并返回 true。
#[test]
fn test_rld_01_armed_reload_short_release_and_zero_hold_ms_boundary() {
    // 1) 常规 hold_ms = 220 下，< hold_ms 短按松开不补发 tap
    {
        let cfg = parse_clean(&standard_rld_ini(220));
        let hints = Hints::new();
        hints.configure(&cfg, &action_hashes());
        let mut presses = Presses::default();
        let r = vk("R");
        let chain = cfg.chain("foot", false);

        assert!(presses.armed_reload(&cfg, &chain, r, 500));
        assert_eq!(presses.lookup(&cfg, &chain, r).map(|s| s.len()), Some(0));
        assert_eq!(
            presses.finish_frame(&cfg, Some(&chain), &hints, &[r], 500 + cfg.hold_ms - 1),
            None
        );
        // 在 < hold_ms 内松开
        assert_eq!(
            presses.finish_frame(&cfg, Some(&chain), &hints, &[], 500 + 50),
            None,
            "持枪换弹短按 (< hold_ms) 松开时 finish_frame 必须返回 None"
        );
        assert_eq!(presses.lookup(&cfg, &chain, r).map(|s| s.len()), Some(1));
    }

    // 2) hold_ms == 0 边界：armed_reload 仍必须返回 true 并全程抑制近战别名
    {
        let cfg = parse_clean(&standard_rld_ini(0));
        assert_eq!(cfg.hold_ms, 0);
        let hints = Hints::new();
        hints.configure(&cfg, &action_hashes());
        let mut presses = Presses::default();
        let r = vk("R");
        let f23 = vk("F23");
        let chain = cfg.chain("foot", false);

        assert!(
            presses.armed_reload(&cfg, &chain, r, 2_000),
            "即使 cfg.hold_ms == 0，armed_reload 也必须生效并返回 true"
        );
        for &dt in &[0_u64, 1, 220, 5_000] {
            presses.update_reloads(true, &hints, 2_000 + dt);
            presses.update_reloads(false, &hints, 2_000 + dt);
            assert_eq!(
                presses.lookup(&cfg, &chain, r).map(|s| s.len()),
                Some(0),
                "hold_ms == 0 下经过 {dt}ms 仍必须抑制近战别名"
            );
            assert_eq!(
                presses.finish_frame(&cfg, Some(&chain), &hints, &[r], 2_000 + dt),
                None
            );
        }
        assert_eq!(
            presses.finish_frame(&cfg, Some(&chain), &hints, &[], 7_100),
            None
        );
        let restored = presses.lookup(&cfg, &chain, r).unwrap();
        assert_eq!(restored.len(), 1);
        assert!(matches!(restored[0].what, What::Key(code) if code == f23));
    }
}

/// RLD-02: 跨状态携键返回步行态 carry_reload 全程抑制近战别名，松开后再次按下 armed_reload 继续全程抑制。
#[test]
fn test_rld_02_carry_reload_across_state_return_and_subsequent_repress() {
    let cfg = parse_clean(&standard_rld_ini(220));
    let hints = Hints::new();
    hints.configure(&cfg, &action_hashes());
    let mut presses = Presses::default();

    let r = vk("R");
    let f23 = vk("F23");
    let chain = cfg.chain("foot", false);

    // 跨状态（如从瞄准/载具返回 foot）携键进入步行态
    presses.carry_reload(&cfg, &chain, r);

    let t0 = 3_000;
    for &dt in &[0_u64, cfg.hold_ms - 1, cfg.hold_ms, cfg.hold_ms + 5_000] {
        let t = t0 + dt;
        presses.update_reloads(true, &hints, t);
        presses.update_reloads(false, &hints, t);
        assert_eq!(
            presses.lookup(&cfg, &chain, r).map(|s| s.len()),
            Some(0),
            "carry_reload 按住期间经过 {dt}ms 必须始终返回 Some(&[])"
        );
        assert_eq!(
            presses.finish_frame(&cfg, Some(&chain), &hints, &[r], t),
            None,
            "carry_reload 按住期间 finish_frame 必须返回 None"
        );
    }

    // 松开携入的 R 键
    let t_release = t0 + cfg.hold_ms + 5_100;
    assert_eq!(
        presses.finish_frame(&cfg, Some(&chain), &hints, &[], t_release),
        None,
        "carry_reload 松开当帧 finish_frame 必须返回 None"
    );
    let restored = presses.lookup(&cfg, &chain, r).unwrap();
    assert_eq!(restored.len(), 1);
    assert!(matches!(restored[0].what, What::Key(code) if code == f23));

    // 松开后再次按下并调用 armed_reload，按 RLD-01 继续全程抑制 F23
    let t_repress = t_release + 100;
    assert!(presses.armed_reload(&cfg, &chain, r, t_repress));
    for &dt in &[0_u64, cfg.hold_ms - 1, cfg.hold_ms, cfg.hold_ms + 5_000] {
        let t = t_repress + dt;
        presses.update_reloads(false, &hints, t);
        assert_eq!(presses.lookup(&cfg, &chain, r).map(|s| s.len()), Some(0));
        assert_eq!(
            presses.finish_frame(&cfg, Some(&chain), &hints, &[r], t),
            None
        );
    }
    assert_eq!(
        presses.finish_frame(
            &cfg,
            Some(&chain),
            &hints,
            &[],
            t_repress + cfg.hold_ms + 5_100
        ),
        None
    );
}

/// RLD-03: 面对新鲜长按型 HUD 提示（ID_2AB 与带 hold ring 的 INPUT_CONTEXT_X）时：
/// - armed_firearm == false（及等价的 press_with_swing）：短按 (< hold_ms) 松开补发 Some(F23)，长按 (>= hold_ms) 松开返回 None；
/// - armed_firearm == true：awaiting_release_for(R) 为 false，无论短按 (< hold_ms) 还是长按 (>= hold_ms) 松开，finish_frame 均返回 None。
#[test]
fn test_rld_03_press_with_swing_armed_vs_unarmed_on_hold_hud_prompts() {
    let cfg = parse_clean(&standard_rld_ini(220));
    let hashes = action_hashes();
    let r = vk("R");
    let f23 = vk("F23");
    let chain = cfg.chain("foot", false);

    // 分别覆盖两种长按 HUD 提示来源：1) observe_icons("INPUT_CONTEXT_X", ..., true)  2) observe("~INPUTHC_0xa9f2f468~", ...) (ID_2AB)
    for use_id_2ab in [false, true] {
        let observe_hold_prompt = |hints: &mut Hints, at: u64| {
            if use_id_2ab {
                hints.observe("~INPUTHC_0xa9f2f468~", at);
            } else {
                hints.observe_icons("INPUT_CONTEXT_X", at, true);
            }
        };

        // 1a) 徒手 (armed_firearm == false) 短按 (< hold_ms) 松开 -> 补发 Some(F23)
        {
            let mut hints = Hints::new();
            hints.configure(&cfg, &hashes);
            observe_hold_prompt(&mut hints, 990);
            let mut presses = Presses::default();

            let label = presses.press_with_swing_armed(&cfg, &chain, &hints, r, 1_000, None, false);
            assert!(label.is_some(), "存在长按提示时按下应返回 Some(label)");
            assert!(
                presses.awaiting_release_for(r),
                "徒手按下长按提示键时 awaiting_release_for(R) 应为 true"
            );
            assert_eq!(
                presses.lookup(&cfg, &chain, r).map(|s| s.len()),
                Some(0),
                "徒手按住长按提示期间应抑制近战别名"
            );
            assert_eq!(
                presses.finish_frame(&cfg, Some(&chain), &hints, &[r], 1_000 + cfg.hold_ms - 1),
                None
            );
            assert_eq!(
                presses.finish_frame(&cfg, Some(&chain), &hints, &[], 1_000 + cfg.hold_ms - 1),
                Some(f23),
                "徒手在 < hold_ms 松开时必须补发一次近战短击 Some(F23)"
            );
        }

        // 1b) 既有 press_with_swing 等价于 armed_firearm = false：短按补发 Some(F23)，>= hold_ms 松开返回 None
        {
            let mut hints = Hints::new();
            hints.configure(&cfg, &hashes);
            observe_hold_prompt(&mut hints, 1_990);
            let mut presses = Presses::default();

            let label = presses.press_with_swing(&cfg, &chain, &hints, r, 2_000, None);
            assert!(label.is_some());
            assert_eq!(
                presses.finish_frame(&cfg, Some(&chain), &hints, &[], 2_000 + 80),
                Some(f23),
                "press_with_swing 短按松开应等价于 armed_firearm = false 补发 Some(F23)"
            );

            // 长按 >= hold_ms 松开返回 None
            observe_hold_prompt(&mut hints, 2_990);
            let label_long =
                presses.press_with_swing_armed(&cfg, &chain, &hints, r, 3_000, None, false);
            assert!(label_long.is_some());
            assert_eq!(
                presses.finish_frame(&cfg, Some(&chain), &hints, &[r], 3_000 + cfg.hold_ms),
                None
            );
            assert_eq!(
                presses.finish_frame(&cfg, Some(&chain), &hints, &[], 3_000 + cfg.hold_ms),
                None,
                "徒手 >= hold_ms 松开时 finish_frame 必须返回 None"
            );
        }

        // 2a) 持枪械 (armed_firearm == true) 短按 (0ms 与 hold_ms - 1) 松开 -> 绝不补发 F23 踹车
        for &short_dt in &[0_u64, 50, cfg.hold_ms - 1] {
            let mut hints = Hints::new();
            hints.configure(&cfg, &hashes);
            observe_hold_prompt(&mut hints, 4_990);
            let mut presses = Presses::default();

            let label =
                presses.press_with_swing_armed(&cfg, &chain, &hints, r, 5_000, None, true);
            assert!(
                label.is_some(),
                "持枪面对长按提示按下同样必须返回 Some(label)"
            );
            assert!(
                !presses.awaiting_release_for(r),
                "持枪面对长按提示按下时 awaiting_release_for(R) 必须为 false"
            );
            assert_eq!(
                presses.lookup(&cfg, &chain, r).map(|s| s.len()),
                Some(0),
                "持枪按住长按提示期间必须抑制近战别名"
            );
            assert_eq!(
                presses.finish_frame(&cfg, Some(&chain), &hints, &[], 5_000 + short_dt),
                None,
                "持枪面对长按提示在 {short_dt}ms (< hold_ms) 短按松开时 finish_frame 必须返回 None"
            );
            assert_eq!(
                presses.lookup(&cfg, &chain, r).map(|s| s.len()),
                Some(1),
                "松开后应恢复原始目标切片"
            );
        }

        // 2b) 持枪械 (armed_firearm == true) 长按 (hold_ms 与 hold_ms + 5000ms) 松开 -> 同样返回 None
        for &long_dt in &[cfg.hold_ms, cfg.hold_ms + 5_000] {
            let mut hints = Hints::new();
            hints.configure(&cfg, &hashes);
            observe_hold_prompt(&mut hints, 9_990);
            let mut presses = Presses::default();

            let label =
                presses.press_with_swing_armed(&cfg, &chain, &hints, r, 10_000, None, true);
            assert!(label.is_some());
            assert!(!presses.awaiting_release_for(r));
            assert_eq!(
                presses.lookup(&cfg, &chain, r).map(|s| s.len()),
                Some(0)
            );
            assert_eq!(
                presses.finish_frame(&cfg, Some(&chain), &hints, &[r], 10_000 + long_dt),
                None
            );
            assert_eq!(
                presses.finish_frame(&cfg, Some(&chain), &hints, &[], 10_000 + long_dt),
                None,
                "持枪面对长按提示在 {long_dt}ms (>= hold_ms) 松开时 finish_frame 必须返回 None"
            );
        }
    }
}

/// RLD-04: 自定义绑定与非独占换弹键不受干扰，armed_reload 返回 false 且 Presses::lookup 原样透传 cfg.lookup。
#[test]
fn test_rld_04_custom_bindings_and_non_exclusive_reload_remain_untouched() {
    let r = vk("R");

    // 情况 1..4: 含 tap: / short: / hold: / toggle: 修饰符
    for modifier in ["tap:key:F23", "short:key:F23", "hold:key:F23", "toggle:key:F23"] {
        let ini = format!(
            r#"
[native]
R = RELOAD
F23 = MELEE_ATTACK MELEE_GRAPPLE_ATTACK
[foot]
R = {modifier}
"#
        );
        let cfg = parse_clean(&ini);
        let chain = cfg.chain("foot", false);
        let mut presses = Presses::default();
        assert!(
            !presses.armed_reload(&cfg, &chain, r, 1_000),
            "带修饰符 `{modifier}` 时 armed_reload 必须返回 false"
        );
        assert_eq!(
            presses.lookup(&cfg, &chain, r).map(|s| s.len()),
            cfg.lookup(&chain, r).map(|s| s.len())
        );
    }

    // 情况 5: 含多个目标
    {
        let cfg = parse_clean(
            r#"
[native]
R = RELOAD
F23 = MELEE_ATTACK
F22 = CONTEXT
[foot]
R = key:F23 key:F22
"#,
        );
        let chain = cfg.chain("foot", false);
        let mut presses = Presses::default();
        assert!(!presses.armed_reload(&cfg, &chain, r, 1_000));
        assert_eq!(presses.lookup(&cfg, &chain, r).map(|s| s.len()), Some(2));
    }

    // 情况 6: 别名包含非近战动作（不以 MELEE_ATTACK 或 MELEE_GRAPPLE_ATTACK 开头，例如 MELEE_BLOCK 或 JUMP）
    for bad_native in ["MELEE_ATTACK JUMP", "MELEE_BLOCK", "PICKUP"] {
        let ini = format!(
            r#"
[native]
R = RELOAD
F23 = {bad_native}
[foot]
R = key:F23
"#
        );
        let cfg = parse_clean(&ini);
        let chain = cfg.chain("foot", false);
        let mut presses = Presses::default();
        assert!(
            !presses.armed_reload(&cfg, &chain, r, 1_000),
            "别名包含非近战动作 `{bad_native}` 时 armed_reload 必须返回 false"
        );
        assert_eq!(presses.lookup(&cfg, &chain, r).map(|s| s.len()), Some(1));
    }

    // 情况 7: 目标直接为 Action 而非 What::Key(alias)，或 alias == code 自引用
    for target_expr in ["JUMP", "key:R"] {
        let ini = format!(
            r#"
[native]
R = RELOAD
F23 = MELEE_ATTACK
[foot]
R = {target_expr}
"#
        );
        let cfg = parse_clean(&ini);
        let chain = cfg.chain("foot", false);
        let mut presses = Presses::default();
        assert!(
            !presses.armed_reload(&cfg, &chain, r, 1_000),
            "目标为 `{target_expr}` 时 armed_reload 必须返回 false"
        );
        assert_eq!(presses.lookup(&cfg, &chain, r).map(|s| s.len()), Some(1));
    }

    // 情况 8: 在 [aim] 等更高层被覆盖
    {
        let cfg = parse_clean(
            r#"
[native]
R = RELOAD
F23 = MELEE_ATTACK
F16 = SWITCH_SHOULDER
[foot]
R = key:F23
[aim : -]
R = key:F16
"#,
        );
        let aim_chain = cfg.chain("foot", true);
        let mut presses = Presses::default();
        assert!(
            !presses.armed_reload(&cfg, &aim_chain, r, 1_000),
            "在 [aim] 更高层覆盖 R 时 armed_reload 必须返回 false"
        );
        let targets = presses.lookup(&cfg, &aim_chain, r).unwrap();
        assert_eq!(targets.len(), 1);
        assert!(matches!(targets[0].what, What::Key(code) if code == vk("F16")));
    }

    // 情况 9: RELOAD 未绑定到 code，或 RELOAD 同时绑定到了多个按键（非唯一绑定）
    for native_section in [
        "T = RELOAD\nF23 = MELEE_ATTACK",
        "R = RELOAD\nT = RELOAD\nF23 = MELEE_ATTACK",
    ] {
        let (cfg, _notes) = Config::parse(&format!(
            "[native]\n{native_section}\n[foot]\nR = key:F23\n"
        ));
        let chain = cfg.chain("foot", false);
        let mut presses = Presses::default();
        assert!(
            !presses.armed_reload(&cfg, &chain, r, 1_000),
            "RELOAD 未唯一绑定到 R (`{native_section}`) 时 armed_reload 必须返回 false"
        );
        assert_eq!(presses.lookup(&cfg, &chain, r).map(|s| s.len()), Some(1));
    }
}

// ============================================================================
// 2.2 WHL-01 .. WHL-03: Tab 点按捡枪与长按开启武器轮盘
// ============================================================================

/// WHL-01: target_opens_wheel 支持手柄 LB、正值 OPEN_WHEEL_MENU 动作与绑定了 OPEN_WHEEL_MENU 的虚拟键；
/// holds_wheel 严格仅对无 tap/short/hold/toggle 修饰符的直通目标返回 true。
#[test]
fn test_whl_01_target_opens_wheel_and_holds_wheel_distinguishes_passthrough_vs_modifiers() {
    let cfg = parse_clean(
        r#"
[native]
F24 = OPEN_WHEEL_MENU ID_34B
F21 = PICKUP
F13 = FRONTEND_LB GAME_MENU_TAB_LEFT

[foot]
Tab = short:key:F21 hold:key:F24 hold:key:F13
1 = key:F24
2 = pad:LB
3 = OPEN_WHEEL_MENU
4 = OPEN_WHEEL_MENU*0
5 = OPEN_WHEEL_MENU*-1
6 = tap:key:F24
7 = short:key:F24
8 = hold:pad:LB
9 = toggle:OPEN_WHEEL_MENU
"#,
    );

    let f24 = vk("F24");
    let f21 = vk("F21");

    // 1) target_opens_wheel 三种正向条件与反向边界
    assert!(
        cfg.target_opens_wheel(&What::Pad(Pad::Button(0x2))),
        "Pad::Button(0x2) (LB) 必须识别为开启轮盘目标"
    );
    assert!(
        !cfg.target_opens_wheel(&What::Pad(Pad::Button(0x1))),
        "非 LB 的手柄按键不得识别为轮盘目标"
    );

    assert!(
        cfg.target_opens_wheel(&What::Action("OPEN_WHEEL_MENU".to_string(), None, 1.0)),
        "OPEN_WHEEL_MENU 且 v > 0.0 必须返回 true"
    );
    assert!(
        !cfg.target_opens_wheel(&What::Action("OPEN_WHEEL_MENU".to_string(), None, 0.0)),
        "OPEN_WHEEL_MENU 且 v == 0.0 必须返回 false"
    );
    assert!(
        !cfg.target_opens_wheel(&What::Action("OPEN_WHEEL_MENU".to_string(), None, -1.0)),
        "OPEN_WHEEL_MENU 且 v < 0.0 必须返回 false"
    );
    assert!(
        !cfg.target_opens_wheel(&What::Action("PICKUP".to_string(), None, 1.0)),
        "其他 Action 必须返回 false"
    );

    assert!(
        cfg.target_opens_wheel(&What::Key(f24)),
        "[native] 绑定了 OPEN_WHEEL_MENU 的虚拟键 F24 必须返回 true"
    );
    assert!(
        !cfg.target_opens_wheel(&What::Key(f21)),
        "未绑定 OPEN_WHEEL_MENU 的虚拟键 F21 必须返回 false"
    );

    // 2) holds_wheel 修饰符与直通判定
    let chain = cfg.chain("foot", false);

    let tab_targets = cfg.lookup(&chain, vk("Tab")).unwrap();
    assert!(
        !cfg.holds_wheel(tab_targets),
        "Tab = short:key:F21 hold:key:F24 hold:key:F13 的 holds_wheel 必须返回 false"
    );

    for passthrough_key in ["1", "2", "3"] {
        let targets = cfg.lookup(&chain, vk(passthrough_key)).unwrap();
        assert!(
            cfg.holds_wheel(targets),
            "直通轮盘绑定 `{passthrough_key}` 的 holds_wheel 必须返回 true"
        );
    }

    for non_holding_key in ["4", "5", "6", "7", "8", "9"] {
        let targets = cfg.lookup(&chain, vk(non_holding_key)).unwrap();
        assert!(
            !cfg.holds_wheel(targets),
            "带修饰符或非正值动作 `{non_holding_key}` 的 holds_wheel 必须返回 false"
        );
    }
}

/// WHL-02 (1 & 2): TapHold 点按 (< hold_ms) 仅触发 F21 捡枪；
/// 长按满 hold_ms 同帧零延迟激活 holds_matching，切入 wheel_chain 后当帧输出 F24 + F13，松开绝不触发 F21。
#[test]
fn test_whl_02_taphold_short_pickup_and_same_frame_hold_wheel_activation() {
    let cfg = parse_clean(&user_preset_ini(220));
    let tab = vk("Tab");
    let f21 = vk("F21");
    let f24 = vk("F24");
    let f13 = vk("F13");
    let foot_chain = cfg.chain("foot", false);

    let tab_targets = cfg.lookup(&foot_chain, tab).unwrap();
    assert!(uses_short_or_hold(tab_targets));

    // ---- 1. 点按 < hold_ms (0ms -> 219ms 释放) ----
    {
        let mut th = TapHold::default();
        let t0 = 1_000_u64;

        // t = t0: 新按下 (!was_down)
        assert!(!th.holds_matching(
            t0,
            cfg.hold_ms,
            true,
            &[tab],
            |_| false,
            |k| cfg.lookup(&foot_chain, k),
            |w| cfg.target_opens_wheel(w),
        ));
        let s0 = th.step(t0, cfg.hold_ms, cfg.tap_ms, true, &[tab], |_| false, |k| {
            cfg.lookup(&foot_chain, k)
        });
        assert!(s0.held.is_empty());
        assert!(s0.fired.is_empty());

        // t = t0 + hold_ms - 1: 仍按住 (was_down = true)
        let t_before = t0 + cfg.hold_ms - 1;
        assert!(!th.holds_matching(
            t_before,
            cfg.hold_ms,
            true,
            &[tab],
            |k| k == tab,
            |k| cfg.lookup(&foot_chain, k),
            |w| cfg.target_opens_wheel(w),
        ));
        let s_before = th.step(
            t_before,
            cfg.hold_ms,
            cfg.tap_ms,
            true,
            &[tab],
            |k| k == tab,
            |k| cfg.lookup(&foot_chain, k),
        );
        assert!(s_before.held.is_empty());
        assert!(s_before.fired.is_empty());

        // t = t0 + hold_ms - 1 (219ms < 220ms): 释放当帧
        assert!(!th.holds_matching(
            t_before,
            cfg.hold_ms,
            true,
            &[],
            |k| k == tab,
            |k| cfg.lookup(&foot_chain, k),
            |w| cfg.target_opens_wheel(w),
        ));
        let s_rel = th.step(
            t_before,
            cfg.hold_ms,
            cfg.tap_ms,
            true,
            &[],
            |k| k == tab,
            |k| cfg.lookup(&foot_chain, k),
        );
        assert!(s_rel.held.is_empty());
        assert_eq!(
            s_rel.fired.len(),
            1,
            "短按释放当帧必须精确触发单个 short: 目标"
        );
        let (ref target, start, end) = s_rel.fired[0];
        assert!(
            matches!(target.what, What::Key(code) if code == f21),
            "短按释放触发的目标必须是 What::Key(F21)，绝不输出 F24 或 F13"
        );
        assert_eq!(
            end.saturating_sub(start),
            cfg.tap_ms,
            "short: 触发窗口持续时间必须等于 tap_ms ({})",
            cfg.tap_ms
        );
    }

    // ---- 2. 长按 >= hold_ms 保持与释放（含同帧零延迟切入 wheel_chain） ----
    {
        let mut th = TapHold::default();
        let t0 = 5_000_u64;

        // 按下当帧 (elapsed = 0 < hold_ms)
        assert!(!th.holds_matching(
            t0,
            cfg.hold_ms,
            true,
            &[tab],
            |_| false,
            |k| cfg.lookup(&foot_chain, k),
            |w| cfg.target_opens_wheel(w),
        ));
        let _ = th.step(t0, cfg.hold_ms, cfg.tap_ms, true, &[tab], |_| false, |k| {
            cfg.lookup(&foot_chain, k)
        });

        // elapsed = hold_ms - 1: 尚未满阈值
        let t_pre = t0 + cfg.hold_ms - 1;
        assert!(!th.holds_matching(
            t_pre,
            cfg.hold_ms,
            true,
            &[tab],
            |k| k == tab,
            |k| cfg.lookup(&foot_chain, k),
            |w| cfg.target_opens_wheel(w),
        ));
        let s_pre = th.step(
            t_pre,
            cfg.hold_ms,
            cfg.tap_ms,
            true,
            &[tab],
            |k| k == tab,
            |k| cfg.lookup(&foot_chain, k),
        );
        assert!(s_pre.held.is_empty());
        assert!(s_pre.fired.is_empty());

        // elapsed == hold_ms: 调用 step 之前查询 holds_matching 即返回 true（零帧延迟）
        let t_at = t0 + cfg.hold_ms;
        assert!(
            th.holds_matching(
                t_at,
                cfg.hold_ms,
                true,
                &[tab],
                |k| k == tab,
                |k| cfg.lookup(&foot_chain, k),
                |w| cfg.target_opens_wheel(w),
            ),
            "elapsed == hold_ms 的同一帧在 step 之前查询 holds_matching 必须立即返回 true"
        );

        let wheel_chain = cfg.with_wheel(cfg.chain("foot", false));
        let s_at = th.step(
            t_at,
            cfg.hold_ms,
            cfg.tap_ms,
            true,
            &[tab],
            |k| k == tab,
            |k| cfg.lookup(&wheel_chain, k),
        );
        assert!(s_at.fired.is_empty());
        assert!(
            s_at.held.iter().any(|t| matches!(t.what, What::Key(c) if c == f24)),
            "切入 wheel_chain 同帧 step.held 必须立即包含 What::Key(F24)"
        );
        assert!(
            s_at.held.iter().any(|t| matches!(t.what, What::Key(c) if c == f13)),
            "切入 wheel_chain 同帧 step.held 必须立即包含 What::Key(F13)"
        );
        assert!(
            !s_at.held.iter().any(|t| matches!(t.what, What::Key(c) if c == f21)),
            "长按期间绝不得在 held 中输出 F21"
        );

        // 后续继续按住 (elapsed = hold_ms + 5000ms)
        let t_hold = t0 + cfg.hold_ms + 5_000;
        assert!(th.holds_matching(
            t_hold,
            cfg.hold_ms,
            true,
            &[tab],
            |k| k == tab,
            |k| cfg.lookup(&wheel_chain, k),
            |w| cfg.target_opens_wheel(w),
        ));
        let s_hold = th.step(
            t_hold,
            cfg.hold_ms,
            cfg.tap_ms,
            true,
            &[tab],
            |k| k == tab,
            |k| cfg.lookup(&wheel_chain, k),
        );
        assert!(s_hold.fired.is_empty());
        assert!(s_hold.held.iter().any(|t| matches!(t.what, What::Key(c) if c == f24)));
        assert!(s_hold.held.iter().any(|t| matches!(t.what, What::Key(c) if c == f13)));

        // 释放当帧：holds_matching == false, step.held 为空, step.fired 为空（绝不触发 F21 捡枪）
        let t_rel = t_hold + 16;
        assert!(!th.holds_matching(
            t_rel,
            cfg.hold_ms,
            true,
            &[],
            |k| k == tab,
            |k| cfg.lookup(&foot_chain, k),
            |w| cfg.target_opens_wheel(w),
        ));
        let s_rel = th.step(
            t_rel,
            cfg.hold_ms,
            cfg.tap_ms,
            true,
            &[],
            |k| k == tab,
            |k| cfg.lookup(&foot_chain, k),
        );
        assert!(s_rel.held.is_empty(), "长按释放当帧 step.held 必须为空");
        assert!(
            s_rel.fired.is_empty(),
            "长按释放当帧 step.fired 必须为空（绝不触发 F21 捡枪）"
        );
    }
}

/// WHL-02 (3): hold_ms == 0 边界下，新按下按键 (!was_down) 满足 uses_short_or_hold 且含匹配的 hold: 目标时，
/// 按下当帧 holds_matching 即返回 true，且释放时不触发 short:。
#[test]
fn test_whl_02_zero_hold_ms_activates_holds_matching_on_press_frame() {
    let cfg = parse_clean(&user_preset_ini(0));
    assert_eq!(cfg.hold_ms, 0);

    let tab = vk("Tab");
    let f24 = vk("F24");
    let f13 = vk("F13");
    let foot_chain = cfg.chain("foot", false);
    let mut th = TapHold::default();

    // 新按下 (!was_down(tab)) 且 focused == true，hold_ms == 0：当帧立即返回 true
    assert!(
        th.holds_matching(
            1_000,
            0,
            true,
            &[tab],
            |_| false,
            |k| cfg.lookup(&foot_chain, k),
            |w| cfg.target_opens_wheel(w),
        ),
        "hold_ms == 0 时新按下当帧 holds_matching 必须立即返回 true"
    );

    // 未聚焦 (focused == false) 时新按下不得误激活
    assert!(
        !th.holds_matching(
            1_000,
            0,
            false,
            &[tab],
            |_| false,
            |k| cfg.lookup(&foot_chain, k),
            |w| cfg.target_opens_wheel(w),
        ),
        "窗口未聚焦时 holds_matching 必须返回 false"
    );

    let wheel_chain = cfg.with_wheel(cfg.chain("foot", false));
    let s0 = th.step(1_000, 0, cfg.tap_ms, true, &[tab], |_| false, |k| {
        cfg.lookup(&wheel_chain, k)
    });
    assert!(s0.held.iter().any(|t| matches!(t.what, What::Key(c) if c == f24)));
    assert!(s0.held.iter().any(|t| matches!(t.what, What::Key(c) if c == f13)));
    assert!(s0.fired.is_empty());

    let s_rel = th.step(1_050, 0, cfg.tap_ms, true, &[], |k| k == tab, |k| {
        cfg.lookup(&foot_chain, k)
    });
    assert!(s_rel.held.is_empty());
    assert!(s_rel.fired.is_empty());
}

/// WHL-03: 中途截留按键调用 TapHold::cancel(code) 后，下一帧移除该键不触发 short: 目标，
/// 且同一时刻按住的其他 TapHold 按键不受影响。
#[test]
fn test_whl_03_taphold_cancel_single_key_preserves_other_active_keys() {
    let cfg = parse_clean(
        r#"
[options]
tap_ms = 120
hold_ms = 220

[native]
F21 = PICKUP
F22 = CONTEXT
F24 = OPEN_WHEEL_MENU ID_34B
F13 = FRONTEND_LB GAME_MENU_TAB_LEFT

[foot]
Tab = short:key:F21 hold:key:F24 hold:key:F13
E = short:key:F22 hold:key:F22
"#,
    );

    let tab = vk("Tab");
    let e = vk("E");
    let f22 = vk("F22");
    let chain = cfg.chain("foot", false);
    let mut th = TapHold::default();

    // t = 1000: 同时按下 Tab 与 E
    let s0 = th.step(
        1_000,
        cfg.hold_ms,
        cfg.tap_ms,
        true,
        &[tab, e],
        |_| false,
        |k| cfg.lookup(&chain, k),
    );
    assert!(s0.held.is_empty());
    assert!(s0.fired.is_empty());

    // t = 1080 (< hold_ms): Tab 被商店页签等中途拦截，调用单键取消 cancel(Tab)
    th.cancel(tab);

    // t = 1100 (< hold_ms): Tab 从 held 中移除，E 仍然按住 -> Tab 不得触发 short:key:F21
    let s1 = th.step(
        1_100,
        cfg.hold_ms,
        cfg.tap_ms,
        true,
        &[e],
        |k| k == tab || k == e,
        |k| cfg.lookup(&chain, k),
    );
    assert!(
        s1.fired.is_empty(),
        "cancel(Tab) 后将 Tab 移出 held 时绝不得触发 Tab 的 short: 目标"
    );
    assert!(s1.held.is_empty());

    // t = 1150 (< hold_ms): 正常松开 E -> E 的 short:key:F22 正常触发，证明未受 cancel(Tab) 影响
    let s2 = th.step(
        1_150,
        cfg.hold_ms,
        cfg.tap_ms,
        true,
        &[],
        |k| k == e,
        |k| cfg.lookup(&chain, k),
    );
    assert_eq!(
        s2.fired.len(),
        1,
        "同一时刻按住的另一 TapHold 键 E 在 < hold_ms 松开时必须正常触发 short: 目标"
    );
    assert!(matches!(s2.fired[0].0.what, What::Key(code) if code == f22));
}

// ============================================================================
// 2.3 GRT-01: F24 占用时第 5 章格栅切割备用键自动回退
// ============================================================================

/// GRT-01: 主用 SOURCE (0x87 / F24) 优先；F24 在 [native] 或任意段 key:F24 / hold:key:F24 被占用时
/// 自动回退空闲 FALLBACK_SOURCE (0x13 / Pause)；两者均被占用时返回 None / false。
#[test]
fn test_grt_01_grate_source_priority_and_pause_fallback() {
    assert_eq!(grate::SOURCE, 0x87);
    assert_eq!(grate::FALLBACK_SOURCE, 0x13);
    assert_eq!(vk("F24"), grate::SOURCE);
    assert_eq!(vk("Pause"), grate::FALLBACK_SOURCE);

    // 1) F24 与 Pause 均空闲 -> 优先选择 Some(0x87)
    {
        let cfg = parse_clean(
            r#"
[native]
Space = JUMP
[foot]
E = JUMP
"#,
        );
        let keys = cfg.keys();
        assert_eq!(grate::pick_source(&cfg, &keys), Some(0x87));
        assert!(grate::available(&cfg, &keys));
    }

    // 2a) F24 在 [native] 中被使用，Pause 空闲 -> 回退 Some(0x13)
    {
        let cfg = parse_clean(
            r#"
[native]
F24 = OPEN_WHEEL_MENU ID_34B
[foot]
Space = JUMP
"#,
        );
        let keys = cfg.keys();
        assert_eq!(grate::pick_source(&cfg, &keys), Some(0x13));
        assert!(grate::available(&cfg, &keys));
    }

    // 2b) F24 在某配置段作为直通或 hold:key:F24 目标被引用，Pause 空闲 -> 回退 Some(0x13)
    for f24_ref in ["key:F24", "hold:key:F24"] {
        let cfg = parse_clean(&format!(
            r#"
[native]
Space = JUMP
[vehicle]
Tab = {f24_ref}
"#
        ));
        let keys = cfg.keys();
        assert_eq!(
            grate::pick_source(&cfg, &keys),
            Some(0x13),
            "配置段引用 `{f24_ref}` 时应识别 F24 已被占用并回退至 Pause (0x13)"
        );
        assert!(grate::available(&cfg, &keys));
    }

    // 2c) F24 作为某配置段的触发键 (在 keys 中)，Pause 空闲 -> 回退 Some(0x13)
    {
        let cfg = parse_clean(
            r#"
[native]
Space = JUMP
[foot]
F24 = JUMP
"#,
        );
        let keys = cfg.keys();
        assert_eq!(grate::pick_source(&cfg, &keys), Some(0x13));
        assert!(grate::available(&cfg, &keys));
    }

    // 3a) F24 与 Pause 均在 [native] 或配置段中被占用 -> 返回 None / available == false
    {
        let cfg = parse_clean(
            r#"
[native]
F24 = OPEN_WHEEL_MENU ID_34B
Pause = FRONTEND_PAUSE_ALTERNATE
"#,
        );
        let keys = cfg.keys();
        assert_eq!(grate::pick_source(&cfg, &keys), None);
        assert!(!grate::available(&cfg, &keys));
    }

    // 3b) F24 被 hold:key:F24 引用，Pause 在其他段被 What::Key(0x13) 或作为触发键占用 -> 返回 None / false
    for pause_usage in ["P = key:Pause", "Pause = JUMP"] {
        let cfg = parse_clean(&format!(
            r#"
[native]
F24 = OPEN_WHEEL_MENU ID_34B
Space = JUMP
[foot]
Tab = hold:key:F24
{pause_usage}
"#
        ));
        let keys = cfg.keys();
        assert_eq!(
            grate::pick_source(&cfg, &keys),
            None,
            "F24 与 Pause (`{pause_usage}`) 同时占用时 pick_source 必须返回 None"
        );
        assert!(!grate::available(&cfg, &keys));
    }
}

// ============================================================================
// 2.4 INI-01 .. INI-03: 用户预设配置一致性契约
// ============================================================================

/// INI-01: 用户预设配置（F24 承载轮盘、F21 捡枪、F13 轮盘切页、X 收拔枪、foot 层 E=key:F22 且 Tab 短按捡枪/长按开轮盘）
/// Config::parse 必须零告警。
#[test]
fn test_ini_01_user_preset_config_parses_with_zero_warnings() {
    let (cfg, notes) = Config::parse(&user_preset_ini(220));
    assert!(
        notes.is_empty(),
        "INI-01 用户预设配置必须零告警解析，实际告警: {notes:?}"
    );

    let tab = vk("Tab");
    let f24 = vk("F24");
    let x = vk("X");

    // 校验 [native] 关键绑定落位符合规格描述
    assert!(cfg
        .keybind
        .iter()
        .any(|(act, k)| act == "OPEN_WHEEL_MENU" && *k == f24));
    assert!(cfg
        .keybind
        .iter()
        .any(|(act, k)| act == "ID_34B" && *k == f24));
    assert!(cfg
        .keybind
        .iter()
        .any(|(act, k)| act == "HUD_QUICK_SELECT_AUDIO_VOLUME_DECREASE" && *k == f24));
    assert!(cfg
        .keybind
        .iter()
        .any(|(act, k)| act == "TOGGLE_HOLSTER" && *k == x));
    assert!(!cfg.keybind.iter().any(|(act, k)| {
        *k == tab
            && (act == "OPEN_WHEEL_MENU" || act == "ID_34B" || act == "TOGGLE_HOLSTER")
    }));
}

/// INI-02: 在用户预设配置下，grate::pick_source(&cfg, &cfg.keys()) 必须返回 Some(0x13)。
#[test]
fn test_ini_02_user_preset_config_grate_falls_back_to_pause() {
    let cfg = parse_clean(&user_preset_ini(220));
    let keys = cfg.keys();
    assert_eq!(
        grate::pick_source(&cfg, &keys),
        Some(0x13),
        "INI-02 用户预设配置占用 F24 后，grate::pick_source 必须回退至 Some(0x13)"
    );
    assert!(grate::available(&cfg, &keys));
}

/// INI-03: 在用户预设配置下，"foot" 链的 Tab 绑定直通 cfg.holds_wheel 为 false，
/// 通过 TapHold 短按仅触发 F21 (PICKUP)，长按 >= hold_ms 激活 holds_matching 并持续输出 F24 + F13。
#[test]
fn test_ini_03_user_preset_config_foot_tab_short_pickup_and_long_wheel() {
    let cfg = parse_clean(&user_preset_ini(220));
    let tab = vk("Tab");
    let f21 = vk("F21");
    let f24 = vk("F24");
    let f13 = vk("F13");

    let foot_chain = cfg.chain("foot", false);
    let tab_targets: &[Target] = cfg
        .lookup(&foot_chain, tab)
        .expect("foot 层必须存在 Tab 绑定");
    assert!(
        !cfg.holds_wheel(tab_targets),
        "INI-03 下 foot 链的 Tab 绑定直通 cfg.holds_wheel 必须为 false"
    );

    // 1) TapHold 短按 (< hold_ms) 仅触发 F21 (PICKUP)
    {
        let mut th = TapHold::default();
        let _ = th.step(100, cfg.hold_ms, cfg.tap_ms, true, &[tab], |_| false, |k| {
            cfg.lookup(&foot_chain, k)
        });
        let rel = th.step(200, cfg.hold_ms, cfg.tap_ms, true, &[], |k| k == tab, |k| {
            cfg.lookup(&foot_chain, k)
        });
        assert!(rel.held.is_empty());
        assert_eq!(rel.fired.len(), 1);
        assert!(matches!(rel.fired[0].0.what, What::Key(c) if c == f21));
    }

    // 2) TapHold 长按 (>= hold_ms) 激活 holds_matching 并持续输出 F24 + F13，松开不触发 F21
    {
        let mut th = TapHold::default();
        let _ = th.step(1_000, cfg.hold_ms, cfg.tap_ms, true, &[tab], |_| false, |k| {
            cfg.lookup(&foot_chain, k)
        });

        let t_wheel = 1_000 + cfg.hold_ms;
        assert!(th.holds_matching(
            t_wheel,
            cfg.hold_ms,
            true,
            &[tab],
            |k| k == tab,
            |k| cfg.lookup(&foot_chain, k),
            |w| cfg.target_opens_wheel(w),
        ));

        let wheel_chain = cfg.with_wheel(cfg.chain("foot", false));
        for &t in &[t_wheel, t_wheel + 500] {
            let step = th.step(
                t,
                cfg.hold_ms,
                cfg.tap_ms,
                true,
                &[tab],
                |k| k == tab,
                |k| cfg.lookup(&wheel_chain, k),
            );
            assert!(step.fired.is_empty());
            assert_eq!(step.held.len(), 2);
            assert!(step.held.iter().any(|t| matches!(t.what, What::Key(c) if c == f24)));
            assert!(step.held.iter().any(|t| matches!(t.what, What::Key(c) if c == f13)));
        }

        let rel = th.step(
            t_wheel + 600,
            cfg.hold_ms,
            cfg.tap_ms,
            true,
            &[],
            |k| k == tab,
            |k| cfg.lookup(&foot_chain, k),
        );
        assert!(rel.held.is_empty());
        assert!(rel.fired.is_empty());
    }
}

// ============================================================================
// 2.5 WHL-04 / PKP-01 / INI-04: 原生零延迟轮盘与短按捡枪/掏收枪互斥分流契约
// ============================================================================

fn zero_latency_wheel_ini(hold_ms: u64) -> String {
    format!(
        r#"
[options]
aim_key = Mouse2
tap_ms = 120
hold_ms = {hold_ms}

[native]
Tab = OPEN_WHEEL_MENU ID_34B
Tab = HUD_QUICK_SELECT_AUDIO_VOLUME_DECREASE
F21 = PICKUP
F24 = TOGGLE_HOLSTER
F13 = FRONTEND_LB GAME_MENU_TAB_LEFT

[common]
Tab = key:F13

[foot]
Tab = key:F13 short(0-60):key:F21 short(80-160):key:F24

[wheel : -]
Q = tap:HUD_QUICK_SELECT_PREV_ITEM
E = tap:HUD_QUICK_SELECT_NEXT_ITEM
"#
    )
}

/// WHL-04: TapHold::is_holding 在原生 OPEN_WHEEL_MENU 物理键叠加 short: 时的零帧延迟激活与全边界契约：
/// - focused == false 或 !held.contains(&code) 返回 false；
/// - elapsed < hold_ms 返回 false；elapsed == hold_ms 同帧在调用 step 前立即返回 true；elapsed > hold_ms 持续返回 true；松开返回 false；
/// - hold_ms == 0 且 !was_down(code) 新按下当帧返回 true，而 was_down(code) == true 返回 false；
/// - lookup(code) 切换为非 uses_short_or_hold 时返回 false。
#[test]
fn test_whl_04_taphold_is_holding_zero_latency_and_boundaries() {
    let cfg = parse_clean(
        r#"
[options]
tap_ms = 120
hold_ms = 220

[native]
Tab = OPEN_WHEEL_MENU ID_34B
F21 = PICKUP
F24 = TOGGLE_HOLSTER
F13 = FRONTEND_LB GAME_MENU_TAB_LEFT

[common]
Tab = key:F13

[foot]
Tab = key:F13 short(0-60):key:F21 short(80-160):key:F24

[vehicle]
Tab = key:F13
"#,
    );

    let tab = vk("Tab");
    let e_key = vk("E");
    let foot_chain = cfg.chain("foot", false);
    let vehicle_chain = cfg.chain("vehicle", false);

    assert!(uses_short_or_hold(cfg.lookup(&foot_chain, tab).unwrap()));
    assert!(!uses_short_or_hold(
        cfg.lookup(&vehicle_chain, tab).unwrap()
    ));

    // ---- 1. 常规 hold_ms = 220 全生命周期与焦点/在押/状态切换边界 ----
    {
        let mut th = TapHold::default();
        let t0 = 1_000_u64;

        // 新按下当帧 (elapsed = 0 < 220)
        assert!(
            !th.is_holding(tab, t0, cfg.hold_ms, true, &[tab], |_| false, |k| {
                cfg.lookup(&foot_chain, k)
            }),
            "hold_ms > 0 时新按下当帧 (0ms) is_holding 必须为 false"
        );
        // focused == false -> false
        assert!(!th.is_holding(
            tab,
            t0,
            cfg.hold_ms,
            false,
            &[tab],
            |_| false,
            |k| cfg.lookup(&foot_chain, k),
        ));
        // !held.contains(&tab) -> false
        assert!(!th.is_holding(
            tab,
            t0,
            cfg.hold_ms,
            true,
            &[e_key],
            |_| false,
            |k| cfg.lookup(&foot_chain, k),
        ));

        let _ = th.step(t0, cfg.hold_ms, cfg.tap_ms, true, &[tab], |_| false, |k| {
            cfg.lookup(&foot_chain, k)
        });

        // elapsed = hold_ms - 1 -> false
        let t_pre = t0 + cfg.hold_ms - 1;
        assert!(
            !th.is_holding(
                tab,
                t_pre,
                cfg.hold_ms,
                true,
                &[tab],
                |k| k == tab,
                |k| cfg.lookup(&foot_chain, k),
            ),
            "elapsed < hold_ms (hold_ms - 1) 时 is_holding 必须为 false"
        );
        let _ = th.step(
            t_pre,
            cfg.hold_ms,
            cfg.tap_ms,
            true,
            &[tab],
            |k| k == tab,
            |k| cfg.lookup(&foot_chain, k),
        );

        // elapsed == hold_ms: 调用 step 之前零帧延迟返回 true
        let t_at = t0 + cfg.hold_ms;
        assert!(
            th.is_holding(
                tab,
                t_at,
                cfg.hold_ms,
                true,
                &[tab],
                |k| k == tab,
                |k| cfg.lookup(&foot_chain, k),
            ),
            "elapsed == hold_ms 的同一帧在 step 之前查询 is_holding 必须立即返回 true"
        );

        // 即使已满 hold_ms，若 focused == false 或 !held.contains(&code) 亦必须返回 false
        assert!(!th.is_holding(
            tab,
            t_at,
            cfg.hold_ms,
            false,
            &[tab],
            |k| k == tab,
            |k| cfg.lookup(&foot_chain, k),
        ));
        assert!(!th.is_holding(
            tab,
            t_at,
            cfg.hold_ms,
            true,
            &[],
            |k| k == tab,
            |k| cfg.lookup(&foot_chain, k),
        ));

        // 即使已被跟踪且满 hold_ms，若 lookup(code) 切换为非 uses_short_or_hold（如进入 vehicle 链），必须返回 false
        assert!(
            !th.is_holding(
                tab,
                t_at,
                cfg.hold_ms,
                true,
                &[tab],
                |k| k == tab,
                |k| cfg.lookup(&vehicle_chain, k),
            ),
            "lookup(code) 切换为非 uses_short_or_hold 时 is_holding 必须返回 false"
        );

        // 执行当帧 step（模拟进入 entered_hold）
        let s_at = th.step(
            t_at,
            cfg.hold_ms,
            cfg.tap_ms,
            true,
            &[tab],
            |k| k == tab,
            |k| cfg.lookup(&foot_chain, k),
        );
        assert!(s_at.fired.is_empty());

        // elapsed > hold_ms (hold_ms + 5000ms) -> 持续返回 true
        let t_after = t0 + cfg.hold_ms + 5_000;
        assert!(
            th.is_holding(
                tab,
                t_after,
                cfg.hold_ms,
                true,
                &[tab],
                |k| k == tab,
                |k| cfg.lookup(&foot_chain, k),
            ),
            "elapsed > hold_ms 按住期间 is_holding 必须持续返回 true"
        );
        // entered_hold 之后若 lookup 切换为非 uses_short_or_hold，同样必须返回 false
        assert!(!th.is_holding(
            tab,
            t_after,
            cfg.hold_ms,
            true,
            &[tab],
            |k| k == tab,
            |k| cfg.lookup(&vehicle_chain, k),
        ));

        let _ = th.step(
            t_after,
            cfg.hold_ms,
            cfg.tap_ms,
            true,
            &[tab],
            |k| k == tab,
            |k| cfg.lookup(&foot_chain, k),
        );

        // 松开当帧 -> is_holding 为 false 且不触发 short:
        let t_rel = t_after + 16;
        assert!(!th.is_holding(
            tab,
            t_rel,
            cfg.hold_ms,
            true,
            &[],
            |k| k == tab,
            |k| cfg.lookup(&foot_chain, k),
        ));
        let s_rel = th.step(
            t_rel,
            cfg.hold_ms,
            cfg.tap_ms,
            true,
            &[],
            |k| k == tab,
            |k| cfg.lookup(&foot_chain, k),
        );
        assert!(s_rel.fired.is_empty());
    }

    // ---- 2. hold_ms == 0 且尚未被跟踪时的 !was_down vs was_down 边界 ----
    {
        let th = TapHold::default();
        // 新按下 (!was_down(tab)) + hold_ms == 0 + uses_short_or_hold -> true
        assert!(
            th.is_holding(tab, 2_000, 0, true, &[tab], |_| false, |k| {
                cfg.lookup(&foot_chain, k)
            }),
            "hold_ms == 0 且 !was_down(code) 新按下当帧 is_holding 必须返回 true"
        );

        // 尚未被 TapHold 跟踪但 was_down(tab) == true（例如跨状态带入的旧按键）-> false
        assert!(
            !th.is_holding(tab, 2_000, 0, true, &[tab], |k| k == tab, |k| {
                cfg.lookup(&foot_chain, k)
            }),
            "尚未被跟踪且 was_down(code) == true 时，即使 hold_ms == 0 也必须返回 false"
        );

        // hold_ms == 0 + !was_down，但 lookup 为非 uses_short_or_hold -> false
        assert!(!th.is_holding(
            tab,
            2_000,
            0,
            true,
            &[tab],
            |_| false,
            |k| cfg.lookup(&vehicle_chain, k),
        ));

        // hold_ms == 0 + !was_down，但 focused == false -> false
        assert!(!th.is_holding(
            tab,
            2_000,
            0,
            false,
            &[tab],
            |_| false,
            |k| cfg.lookup(&foot_chain, k),
        ));
    }
}

/// PKP-01: pickup_hint_token 明文/包裹/后缀/逗号分段/大小写 JOAAT 哈希解析，
/// 以及 filter_short_pickup_holster 在有无捡枪提示与不同 fired 组合下的互斥过滤契约。
#[test]
fn test_pkp_01_pickup_hint_token_and_filter_short_pickup_holster() {
    // ---- 1. pickup_hint_token 正向与反向用例 ----
    for positive in [
        "INPUT_PICKUP",
        "~INPUT_PICKUP~",
        "INPUT_PICKUP|0",
        "~INPUT_PICKUP|0~",
        "INPUT_CONTEXT_Y,INPUT_PICKUP",
        "INPUT_PICKUP,INPUT_RELOAD",
        "~INPUT_CONTEXT_Y~,~INPUT_PICKUP|0~",
        "INPUTHC_0xe6360a8e",
        "~INPUTHC_0xE6360A8E~",
        "INPUT_CONTEXT_Y,INPUTHC_0xE6360a8E",
    ] {
        assert!(
            pickup_hint_token(positive),
            "pickup_hint_token 必须将 `{positive}` 识别为 true"
        );
    }

    for negative in [
        "",
        "   ",
        ",",
        "INPUT_RELOAD",
        "~INPUT_TOGGLE_HOLSTER~",
        "INPUT_PICKUP_CARRIABLE",
        "INPUT_MINIGAME_ARCADE_SURVIVOR_PICKUP",
        "INPUTHC_0x00000000",
        "~INPUTHC_0xb238fe0b~", // INPUT_TOGGLE_HOLSTER 哈希
        "INPUT_RELOAD,INPUT_TOGGLE_HOLSTER",
    ] {
        assert!(
            !pickup_hint_token(negative),
            "pickup_hint_token 必须将无关 token `{negative}` 识别为 false"
        );
    }

    // ---- 2. filter_short_pickup_holster 过滤与保留契约 ----
    let cfg = parse_clean(&zero_latency_wheel_ini(220));
    let f21 = vk("F21"); // PICKUP
    let f24 = vk("F24"); // TOGGLE_HOLSTER
    let f13 = vk("F13"); // 无关虚拟键

    let mk_key_target = |code: u16, window: (u32, u32)| -> Target {
        Target {
            what: What::Key(code),
            tap: false,
            short: true,
            hold: false,
            toggle: false,
            window,
        }
    };
    let mk_action_target = |name: &str| -> Target {
        Target {
            what: What::Action(name.to_string(), None, 1.0),
            tap: false,
            short: true,
            hold: false,
            toggle: false,
            window: (0, 0),
        }
    };

    // 2a) pickup_prompt_active == true 且同时包含 F21 (PICKUP)、F24 (TOGGLE_HOLSTER) 及其他无关项 -> 仅移除所有 F24
    {
        let mut fired = vec![
            (mk_key_target(f21, (0, 60)), 1_000, 1_060),
            (mk_key_target(f24, (80, 160)), 1_080, 1_160),
            (mk_key_target(f13, (0, 120)), 1_000, 1_120),
            (mk_action_target("JUMP"), 1_000, 1_120),
            (mk_key_target(f24, (200, 260)), 1_200, 1_260),
        ];
        filter_short_pickup_holster(&cfg, &mut fired, true);

        assert_eq!(
            fired.len(),
            3,
            "pickup_prompt_active == true 时必须移除全部 F24 (TOGGLE_HOLSTER) 条目并保留其余 3 项"
        );
        assert!(matches!(fired[0].0.what, What::Key(c) if c == f21));
        assert!(matches!(fired[1].0.what, What::Key(c) if c == f13));
        assert!(matches!(fired[2].0.what, What::Action(ref a, _, _) if a == "JUMP"));
        assert!(!fired
            .iter()
            .any(|(t, _, _)| matches!(t.what, What::Key(c) if c == f24)));
    }

    // 2b) pickup_prompt_active == false -> 原样保留 F21 与 F24
    {
        let mut fired = vec![
            (mk_key_target(f21, (0, 60)), 1_000, 1_060),
            (mk_key_target(f24, (80, 160)), 1_080, 1_160),
        ];
        filter_short_pickup_holster(&cfg, &mut fired, false);
        assert_eq!(
            fired.len(),
            2,
            "pickup_prompt_active == false 时必须原样保留 F21 与 F24"
        );
        assert!(matches!(fired[0].0.what, What::Key(c) if c == f21));
        assert!(matches!(fired[1].0.what, What::Key(c) if c == f24));
    }

    // 2c) pickup_prompt_active == true 但 fired 仅含 F24（不含 F21）-> 原样保留不误删
    {
        let mut fired = vec![
            (mk_key_target(f24, (80, 160)), 1_080, 1_160),
            (mk_key_target(f13, (0, 120)), 1_000, 1_120),
        ];
        filter_short_pickup_holster(&cfg, &mut fired, true);
        assert_eq!(
            fired.len(),
            2,
            "fired 不含 PICKUP 虚拟键时绝不得误删 TOGGLE_HOLSTER"
        );
        assert!(matches!(fired[0].0.what, What::Key(c) if c == f24));
    }

    // 2d) pk == hk（PICKUP 与 TOGGLE_HOLSTER 绑定在同一虚拟键上）-> 原样保留不误删
    {
        let same_key_cfg = parse_clean(
            r#"
[native]
F21 = PICKUP TOGGLE_HOLSTER
"#,
        );
        let mut fired = vec![(mk_key_target(f21, (0, 60)), 1_000, 1_060)];
        filter_short_pickup_holster(&same_key_cfg, &mut fired, true);
        assert_eq!(
            fired.len(),
            1,
            "当 PICKUP 与 TOGGLE_HOLSTER 绑定在同一虚拟键 (pk == hk) 时必须原样保留"
        );
    }
}

/// INI-04: 原生零延迟轮盘 + 短按 Tab 捡枪/掏收枪配置端到端一致性契约：
/// 1) Config::parse 零告警；
/// 2) grate::pick_source 返回 Some(0x13)；
/// 3) 短按 (< hold_ms) 时 is_holding 全程为 false，松开产生 F21 [0..60] 与 F24 [80..160]，经 filter_short_pickup_holster 按提示分流；
/// 4) 长按 (>= hold_ms) 时 elapsed == hold_ms 同帧 is_holding 为 true，释放时 step.fired 为空。
#[test]
fn test_ini_04_native_zero_latency_wheel_and_short_tab_pickup_holster_contract() {
    // 1) 零告警解析与 [native] 关键绑定校验
    let (cfg, notes) = Config::parse(&zero_latency_wheel_ini(220));
    assert!(
        notes.is_empty(),
        "INI-04 配置必须零告警解析，实际告警: {notes:?}"
    );

    let tab = vk("Tab");
    let f21 = vk("F21");
    let f24 = vk("F24");
    let f13 = vk("F13");

    assert!(cfg
        .keybind
        .iter()
        .any(|(act, k)| act == "OPEN_WHEEL_MENU" && *k == tab));
    assert!(cfg
        .keybind
        .iter()
        .any(|(act, k)| act == "ID_34B" && *k == tab));
    assert!(cfg
        .keybind
        .iter()
        .any(|(act, k)| act == "HUD_QUICK_SELECT_AUDIO_VOLUME_DECREASE" && *k == tab));
    assert!(cfg
        .keybind
        .iter()
        .any(|(act, k)| act == "PICKUP" && *k == f21));
    assert!(cfg
        .keybind
        .iter()
        .any(|(act, k)| act == "TOGGLE_HOLSTER" && *k == f24));
    assert!(cfg
        .keybind
        .iter()
        .any(|(act, k)| act == "FRONTEND_LB" && *k == f13));
    assert!(cfg
        .keybind
        .iter()
        .any(|(act, k)| act == "GAME_MENU_TAB_LEFT" && *k == f13));

    // 2) F24 被 TOGGLE_HOLSTER 占用后，第 5 章格栅切割自动回退至 Pause (0x13)
    let keys = cfg.keys();
    assert_eq!(
        grate::pick_source(&cfg, &keys),
        Some(0x13),
        "INI-04 下 F24 被占用时 grate::pick_source 必须返回 Some(0x13)"
    );
    assert!(grate::available(&cfg, &keys));

    let foot_chain = cfg.chain("foot", false);

    // 3) 短按 Tab (< hold_ms 松开)：is_holding 全程 false，产生 F21 [0..60] 与 F24 [80..160] 两个脉冲并按提示分流
    {
        let mut th = TapHold::default();
        let t0 = 1_000_u64;

        assert!(!th.is_holding(
            tab,
            t0,
            cfg.hold_ms,
            true,
            &[tab],
            |_| false,
            |k| cfg.lookup(&foot_chain, k),
        ));
        let s0 = th.step(t0, cfg.hold_ms, cfg.tap_ms, true, &[tab], |_| false, |k| {
            cfg.lookup(&foot_chain, k)
        });
        assert!(s0.fired.is_empty());

        let t_rel = t0 + 100; // 100ms < 220ms
        assert!(!th.is_holding(
            tab,
            t_rel,
            cfg.hold_ms,
            true,
            &[],
            |k| k == tab,
            |k| cfg.lookup(&foot_chain, k),
        ));
        let s_rel = th.step(
            t_rel,
            cfg.hold_ms,
            cfg.tap_ms,
            true,
            &[],
            |k| k == tab,
            |k| cfg.lookup(&foot_chain, k),
        );
        assert_eq!(
            s_rel.fired.len(),
            2,
            "短按松开必须产生 F21 [0..60] 与 F24 [80..160] 两个短按脉冲"
        );

        let f21_pulse = s_rel
            .fired
            .iter()
            .find(|(t, _, _)| matches!(t.what, What::Key(c) if c == f21))
            .expect("应包含 F21 短按脉冲");
        assert_eq!((f21_pulse.1, f21_pulse.2), (t_rel, t_rel + 60));

        let f24_pulse = s_rel
            .fired
            .iter()
            .find(|(t, _, _)| matches!(t.what, What::Key(c) if c == f24))
            .expect("应包含 F24 短按脉冲");
        assert_eq!((f24_pulse.1, f24_pulse.2), (t_rel + 80, t_rel + 160));

        // 有捡枪提示时：仅保留 F21（只捡枪不收枪）
        let mut fired_with_pickup = s_rel.fired.clone();
        filter_short_pickup_holster(&cfg, &mut fired_with_pickup, true);
        assert_eq!(fired_with_pickup.len(), 1);
        assert!(matches!(fired_with_pickup[0].0.what, What::Key(c) if c == f21));

        // 无捡枪提示时：保留 F24（正常掏/收枪）
        let mut fired_without_pickup = s_rel.fired;
        filter_short_pickup_holster(&cfg, &mut fired_without_pickup, false);
        assert!(fired_without_pickup
            .iter()
            .any(|(t, _, _)| matches!(t.what, What::Key(c) if c == f24)));
    }

    // 4) 长按 Tab (>= hold_ms)：在 elapsed == hold_ms 同帧 is_holding 变为 true，释放时 step.fired 为空
    {
        let mut th = TapHold::default();
        let t0 = 5_000_u64;

        let _ = th.step(t0, cfg.hold_ms, cfg.tap_ms, true, &[tab], |_| false, |k| {
            cfg.lookup(&foot_chain, k)
        });

        let t_pre = t0 + cfg.hold_ms - 1;
        assert!(!th.is_holding(
            tab,
            t_pre,
            cfg.hold_ms,
            true,
            &[tab],
            |k| k == tab,
            |k| cfg.lookup(&foot_chain, k),
        ));
        let _ = th.step(
            t_pre,
            cfg.hold_ms,
            cfg.tap_ms,
            true,
            &[tab],
            |k| k == tab,
            |k| cfg.lookup(&foot_chain, k),
        );

        let t_at = t0 + cfg.hold_ms;
        assert!(
            th.is_holding(
                tab,
                t_at,
                cfg.hold_ms,
                true,
                &[tab],
                |k| k == tab,
                |k| cfg.lookup(&foot_chain, k),
            ),
            "INI-04 下长按满 hold_ms 同帧 TapHold::is_holding 必须立即变为 true"
        );

        let wheel_chain = cfg.with_wheel(cfg.chain("foot", false));
        let s_at = th.step(
            t_at,
            cfg.hold_ms,
            cfg.tap_ms,
            true,
            &[tab],
            |k| k == tab,
            |k| cfg.lookup(&wheel_chain, k),
        );
        assert!(s_at.fired.is_empty());

        let t_rel = t_at + 400;
        let s_rel = th.step(
            t_rel,
            cfg.hold_ms,
            cfg.tap_ms,
            true,
            &[],
            |k| k == tab,
            |k| cfg.lookup(&foot_chain, k),
        );
        assert!(
            s_rel.fired.is_empty(),
            "INI-04 下长按释放时 step.fired 必须为空（绝不触发 F21 捡枪或 F24 收枪）"
        );
    }
}

// ============================================================================
// 2.6 WPN-01 / WPN-02 / INI-05: 小刀随身口袋放行与 1..5 武器快捷键契约
// ============================================================================

/// WPN-01: DUAL_USE_KNIFE (0x7155_CD2C) 与随身口袋工具（望远镜/手电筒/钓鱼竿）纳入不占外挂 6 槽的口袋可选白名单；
/// 棒球棍、步枪、手枪、零值与未知 hash 必须返回 false。
#[test]
fn test_wpn_01_dual_use_knife_and_pocket_gadgets_selectable_whitelist() {
    assert_eq!(DUAL_USE_KNIFE, 0x7155_CD2C);

    // 1) 正向白名单：望远镜、手电筒、钓鱼竿、随身小刀
    for (label, hash) in [
        ("BINOCULARS", 0x316C_3F7E_u32),
        ("FLASHLIGHT", 0x44E7_75A3_u32),
        ("FISHING_ROD", 0x6260_CDB7_u32),
        ("DUAL_USE_KNIFE", DUAL_USE_KNIFE),
    ] {
        assert!(
            is_pocket_selectable(hash),
            "随身口袋物品 `{label}` ({hash:#010x}) 必须被 is_pocket_selectable 放行返回 true"
        );
    }

    // 2) 反向拦截：棒球棍/近身长武器、步枪、手枪、零值及未知 hash 绝不得绕过 Loadout.0[0..6] 校验
    for (label, hash) in [
        ("BAT_MELEE", 0x5A1F_4C6E_u32),
        ("RIFLE", 0x83FE_A5E1_u32),
        ("PISTOL", 0x32E2_EB0A_u32),
        ("ZERO", 0x0000_0000_u32),
        ("UNKNOWN_FF", 0xFFFF_FFFF_u32),
        ("UNKNOWN_DEAD", 0xDEAD_BEEF_u32),
    ] {
        assert!(
            !is_pocket_selectable(hash),
            "非口袋白名单武器 `{label}` ({hash:#010x}) 必须返回 false"
        );
    }
}

/// WPN-02: weapon:2 近战槽位排序优先小刀 DUAL_USE_KNIFE（即便存在 hash 更小的棒球棍排在输入前面）：
/// - 空手态首次 pick(2) 返回 Some(Some(knife))；
/// - 切回空手 pick(1) 后再按 pick(2) 仍首选 Some(Some(knife))；
/// - 持枪态（follow_guid 枪械后）首次按 pick(2) 同样直接返回 Some(Some(knife))；
/// - 手持棒子态（follow_guid(bat.guid) 后）按 pick(2) 切换到 Some(Some(knife))。
#[test]
fn test_wpn_02_melee_slot_prioritizes_dual_use_knife_over_smaller_hash_melee() {
    let mut bat = Item {
        guid: (0x1001, 0x2001),
        key: 0,
        weapon: 0x5A1F_4C6E,
        ammo: 0,
        firearm: false,
        slots: [0, 1, 0, 0, 0, 0],
        nslots: 2,
        def40: 0,
    };
    bat.key = classify(&bat);
    assert_eq!(bat.key, 2, "棒球棍应归入 weapon:2 近战槽位");

    let mut knife = Item {
        guid: (0x9009, 0xA00A),
        key: 0,
        weapon: DUAL_USE_KNIFE,
        ammo: 0,
        firearm: true,
        slots: [0, 1, 0, 0, 0, 0],
        nslots: 2,
        def40: 0,
    };
    knife.key = classify(&knife);
    assert_eq!(knife.key, 2, "随身小刀应归入 weapon:2 近战槽位");
    assert!(
        bat.weapon < knife.weapon,
        "前置校验：bat 的 weapon hash 确实小于 DUAL_USE_KNIFE"
    );

    let pistol = Item {
        guid: (0x3003, 0x4004),
        key: 3,
        weapon: 0x32E2_EB0A,
        ammo: 0,
        firearm: true,
        slots: [2, 0, 0, 0, 0, 0],
        nslots: 1,
        def40: 0,
    };

    let mut s = Slots::new();
    // 故意将 hash 更小且 guid 更小的 bat 放在 knife 前面录入
    let _ = s.replace(vec![bat, knife, pistol]);

    // 1) 空手初始态首次 pick(2) -> 必须首选小刀
    let first = s
        .pick(2)
        .expect("槽位 2 非空时应返回 Some")
        .expect("槽位 2 应装备具体近战武器而非空手");
    assert_eq!(
        first.guid, knife.guid,
        "空手态首次 pick(2) 必须首选 DUAL_USE_KNIFE 而非 hash 更小的棒子"
    );
    assert_eq!(first.weapon, DUAL_USE_KNIFE);

    // 2) 切到空手 pick(1) 后再次按 pick(2) -> 仍首选小刀
    assert_eq!(
        s.pick(1).map(|opt| opt.map(|i| i.guid)),
        Some(None),
        "pick(1) 应切回空手 Some(None)"
    );
    let after_unarmed = s.pick(2).unwrap().unwrap();
    assert_eq!(
        after_unarmed.guid, knife.guid,
        "切回空手后再按 pick(2) 仍必须首选 DUAL_USE_KNIFE"
    );

    // 3) 处于持枪态 follow_guid(pistol.guid) 后按 pick(2) -> 直接切出小刀
    s.follow_guid(pistol.guid);
    let from_firearm = s.pick(2).unwrap().unwrap();
    assert_eq!(
        from_firearm.guid, knife.guid,
        "持枪态按 pick(2) 必须直接切出 DUAL_USE_KNIFE"
    );

    // 4) 模拟刚捡起棒子拿在手里 follow_guid(bat.guid) 后按 pick(2) -> 必须切换到小刀
    s.follow_guid(bat.guid);
    let from_bat = s.pick(2).unwrap().unwrap();
    assert_eq!(
        from_bat.guid, knife.guid,
        "手持棒子 follow_guid(bat.guid) 后按 pick(2) 必须切换到 DUAL_USE_KNIFE"
    );
}

/// INI-05: 数字键 1..6 默认武器槽位映射契约（1->3 副武器, 2->5 长武器, 3->2 小刀, 4->1 空手, 5->4 杂物, 6->6）。
#[test]
fn test_ini_05_number_keys_weapon_slot_remapping_contract() {
    let cfg = parse_clean(
        r#"
[foot]
1 = weapon:3
2 = weapon:5
3 = weapon:2
4 = weapon:1
5 = weapon:4
6 = weapon:6
"#,
    );

    let foot_chain = cfg.chain("foot", false);
    for (key_name, expected_slot) in [
        ("1", 3_u8),
        ("2", 5_u8),
        ("3", 2_u8),
        ("4", 1_u8),
        ("5", 4_u8),
        ("6", 6_u8),
    ] {
        let targets = cfg
            .lookup(&foot_chain, vk(key_name))
            .unwrap_or_else(|| panic!("[foot] 中按键 `{key_name}` 必须存在绑定"));
        assert_eq!(
            targets.len(),
            1,
            "按键 `{key_name}` 应精确包含单个武器槽位目标"
        );
        assert!(
            !targets[0].tap && !targets[0].short && !targets[0].hold && !targets[0].toggle,
            "按键 `{key_name}` 的 weapon 绑定不应带有 tap/short/hold/toggle 修饰符"
        );
        assert!(
            matches!(targets[0].what, What::Weapon(WeaponOp::Slot(s)) if s == expected_slot),
            "按键 `{key_name}` 预期解析为 What::Weapon(WeaponOp::Slot({expected_slot}))"
        );
    }
}

/// INI-06: 仓库默认 config/truekeys.ini 完整契约：
/// 1) 零告警解析，保持 vodka = off、sensitivity = 1.0、pressure_key = Slash 且完整保留 17 个新版配置项；
/// 2) 端到端满足 INI-04（Tab 零延迟轮盘 + 短按 F21/F24、grate 自动回退 Pause 0x13）与 INI-05（1..6 武器槽位）；
/// 3) 关键自定义键位（[foot] E/Mouse5/Mouse4/LAlt、[aim] V/Wheel/Mouse3/X、[melee] R/X、[heli]/[plane] WASD+LShift/LCtrl+Q/E+J+Grave、[car]/[motorbike] LShift/LCtrl）。
#[test]
fn test_ini_06_shipped_default_config_contract() {
    let raw = include_str!("../../../config/truekeys.ini");
    let (cfg, notes) = Config::parse(raw);
    assert!(
        notes.is_empty(),
        "INI-06: 仓库默认 config/truekeys.ini 必须零告警解析，实际告警: {notes:?}"
    );

    // 1) 核心开关与 17 个新版配置项保留检查
    assert!(!cfg.vodka, "INI-06: 默认配置必须保持 vodka = off");
    assert!(
        (cfg.mouse.sensitivity - 1.0).abs() < 1e-6,
        "INI-06: 默认配置必须保持 sensitivity = 1.0"
    );
    assert_eq!(
        cfg.pressure_key,
        Some(vk("Slash")),
        "INI-06: 默认配置 pressure_key 必须为 Slash"
    );
    assert_eq!(cfg.plane_look_key, Some(vk("Mouse3")));
    assert!(!cfg.car_throttle.enabled);
    assert!((cfg.mouse.arcade_aim_sensitivity - 1.0).abs() < 1e-6);
    assert!(cfg.mouse.arcade_aim_position);
    assert!((cfg.mouse.arcade_aim_deadzone - 0.12).abs() < 1e-6);
    assert_eq!(cfg.mouse.arcade_aim_smoothing, 35);
    assert!((cfg.mouse.arcade_stick_wobble - 1.0).abs() < 1e-6);
    assert_eq!(cfg.mouse.arcade_fire_key, Some(vk("Mouse1")));
    assert!(!cfg.mouse.arcade_twinshooter_crosshair);
    assert!(!cfg.mouse.arcade_aim_log);
    assert!(!cfg.mouse.plane_steer);
    assert!((cfg.mouse.plane_sensitivity - 1.0).abs() < 1e-6);
    assert!((cfg.mouse.phone_scroll_strength - 1.0).abs() < 1e-6);

    for opt_name in [
        "plane_look_key",
        "car_throttle_enabled",
        "car_throttle_start",
        "car_throttle_end",
        "car_throttle_time",
        "car_throttle_decay",
        "arcade_aim_sensitivity",
        "arcade_aim_mode",
        "arcade_aim_deadzone",
        "arcade_aim_smoothing",
        "arcade_stick_wobble",
        "arcade_fire_key",
        "arcade_twinshooter",
        "arcade_aim_log",
        "plane_steer",
        "plane_sensitivity",
        "phone_scroll_strength",
    ] {
        assert!(
            raw.lines()
                .any(|l| l.trim_start().starts_with(&format!("{opt_name} ="))),
            "INI-06: 仓库默认 config/truekeys.ini 必须保留配置项 `{opt_name}`"
        );
    }

    // 2) INI-04 原生零延迟轮盘 + 短按 Tab F21/F24 + grate 自动回退 Pause (0x13)
    let tab = vk("Tab");
    let f13 = vk("F13");
    let f21 = vk("F21");
    let f22 = vk("F22");
    let f24 = vk("F24");

    let has_native = |act: &str, key_name: &str| {
        let k = vk(key_name);
        cfg.keybind.iter().any(|(a, code)| a == act && *code == k)
    };
    assert!(has_native("OPEN_WHEEL_MENU", "Tab"));
    assert!(has_native("ID_34B", "Tab"));
    assert!(has_native("PICKUP", "F21"));
    assert!(has_native("TOGGLE_HOLSTER", "F24"));
    assert!(has_native("FRONTEND_LB", "F13"));
    assert!(has_native("GAME_MENU_TAB_LEFT", "F13"));

    let keys = cfg.keys();
    assert_eq!(
        grate::pick_source(&cfg, &keys),
        Some(grate::FALLBACK_SOURCE),
        "INI-06: F24 绑定 TOGGLE_HOLSTER 后 grate::pick_source 必须自动回退 Pause (0x13)"
    );

    let foot = cfg.chain("foot", false);
    let foot_tab = cfg.lookup(&foot, tab).expect("[foot] Tab 必须存在绑定");
    assert!(foot_tab.iter().any(|t| !t.short && !t.hold && !t.tap && t.what == What::Key(f13)));
    assert!(foot_tab.iter().any(|t| t.short && t.window == (0, 60) && t.what == What::Key(f21)));
    assert!(foot_tab.iter().any(|t| t.short && t.window == (80, 160) && t.what == What::Key(f24)));

    // INI-05 1..6 武器槽位映射
    for (key_name, expected_slot) in [("1", 3_u8), ("2", 5), ("3", 2), ("4", 1), ("5", 4), ("6", 6)] {
        let targets = cfg.lookup(&foot, vk(key_name)).unwrap();
        assert_eq!(targets.len(), 1);
        assert!(matches!(targets[0].what, What::Weapon(WeaponOp::Slot(s)) if s == expected_slot));
    }

    // 3) 关键自定义键位断言
    // [foot] E = key:F22, Mouse5/Mouse4 互动, LAlt 切人
    let foot_e = cfg.lookup(&foot, vk("E")).unwrap();
    assert_eq!(foot_e.len(), 1);
    assert_eq!(foot_e[0].what, What::Key(f22));
    assert!(cfg
        .lookup(&foot, vk("Mouse5"))
        .unwrap()
        .iter()
        .any(|t| matches!(&t.what, What::Action(a, _, _) if a == "INTERACT_LOCKON_POS")));
    assert!(cfg
        .lookup(&foot, vk("Mouse4"))
        .unwrap()
        .iter()
        .any(|t| matches!(&t.what, What::Action(a, _, _) if a == "INTERACT_LOCKON_NEG")));
    assert!(cfg
        .lookup(&foot, vk("LAlt"))
        .unwrap()
        .iter()
        .any(|t| matches!(&t.what, What::Action(a, _, _) if a == "SHOW_SWITCH_CHARACTER")));

    // [aim : -] V = key:F16, WheelUp/WheelDown 缩放 + tap:key:F19, Mouse3 = TAG_TARGET, X = (空)
    let aim = cfg.chain("foot", true);
    let aim_v = cfg.lookup(&aim, vk("V")).unwrap();
    assert_eq!(aim_v.len(), 1);
    assert_eq!(aim_v[0].what, What::Key(vk("F16")));
    assert!(cfg.lookup(&aim, vk("X")).unwrap().is_empty());
    assert!(cfg
        .lookup(&aim, vk("Mouse3"))
        .unwrap()
        .iter()
        .any(|t| matches!(&t.what, What::Action(a, _, _) if a == "TAG_TARGET")));
    for (wheel, zoom_key) in [("WheelUp", "F17"), ("WheelDown", "F18")] {
        let wt = cfg.lookup(&aim, vk(wheel)).unwrap();
        assert!(wt.iter().any(|t| t.what == What::Key(vk(zoom_key))));
        assert!(wt.iter().any(|t| t.tap && t.what == What::Key(vk("F19"))));
    }

    // [melee : -] 屏蔽 R = 与 X =
    let melee = cfg.with_layer(foot.clone(), "melee");
    assert!(cfg.lookup(&melee, vk("R")).unwrap().is_empty());
    assert!(cfg.lookup(&melee, vk("X")).unwrap().is_empty());

    // [heli] / [plane] 飞行控制（WASD + LShift/LCtrl + Q/E + J + Grave）
    assert!(has_native("VEH_FLY_THROTTLE_UP", "LShift"));
    assert!(has_native("VEH_PLANE_THROTTLE_UP", "LShift"));
    assert!(has_native("VEH_FLY_THROTTLE_DOWN", "LCtrl"));
    assert!(has_native("VEH_PLANE_THROTTLE_DOWN", "LCtrl"));
    assert!(has_native("VEH_FLY_YAW_LEFT", "Q"));
    assert!(has_native("VEH_PLANE_YAW_LEFT", "Q"));
    assert!(has_native("VEH_FLY_YAW_RIGHT", "E"));
    assert!(has_native("VEH_PLANE_YAW_RIGHT", "E"));
    assert!(has_native("VEH_FLY_VERTICAL_FLIGHT_MODE", "J"));
    for state in ["heli", "plane"] {
        let chain = cfg.chain(state, false);
        assert!(cfg
            .lookup(&chain, vk("W"))
            .unwrap()
            .iter()
            .any(|t| matches!(&t.what, What::Action(a, _, v) if a == "VEH_FLY_PITCH_UD" && *v < 0.0)));
        assert!(cfg
            .lookup(&chain, vk("S"))
            .unwrap()
            .iter()
            .any(|t| matches!(&t.what, What::Action(a, _, v) if a == "VEH_FLY_PITCH_UD" && *v > 0.0)));
        assert!(cfg
            .lookup(&chain, vk("A"))
            .unwrap()
            .iter()
            .any(|t| matches!(&t.what, What::Action(a, _, v) if a == "VEH_FLY_ROLL_LR" && *v < 0.0)));
        assert!(cfg
            .lookup(&chain, vk("D"))
            .unwrap()
            .iter()
            .any(|t| matches!(&t.what, What::Action(a, _, v) if a == "VEH_FLY_ROLL_LR" && *v > 0.0)));
        assert!(cfg
            .lookup(&chain, vk("Grave"))
            .unwrap()
            .iter()
            .any(|t| t.toggle && matches!(&t.what, What::Layer(l) if l == "radio")));
    }

    // [car] LShift/LCtrl 机械臂, [motorbike] LShift/LCtrl 重心俯仰
    let car = cfg.chain("car", false);
    assert!(cfg
        .lookup(&car, vk("LShift"))
        .unwrap()
        .iter()
        .any(|t| matches!(&t.what, What::Action(a, _, v) if a == "VEH_ARTICULATED_ARM_MOVE_UD" && *v < 0.0)));
    assert!(cfg
        .lookup(&car, vk("LCtrl"))
        .unwrap()
        .iter()
        .any(|t| matches!(&t.what, What::Action(a, _, v) if a == "VEH_ARTICULATED_ARM_MOVE_UD" && *v > 0.0)));

    let bike = cfg.chain("motorbike", false);
    assert!(cfg
        .lookup(&bike, vk("LShift"))
        .unwrap()
        .iter()
        .any(|t| matches!(t.what, What::Pad(Pad::LeftStick(_, y)) if y < 0.0)));
    assert!(cfg
        .lookup(&bike, vk("LCtrl"))
        .unwrap()
        .iter()
        .any(|t| matches!(t.what, What::Pad(Pad::LeftStick(_, y)) if y > 0.0)));
}

// ============================================================================
// MAP-01: 世界地图大地图最大缩放判定与滚轮重进室内视图门控
// ============================================================================

#[test]
fn map_01_at_max_world_zoom_tolerance_and_invalid_inputs() {
    // 精确等于与超过上限
    assert!(at_max_world_zoom(4.0, 4.0));
    assert!(at_max_world_zoom(4.5, 4.0));

    // 大缩放值（> 1.0）按 max_world_zoom * 1e-5 容差判定
    assert!(at_max_world_zoom(4.0 - 3.5e-5, 4.0));
    assert!(!at_max_world_zoom(4.0 - 5.0e-5, 4.0));

    // 小缩放值（< 1.0）按 1.0 * 1e-5 容差判定
    assert!(at_max_world_zoom(0.5 - 0.9e-5, 0.5));
    assert!(!at_max_world_zoom(0.5 - 2.0e-5, 0.5));

    // 非法或非有限输入一律返回 false
    assert!(!at_max_world_zoom(0.0, 0.0));
    assert!(!at_max_world_zoom(-1.0, -1.0));
    assert!(!at_max_world_zoom(4.0, -4.0));
    assert!(!at_max_world_zoom(f32::NAN, 4.0));
    assert!(!at_max_world_zoom(4.0, f32::NAN));
    assert!(!at_max_world_zoom(f32::INFINITY, 4.0));
    assert!(!at_max_world_zoom(4.0, f32::INFINITY));
    assert!(!at_max_world_zoom(f32::NEG_INFINITY, 4.0));
}

#[test]
fn map_01_should_enter_interior_before_zoom_gate() {
    // 大地图 + 达到最大缩放（含容差内）+ 收到新向上滚轮 -> 进入室内
    assert!(should_enter_interior_before_zoom(false, 4.0, 4.0, true));
    assert!(should_enter_interior_before_zoom(false, 4.0 - 2.0e-5, 4.0, true));

    // 任一前置条件不满足 -> 不进入
    assert!(!should_enter_interior_before_zoom(true, 4.0, 4.0, true));
    assert!(!should_enter_interior_before_zoom(false, 4.0, 4.0, false));
    assert!(!should_enter_interior_before_zoom(false, 3.5, 4.0, true));
    assert!(!should_enter_interior_before_zoom(false, f32::NAN, 4.0, true));
    assert!(!should_enter_interior_before_zoom(false, 4.0, 0.0, true));
}

#[test]
fn map_01_should_enter_interior_after_zoom_gate() {
    // 快速连滚多格顶到最大缩放且剩余 >= 0.5 格 -> 进入室内
    assert!(should_enter_interior_after_zoom(false, 4.0, 4.0, 0.25, 0.5));
    assert!(should_enter_interior_after_zoom(false, 4.0 - 2.0e-5, 4.0, 0.5, 1.5));

    // 单格缓动刚抵上限且剩余 < 0.5 格 -> 稳稳停在大地图最大缩放，不误进室内
    assert!(!should_enter_interior_after_zoom(false, 4.0, 4.0, 0.25, 0.49));
    assert!(!should_enter_interior_after_zoom(false, 4.0, 4.0, 0.25, 0.0));

    // 已在室内、非正向步进、未达最大缩放或非有限参数 -> 不进入
    assert!(!should_enter_interior_after_zoom(true, 4.0, 4.0, 0.25, 1.0));
    assert!(!should_enter_interior_after_zoom(false, 4.0, 4.0, 0.0, 1.0));
    assert!(!should_enter_interior_after_zoom(false, 4.0, 4.0, -0.25, 1.0));
    assert!(!should_enter_interior_after_zoom(false, 3.5, 4.0, 0.25, 1.0));
    assert!(!should_enter_interior_after_zoom(false, 4.0, 4.0, f32::NAN, 1.0));
    assert!(!should_enter_interior_after_zoom(false, 4.0, 4.0, f32::INFINITY, 1.0));
    assert!(!should_enter_interior_after_zoom(false, 4.0, 4.0, 0.25, f32::NAN));
    assert!(!should_enter_interior_after_zoom(false, 4.0, 4.0, 0.25, f32::INFINITY));
}
