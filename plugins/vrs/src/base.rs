//! The settings of a VRS base, with the ranges of firmware 1.27.

use simrig_plugin_sdk::prelude::*;

use crate::control::DeviceState;
use crate::profile::{Field, Version};
use crate::settings::{
    Choice, Limit, Need, PERCENT, Place, Schema, Setting, Values, custom, number, standard,
};

/// The product id of the base.
pub const PRODUCT: u16 = 0xa355;

pub const ROTATION_DEGREES: Field = Field::new(3);
pub const FFB_FORCE: Field = Field::new(6);
pub const SMOOTHING: Field = Field::new(7);
pub const DAMPING: Field = Field::new(8);
pub const FRICTION: Field = Field::new(9);
pub const INERTIA: Field = Field::new(10);
pub const SPRING: Field = Field::new(11);
pub const DAMPING_OVERRIDE: Field = Field::new(12);
pub const FRICTION_OVERRIDE: Field = Field::new(13);
pub const INERTIA_OVERRIDE: Field = Field::new(14);
pub const SPRING_OVERRIDE: Field = Field::new(15);
pub const STATIC_FORCE_REDUCTION: Field = Field::new(17);
pub const NON_LINEARITY: Field = Field::new(18);
pub const SLEW_RATE: Field = Field::new(19);
pub const END_STOP_MAX_FORCE: Field = Field::new(20);
pub const END_STOP_STIFFNESS: Field = Field::new(21);
pub const SOFT_END_STOP_DEGREES: Field = Field::new(22);
pub const IS_SOFT_END_STOP_ENABLED: Field = Field::new(23);
pub const FILTER_MODE: Field = Field::new(30);
pub const MOTOR_SLEW_RATE: Field = Field::new(31);
pub const SOFTWARE_SLEW_RATE: Field = Field::new(32);
pub const PREDICTION_LEVEL: Field = Field::new(33);
pub const PREDICTION_PEAK_DAMP: Field = Field::new(34);
pub const STEP_BAND_START_FREQ: Field = Field::new(35);
pub const STEP_BAND_DAMPING: Field = Field::new(36);
pub const LOW_PASS_CUTOFF_FREQ: Field = Field::new(37);
/// The limit of the motor, in newton metres. SimRig never sets it.
pub const TORQUE_UPPER_BOUND: Field = Field::new(24);

pub const SCHEMA: Schema = Schema {
    product: PRODUCT,
    noun: "base",
    restart: "Switch it off and on",
    tested_firmware: Version {
        major: 1,
        minor: 27,
    },
    oldest_firmware: None,
    settings: SETTINGS,
    // The software end stop stays inside the rotation.
    limit: Limit {
        field: SOFT_END_STOP_DEGREES,
        by: ROTATION_DEGREES,
        range: |rotation| 0..=rotation,
    },
};

/// How the base filters the forces of the game.
const LEGACY: Choice = (0, "legacy", "Legacy");
const BASIC: Choice = (1, "basic", "Basic");
const ADVANCED: Choice = (2, "advanced", "Advanced");

const fn filter_mode(choice: Choice) -> Need {
    Need {
        field: FILTER_MODE,
        what: "the filter mode",
        choice,
    }
}

/// Where the base takes an effect from.
const SOURCES: Values = Values::Choice(&[
    (0, "base", "Base"),
    (1, "game", "Game"),
    (2, "both", "Both"),
]);
const ROTATION: Values = number(180, 2160, 10, "°");
const FREQUENCY: Values = number(5, 1000, 5, "Hz");

const END_STOPS: &str = "End stops";
const FORCES: &str = "Force feedback";
const FILTER: &str = "Force feedback filter";
const FEEL: &str = "Wheel feel";

const SETTINGS: &[Setting] = &[
    standard(
        ROTATION_DEGREES,
        Place::Base(WheelBaseParam::Rotation),
        ROTATION,
    ),
    standard(FFB_FORCE, Place::Base(WheelBaseParam::FfbStrength), PERCENT),
    standard(DAMPING, Place::Base(WheelBaseParam::NaturalDamper), PERCENT),
    standard(
        FRICTION,
        Place::Base(WheelBaseParam::NaturalFriction),
        PERCENT,
    ),
    standard(
        INERTIA,
        Place::Base(WheelBaseParam::NaturalInertia),
        PERCENT,
    ),
    custom(
        END_STOP_MAX_FORCE,
        END_STOPS,
        "end_stop_force",
        "End stop force",
        PERCENT,
        "The strongest force at the end of the rotation.",
    ),
    custom(
        END_STOP_STIFFNESS,
        END_STOPS,
        "end_stop_stiffness",
        "End stop stiffness",
        number(1, 5, 1, ""),
        "How sharp the end stop feels: 1 is the softest.",
    ),
    custom(
        IS_SOFT_END_STOP_ENABLED,
        END_STOPS,
        "soft_end_stop",
        "Software end stop",
        Values::Switch,
        "Stops the wheel before the end of the rotation, with the same steering ratio.",
    ),
    custom(
        SOFT_END_STOP_DEGREES,
        END_STOPS,
        "soft_end_stop_rotation",
        "Software end stop rotation",
        ROTATION,
        "How far the wheel turns between the software end stops: never more than the rotation.",
    ),
    custom(
        STATIC_FORCE_REDUCTION,
        FORCES,
        "static_force_reduction",
        "Static force reduction",
        number(0, 70, 1, "%"),
        "Weakens the forces that last, as in long corners, and keeps the short ones, as on curbs.",
    ),
    custom(
        NON_LINEARITY,
        FORCES,
        "non_linearity",
        "Non-linearity",
        number(0, 10, 1, ""),
        "Makes weak forces stronger and compresses strong ones: 0 keeps the forces of the game.",
    ),
    custom(
        FILTER_MODE,
        FILTER,
        "filter_mode",
        "Filter mode",
        Values::Choice(&[LEGACY, BASIC, ADVANCED]),
        "How the base smooths the forces of the game. Legacy and Advanced have their own settings.",
    ),
    custom(
        SMOOTHING,
        FILTER,
        "smoothing",
        "Smoothing",
        number(0, 10, 1, ""),
        "0 is off, 1 to 4 the original filters, 5 and 6 the responsive ones, 7 the optimal one, \
         8 to 10 the soft ones.",
    )
    .with_need(filter_mode(LEGACY)),
    custom(
        SLEW_RATE,
        FILTER,
        "slew_rate",
        "Slew rate",
        Values::Choice(&[
            (2, "quiet", "Quiet"),
            (1, "balanced", "Balanced"),
            (0, "performance", "Performance"),
            (3, "performance_plus", "Performance+"),
        ]),
        "How fast the wheel can accelerate. The faster ones are livelier and noisier.",
    )
    .with_need(filter_mode(LEGACY)),
    custom(
        MOTOR_SLEW_RATE,
        FILTER,
        "motor_slew_rate",
        "Motor slew rate",
        number(30, 100, 1, "%"),
        "How fast the motor reacts. Above 90% it can hiss and vibrate slightly.",
    )
    .with_need(filter_mode(ADVANCED)),
    custom(
        SOFTWARE_SLEW_RATE,
        FILTER,
        "software_slew_rate",
        "Software slew rate",
        number(1, 100, 1, "%"),
        "Limits how fast the force can change, against harsh spikes: 100% is no limit.",
    )
    .with_need(filter_mode(ADVANCED)),
    custom(
        PREDICTION_LEVEL,
        FILTER,
        "prediction_level",
        "Prediction level",
        PERCENT,
        "Predicts the force to reduce the delay: 0% is off, and high levels can add jolts.",
    )
    .with_need(filter_mode(ADVANCED)),
    custom(
        PREDICTION_PEAK_DAMP,
        FILTER,
        "prediction_peak_damping",
        "Prediction peak damping",
        PERCENT,
        "Reduces the jolts of a high prediction level.",
    )
    .with_need(filter_mode(ADVANCED)),
    custom(
        STEP_BAND_START_FREQ,
        FILTER,
        "step_band_start",
        "Step band start",
        FREQUENCY,
        "The step band damping weakens the vibrations above this frequency: 1000 Hz is off.",
    )
    .with_need(filter_mode(ADVANCED)),
    custom(
        STEP_BAND_DAMPING,
        FILTER,
        "step_band_damping",
        "Step band damping",
        number(0, 40, 1, "dB"),
        "How much the vibrations above the start frequency are weakened.",
    )
    .with_need(filter_mode(ADVANCED)),
    custom(
        LOW_PASS_CUTOFF_FREQ,
        FILTER,
        "low_pass_cutoff",
        "Low pass cutoff",
        FREQUENCY,
        "Removes the vibrations above this frequency, and adds delay: 1000 Hz is off.",
    )
    .with_need(filter_mode(ADVANCED)),
    custom(
        SPRING,
        FEEL,
        "centering_spring",
        "Centering spring",
        PERCENT,
        "Pulls the wheel back to the center, for games without force feedback.",
    ),
    custom(
        SPRING_OVERRIDE,
        FEEL,
        "spring_source",
        "Spring from",
        SOURCES,
        "Uses the centering spring set here, the spring effects of the game, or both.",
    ),
    custom(
        DAMPING_OVERRIDE,
        FEEL,
        "damper_source",
        "Damper from",
        SOURCES,
        "Uses the natural damper set here, the damper effects of the game, or both.",
    ),
    custom(
        FRICTION_OVERRIDE,
        FEEL,
        "friction_source",
        "Friction from",
        SOURCES,
        "Uses the natural friction set here, the friction effects of the game, or both.",
    ),
    custom(
        INERTIA_OVERRIDE,
        FEEL,
        "inertia_source",
        "Inertia from",
        SOURCES,
        "Uses the natural inertia set here, the inertia effects of the game, or both.",
    ),
];

/// The limit of the motor: shown, never set. The app hides the value of a parameter that cannot be
/// set, so the reason tells it.
pub fn torque_limit_param(state: &DeviceState, order: i32) -> Option<CustomParam> {
    let limit = state.profile.get(TORQUE_UPPER_BOUND)?;
    let shown = ParamSpec::float(f64::from(limit), 0.0, 20.0, 1.0);
    let reason = Unsupported::not_in_driver().with_detail(format!(
        "The base gives up to {limit} Nm, at a strength of 100%. VRS raises it with a code, in VRS \
         One."
    ));
    Some(
        CustomParam::new("torque_limit", "Torque limit", shown.ty, shown.value)
            .group(FORCES)
            .unit("Nm")
            .order(order)
            .availability(Support::Unsupported(reason)),
    )
}
