//! The settings of the R295 rim, with the ranges of firmware 1.9. Its left clutch paddle is the X
//! axis, and its right one Y.

use simrig_plugin_sdk::prelude::*;

use crate::profile::{Field, Version};
use crate::settings::{
    Choice, Limit, Need, PERCENT, Place, Schema, Setting, Values, custom, number, standard,
};

pub const PRODUCT: u16 = 0xa44c;

pub const X_TOP_DEADZONE: Field = Field::new(2);
pub const Y_TOP_DEADZONE: Field = Field::new(3);
pub const X_BOTTOM_DEADZONE: Field = Field::new(4);
pub const Y_BOTTOM_DEADZONE: Field = Field::new(5);
pub const ANALOG_INPUT_MODE: Field = Field::new(6);
pub const MASTER_CLUTCH: Field = Field::new(7);
pub const CLUTCH_BITE_POINT: Field = Field::new(8);
pub const ROTARY_SWITCH_MODE_LEFT: Field = Field::new(9);
pub const ROTARY_SWITCH_MODE_RIGHT: Field = Field::new(10);
pub const ENCODER_PULSE_WIDTH: Field = Field::new(11);
pub const SHIFTERS_ATTACK_POINT: Field = Field::new(12);
pub const SHIFTERS_HYSTERESIS: Field = Field::new(13);
pub const ROTARY_SWITCH_MODE_CENTER: Field = Field::new(16);
pub const ALT_KEY_1: Field = Field::new(17);
pub const ALT_KEY_2: Field = Field::new(18);

const TESTED_FIRMWARE: Version = Version { major: 1, minor: 9 };

pub const SCHEMA: Schema = Schema {
    product: PRODUCT,
    noun: "rim",
    restart: "Disconnect it and connect it again",
    tested_firmware: TESTED_FIRMWARE,
    // VRS One reads no settings from an older one.
    oldest_firmware: Some(TESTED_FIRMWARE),
    settings: SETTINGS,
    // The hysteresis is half above the attack point and half below it.
    limit: Limit {
        field: SHIFTERS_ATTACK_POINT,
        by: SHIFTERS_HYSTERESIS,
        range: |hysteresis| {
            let half = hysteresis.div_ceil(2);
            half..=100u32.saturating_sub(half)
        },
    },
};

const DUAL_CLUTCH: Choice = (0, "dual", "Dual clutch");
pub const INDEPENDENT_CLUTCHES: Choice = (1, "independent", "Independent clutches");

const DEADZONE: Values = number(5, 49, 1, "%");
const ROTARY_MODES: Values = Values::Choice(&[
    (0, "encoder", "Encoder"),
    (1, "positions", "12 positions"),
    (2, "pulsed_positions", "Pulsed"),
]);
/// The rim takes only the push buttons of its left half for the first alt button, and those of its
/// right half for the second. It counts its buttons from 0, the shifters first.
const ALT_BUTTON_1: Values = Values::Choice(&[
    (0, "off", "Off"),
    (2, "push_left_1", "Push L1"),
    (3, "push_left_2", "Push L2"),
    (4, "push_left_3", "Push L3"),
    (5, "push_left_4", "Push L4"),
    (6, "push_left_5", "Push L5"),
]);
const ALT_BUTTON_2: Values = Values::Choice(&[
    (0, "off", "Off"),
    (7, "push_right_1", "Push R1"),
    (8, "push_right_2", "Push R2"),
    (9, "push_right_3", "Push R3"),
    (10, "push_right_4", "Push R4"),
    (11, "push_right_5", "Push R5"),
]);

const PADDLES: &str = "Clutch paddles";
const SHIFTERS: &str = "Shifters";
const ROTARIES: &str = "Rotary switches";
const BUTTONS: &str = "Buttons";

const TOP_DEADZONE_HELP: &str =
    "How far before the end of its travel the paddle counts as fully pulled.";
const BOTTOM_DEADZONE_HELP: &str = "How far the paddle moves before the clutch does.";
const ROTARY_HELP: &str = "Encoder gives one input per direction. 12 positions holds the input of \
                           the position, and pulsed gives it for a moment.";
const ALT_BUTTON_HELP: &str = "A button that gives no input itself, but changes what the others give \
                               while it is held, for up to 128 inputs.";
const ALT_BUTTON_CAVEAT: &str = "Linux gives games 80 of the 128 inputs, so some may not work.";

const SETTINGS: &[Setting] = &[
    standard(
        ANALOG_INPUT_MODE,
        Place::Rim(SteeringWheelParam::AnalogPaddleMode),
        Values::Choice(&[DUAL_CLUTCH, INDEPENDENT_CLUTCHES]),
    ),
    custom(
        MASTER_CLUTCH,
        PADDLES,
        "master_clutch",
        "Master clutch",
        Values::Choice(&[(0, "left", "Left"), (1, "right", "Right")]),
        "The paddle that uses the whole travel of a dual clutch. The other one stops at the bite \
         point.",
    ),
    custom(
        CLUTCH_BITE_POINT,
        PADDLES,
        "clutch_bite_point",
        "Clutch bite point",
        PERCENT,
        "How far the second paddle presses a dual clutch when it is fully pulled: at a start, \
         release the master clutch first.",
    )
    .with_need(Need {
        field: ANALOG_INPUT_MODE,
        what: "the analog paddle mode",
        choice: DUAL_CLUTCH,
    }),
    custom(
        X_TOP_DEADZONE,
        PADDLES,
        "left_top_deadzone",
        "Left top dead zone",
        DEADZONE,
        TOP_DEADZONE_HELP,
    ),
    custom(
        X_BOTTOM_DEADZONE,
        PADDLES,
        "left_bottom_deadzone",
        "Left bottom dead zone",
        DEADZONE,
        BOTTOM_DEADZONE_HELP,
    ),
    custom(
        Y_TOP_DEADZONE,
        PADDLES,
        "right_top_deadzone",
        "Right top dead zone",
        DEADZONE,
        TOP_DEADZONE_HELP,
    ),
    custom(
        Y_BOTTOM_DEADZONE,
        PADDLES,
        "right_bottom_deadzone",
        "Right bottom dead zone",
        DEADZONE,
        BOTTOM_DEADZONE_HELP,
    ),
    custom(
        SHIFTERS_ATTACK_POINT,
        SHIFTERS,
        "shifter_attack_point",
        "Attack point",
        PERCENT,
        "How far a shifter is pulled to shift. The rim keeps it half the hysteresis away from both \
         ends.",
    ),
    custom(
        SHIFTERS_HYSTERESIS,
        SHIFTERS,
        "shifter_hysteresis",
        "Hysteresis",
        number(10, 40, 1, "%"),
        "How far a shifter goes back before it can shift again: half of it is above the attack \
         point, and half below.",
    ),
    custom(
        ROTARY_SWITCH_MODE_LEFT,
        ROTARIES,
        "left_rotary_mode",
        "Left rotary",
        ROTARY_MODES,
        ROTARY_HELP,
    ),
    custom(
        ROTARY_SWITCH_MODE_CENTER,
        ROTARIES,
        "center_rotary_mode",
        "Center rotary",
        ROTARY_MODES,
        ROTARY_HELP,
    ),
    custom(
        ROTARY_SWITCH_MODE_RIGHT,
        ROTARIES,
        "right_rotary_mode",
        "Right rotary",
        ROTARY_MODES,
        ROTARY_HELP,
    ),
    custom(
        ENCODER_PULSE_WIDTH,
        ROTARIES,
        "encoder_pulse_width",
        "Encoder pulse width",
        Values::Choice(&[
            (0, "22.5", "22.5 ms"),
            (1, "30", "30 ms"),
            (2, "60", "60 ms"),
            (3, "90", "90 ms"),
            (4, "120", "120 ms"),
            (5, "150", "150 ms"),
            (6, "180", "180 ms"),
            (7, "210", "210 ms"),
        ]),
        "How long an encoder or a pulsed position holds its input. A game can miss a short one.",
    ),
    custom(
        ALT_KEY_1,
        BUTTONS,
        "alt_button_1",
        "Alt button 1",
        ALT_BUTTON_1,
        ALT_BUTTON_HELP,
    )
    .with_caveat(ALT_BUTTON_CAVEAT),
    custom(
        ALT_KEY_2,
        BUTTONS,
        "alt_button_2",
        "Alt button 2",
        ALT_BUTTON_2,
        ALT_BUTTON_HELP,
    )
    .with_caveat(ALT_BUTTON_CAVEAT),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buttons::R295;

    /// The rim counts from 0, and the names from 1.
    #[test]
    fn an_alt_button_has_the_name_of_its_input() {
        for values in [ALT_BUTTON_1, ALT_BUTTON_2] {
            let Values::Choice(choices) = values else {
                panic!("{values:?}")
            };
            for (number, _, label) in &choices[1..] {
                let button = R295.iter().find(|b| u32::from(b.0) == number + 1);
                assert_eq!(button.unwrap().1, *label);
            }
        }
    }
}
