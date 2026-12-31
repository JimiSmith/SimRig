//! What the rims' buttons are.

/// The VRS R295's, by HID button number, from the "Buttons mapping" drawing of its manual (v2.1).
/// Each rotary has a mode, set in VRS One: a button per position, or two for the direction (its 7th
/// and 8th). Short, to fit the button tiles: L, C and R are sides.
pub const VRS_R295: &[(u16, &str)] = &[
    (1, "Left shifter"),
    (2, "Right shifter"),
    (3, "Push 1"),
    (4, "Push 2"),
    (5, "Push 3"),
    (6, "Push 4"),
    (7, "Push 5"),
    (8, "Push 6"),
    (9, "Push 7"),
    (10, "Push 8"),
    (11, "Push 9"),
    (12, "Push 10"),
    (13, "Funky L push"),
    (14, "Funky L ccw"),
    (15, "Funky L cw"),
    (16, "Funky L up"),
    (17, "Funky L down"),
    (18, "Funky L left"),
    (19, "Funky L right"),
    (20, "Funky R push"),
    (21, "Funky R ccw"),
    (22, "Funky R cw"),
    (23, "Funky R up"),
    (24, "Funky R down"),
    (25, "Funky R left"),
    (26, "Funky R right"),
    (27, "Thumb L1 right"),
    (28, "Thumb L1 left"),
    (29, "Thumb L2 down"),
    (30, "Thumb L2 up"),
    (31, "Thumb R1 right"),
    (32, "Thumb R1 left"),
    (33, "Thumb R2 up"),
    (34, "Thumb R2 down"),
    (35, "Rotary L 1"),
    (36, "Rotary L 2"),
    (37, "Rotary L 3"),
    (38, "Rotary L 4"),
    (39, "Rotary L 5"),
    (40, "Rotary L 6"),
    (41, "Rotary L 7/ccw"),
    (42, "Rotary L 8/cw"),
    (43, "Rotary L 9"),
    (44, "Rotary L 10"),
    (45, "Rotary L 11"),
    (46, "Rotary L 12"),
    (47, "Rotary C 1"),
    (48, "Rotary C 2"),
    (49, "Rotary C 3"),
    (50, "Rotary C 4"),
    (51, "Rotary C 5"),
    (52, "Rotary C 6"),
    (53, "Rotary C 7/ccw"),
    (54, "Rotary C 8/cw"),
    (55, "Rotary C 9"),
    (56, "Rotary C 10"),
    (57, "Rotary C 11"),
    (58, "Rotary C 12"),
    (59, "Rotary R 1"),
    (60, "Rotary R 2"),
    (61, "Rotary R 3"),
    (62, "Rotary R 4"),
    (63, "Rotary R 5"),
    (64, "Rotary R 6"),
    (65, "Rotary R 7/ccw"),
    (66, "Rotary R 8/cw"),
    (67, "Rotary R 9"),
    (68, "Rotary R 10"),
    (69, "Rotary R 11"),
    (70, "Rotary R 12"),
];

const BTN_JOYSTICK: u16 = 0x120;
const BTN_TRIGGER_HAPPY: u16 = 0x2c0;

/// The code the kernel's generic driver gives HID button `number` (from 1) of a joystick.
fn code(number: u16) -> u16 {
    match number {
        ..=16 => BTN_JOYSTICK + number - 1,
        _ => BTN_TRIGGER_HAPPY + number - 17,
    }
}

/// The names by code.
pub fn labels(names: &[(u16, &'static str)]) -> Vec<(u16, &'static str)> {
    names.iter().map(|&(n, name)| (code(n), name)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_kernels_mapping() {
        assert_eq!(code(1), 0x120);
        assert_eq!(code(16), 0x12f);
        assert_eq!(code(17), 0x2c0);
        assert_eq!(code(70), 0x2f5);
    }

    #[test]
    fn every_r295_button_is_named_once() {
        let numbers: Vec<u16> = VRS_R295.iter().map(|(n, _)| *n).collect();
        assert_eq!(numbers, (1..=70).collect::<Vec<u16>>());
        let names: std::collections::BTreeSet<&str> = VRS_R295.iter().map(|(_, n)| *n).collect();
        assert_eq!(names.len(), VRS_R295.len());
    }

    #[test]
    fn the_r295_rotaries_have_the_same_names_but_for_the_side() {
        let positions = |side: &str| -> Vec<&str> {
            let prefix = format!("Rotary {side} ");
            VRS_R295
                .iter()
                .filter_map(|(_, name)| name.strip_prefix(&prefix))
                .collect()
        };
        assert_eq!(positions("L").len(), 12);
        assert_eq!(positions("C"), positions("L"));
        assert_eq!(positions("R"), positions("L"));
    }
}
