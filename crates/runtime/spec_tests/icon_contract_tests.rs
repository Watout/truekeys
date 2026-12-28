//! `specs/controls_custom.md` 第 2.5 节（`ICN-01`）黑盒契约测试套件。
//!
//! 覆盖规则编号：
//! - `ICN-01`：活跃 `layer:` 段中 `What::Key(spare)`（`F13..=F24`）虚拟键图标反查与非备用物理键防劫持

use crate::config::{key_code, Config};
use crate::icons::layer_key_for_action;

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

/// ICN-01 (契约 1): 活跃层直接绑定 `What::Action(n, _, v)`（`v > 0.0`）时返回对应按键，`v <= 0.0` 不命中。
#[test]
fn test_icn_01_direct_action_in_active_layer_requires_positive_value() {
    let cfg = parse_clean(
        r#"
[radio : -]
WheelUp = HUD_QUICK_SELECT_AUDIO_SELECTION_PREV
Mouse1 = tap:HUD_QUICK_SELECT_QUICK_USE_RDOWN
A = MOVE_LR*-1
S = MOVE_UD*0
D = MOVE_LR*0.5
"#,
    );

    assert_eq!(
        layer_key_for_action(&cfg, &["radio"], "HUD_QUICK_SELECT_AUDIO_SELECTION_PREV"),
        Some(vk("WheelUp")),
        "直接绑定正值 Action 时必须返回对应按键 WheelUp"
    );
    assert_eq!(
        layer_key_for_action(&cfg, &["radio"], "HUD_QUICK_SELECT_QUICK_USE_RDOWN"),
        Some(vk("Mouse1")),
        "tap: 正值 Action 绑定同样应返回对应按键 Mouse1"
    );
    assert_eq!(
        layer_key_for_action(&cfg, &["radio"], "MOVE_LR"),
        Some(vk("D")),
        "同一动作同时存在负值 (A: -1) 与正值 (D: 0.5) 时，v <= 0.0 不得命中，应命中正值键 D"
    );
    assert_eq!(
        layer_key_for_action(&cfg, &["radio"], "MOVE_UD"),
        None,
        "v == 0.0 的 Action 绑定不得命中，必须返回 None"
    );

    // 仅存在负值绑定时返回 None
    let neg_only_cfg = parse_clean(
        r#"
[pool_ball : -]
W = MINIGAME_POOL_REPOSITION_CUE_BALL_UD*-1
"#,
    );
    assert_eq!(
        layer_key_for_action(&neg_only_cfg, &["pool_ball"], "MINIGAME_POOL_REPOSITION_CUE_BALL_UD"),
        None,
        "仅存在 v < 0.0 绑定时必须返回 None"
    );
}

/// ICN-01 (契约 2): `[native]` 绑定到备用虚拟键 `F23`（`0x86`）及 `F13..=F24`（`0x7C..=0x87`）边界的动作，
/// 在 `layers = &["melee"]`（含 `Mouse1 = key:F23` 与 `R =`）下返回 `Some(Mouse1)`，
/// 同时覆盖无 `[foot] R = key:F23` 与有 `[foot] R = key:F23` 两种配置。
#[test]
fn test_icn_01_spare_virtual_key_f23_resolves_to_mouse1_in_melee_layer() {
    let f13 = vk("F13");
    let f23 = vk("F23");
    let f24 = vk("F24");
    assert_eq!(f13, 0x7C);
    assert_eq!(f23, 0x86);
    assert_eq!(f24, 0x87);

    let mouse1 = vk("Mouse1");

    // 覆盖两种配置形态：1) `[foot]` 中无 `R = key:F23`  2) `[foot]` 中有 `R = key:F23`
    for foot_r_line in ["", "R = key:F23"] {
        let ini = format!(
            r#"
[native]
R = RELOAD MELEE_FIRE MELEE_FIRE_HOLD_ON MELEE_GRAPPLE MELEE_GRAPPLE_HOLD_ON MELEE_GRAPPLE_AUTO_GRAB
F23 = MELEE_ATTACK MELEE_ATTACK_HOLD_ON MELEE_ATTACK_LIGHT MELEE_ATTACK_HEAVY MELEE_ATTACK_COMBO MELEE_GRAPPLE_ATTACK MELEE_GRAPPLE_ATTACK_HOLD_ON MELEE_GRAPPLE_ATTACK_LIGHT MELEE_GRAPPLE_ATTACK_HEAVY
F13 = FRONTEND_LB
F24 = TOGGLE_HOLSTER

[foot]
{foot_r_line}

[melee : -]
Mouse1 = key:F23
R =

[custom_spare : -]
Q = key:F13
X = key:F24
"#
        );
        let cfg = parse_clean(&ini);

        for action in [
            "MELEE_GRAPPLE_ATTACK",
            "MELEE_GRAPPLE_ATTACK_LIGHT",
            "MELEE_GRAPPLE_ATTACK_HEAVY",
            "MELEE_ATTACK",
            "MELEE_ATTACK_LIGHT",
            "MELEE_ATTACK_HEAVY",
        ] {
            assert_eq!(
                layer_key_for_action(&cfg, &["melee"], action),
                Some(mouse1),
                "配置 foot=`{foot_r_line}` 下，活跃 melee 层查询 `{action}` 必须反查 F23 并返回 Some(Mouse1)"
            );
        }

        // 同时验证 F13 (0x7C 下界) 与 F24 (0x87 上界) 均属于有效备用虚拟键范围
        assert_eq!(
            layer_key_for_action(&cfg, &["custom_spare"], "FRONTEND_LB"),
            Some(vk("Q")),
            "备用虚拟键下界 F13 (0x7C) 在活跃层中应反查返回 Some(Q)"
        );
        assert_eq!(
            layer_key_for_action(&cfg, &["custom_spare"], "TOGGLE_HOLSTER"),
            Some(vk("X")),
            "备用虚拟键上界 F24 (0x87) 在活跃层中应反查返回 Some(X)"
        );
    }
}

/// ICN-01 (契约 3): 当动作绑定在非备用物理键（如 `R = RELOAD`、`F12` 等不在 `0x7C..=0x87` 的键）上时，
/// 即便活跃层内存在 `key:R` / `key:G` / `key:F12` 别名，也不得误劫持返回（必须返回 `None`）。
#[test]
fn test_icn_01_non_spare_physical_key_alias_is_not_hijacked() {
    let f12 = vk("F12");
    assert_eq!(f12, 0x7B, "F12 (0x7B) 紧邻 F13 (0x7C) 下界之外");

    let cfg = parse_clean(
        r#"
[native]
R = RELOAD
G = VEH_HORN
Esc = FRONTEND_PAUSE
F12 = SAVE_REPLAY_CLIP

[talk : -]
Mouse3 = key:R
G = key:G
P = key:Esc
Y = key:F12
"#,
    );

    assert_eq!(
        layer_key_for_action(&cfg, &["talk"], "RELOAD"),
        None,
        "R (非 F13..=F24 备用键) 绑定的 RELOAD 不得被活跃层中的 `Mouse3 = key:R` 误劫持"
    );
    assert_eq!(
        layer_key_for_action(&cfg, &["talk"], "VEH_HORN"),
        None,
        "G (非备用物理键) 绑定的 VEH_HORN 不得被活跃层中的 `G = key:G` 误劫持"
    );
    assert_eq!(
        layer_key_for_action(&cfg, &["talk"], "FRONTEND_PAUSE"),
        None,
        "Esc (非备用物理键) 绑定的 FRONTEND_PAUSE 不得被活跃层中的 `P = key:Esc` 误劫持"
    );
    assert_eq!(
        layer_key_for_action(&cfg, &["talk"], "SAVE_REPLAY_CLIP"),
        None,
        "F12 (0x7B < 0x7C) 不属于 F13..=F24 备用虚拟键，不得被活跃层中的 `Y = key:F12` 反查命中"
    );
}

/// ICN-01 (契约 4): `layers` 为空（如持枪关闭 `[melee]` 层）或所有活跃层均未绑定该动作/备用虚拟键时，返回 `None`。
#[test]
fn test_icn_01_empty_or_unmatched_layers_return_none() {
    let cfg = parse_clean(
        r#"
[native]
F23 = MELEE_ATTACK MELEE_GRAPPLE_ATTACK MELEE_GRAPPLE_ATTACK_LIGHT
F21 = PICKUP

[foot]
R = key:F23

[melee : -]
Mouse1 = key:F23
R =

[radio : -]
WheelUp = HUD_QUICK_SELECT_AUDIO_SELECTION_PREV
"#,
    );

    // 1) layers 为空（持枪态 [melee] 层关闭）：即使 [melee] 有 Mouse1=key:F23、[foot] 有 R=key:F23，也必须返回 None
    assert_eq!(
        layer_key_for_action(&cfg, &[], "MELEE_GRAPPLE_ATTACK"),
        None,
        "layers 为空（持枪关闭 melee 层）时必须返回 None"
    );
    assert_eq!(
        layer_key_for_action(&cfg, &[], "HUD_QUICK_SELECT_AUDIO_SELECTION_PREV"),
        None,
        "layers 为空时直接 Action 查询亦必须返回 None"
    );

    // 2) 活跃层列表非空，但不包含绑定了 F23 的层（如仅激活 radio 或未知层名）
    assert_eq!(
        layer_key_for_action(&cfg, &["radio"], "MELEE_GRAPPLE_ATTACK"),
        None,
        "活跃层 radio 未引用 F23 时查询 MELEE_GRAPPLE_ATTACK 必须返回 None"
    );
    assert_eq!(
        layer_key_for_action(&cfg, &["nonexistent_layer"], "MELEE_ATTACK"),
        None,
        "不存在的层名必须安全返回 None"
    );

    // 3) 备用虚拟键 F21 存在 [native] 绑定，但没有任何活跃层引用 key:F21
    assert_eq!(
        layer_key_for_action(&cfg, &["melee", "radio"], "PICKUP"),
        None,
        "活跃层均未引用 F21 时查询 PICKUP 必须返回 None"
    );

    // 4) 完全未知的动作名
    assert_eq!(
        layer_key_for_action(&cfg, &["melee", "radio"], "UNKNOWN_ACTION_XYZ"),
        None
    );
}
