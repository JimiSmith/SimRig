//! The settings of a VRS base that SimRig shows, with the ranges of firmware 1.27.

use simrig_plugin_sdk::prelude::*;

use crate::control::BaseState;
use crate::profile::{Field, Profile, Version};

/// The firmware the settings and their ranges were read from.
const TESTED_FIRMWARE: Version = Version {
    major: 1,
    minor: 27,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Place {
    Standard(WheelBaseParam),
    Custom {
        id: &'static str,
        label: &'static str,
        group: &'static str,
        help: &'static str,
    },
}

/// One option of a setting: its number on the base, its id and its label.
type Choice = (u32, &'static str, &'static str);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Values {
    Number {
        min: u32,
        max: u32,
        step: u32,
        unit: &'static str,
    },
    Switch,
    Choice(&'static [Choice]),
}

/// How the base filters the forces of the game.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum FilterMode {
    Legacy = 0,
    Basic = 1,
    Advanced = 2,
}

impl FilterMode {
    const CHOICES: &'static [Choice] = &[
        (Self::Legacy as u32, "legacy", "Legacy"),
        (Self::Basic as u32, "basic", "Basic"),
        (Self::Advanced as u32, "advanced", "Advanced"),
    ];
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Setting {
    pub field: Field,
    pub place: Place,
    pub values: Values,
    /// The filter mode that uses the setting. `None`: every mode does.
    pub filter_mode: Option<FilterMode>,
}

/// Where the base takes an effect from.
const SOURCES: Values = Values::Choice(&[
    (0, "base", "Base"),
    (1, "game", "Game"),
    (2, "both", "Both"),
]);

const fn number(min: u32, max: u32, step: u32, unit: &'static str) -> Values {
    Values::Number {
        min,
        max,
        step,
        unit,
    }
}

const PERCENT: Values = number(0, 100, 1, "%");
const ROTATION: Values = number(180, 2160, 10, "°");
const FREQUENCY: Values = number(5, 1000, 5, "Hz");

const fn standard(field: Field, param: WheelBaseParam, values: Values) -> Setting {
    Setting {
        field,
        place: Place::Standard(param),
        values,
        filter_mode: None,
    }
}

const fn custom(
    field: Field,
    group: &'static str,
    id: &'static str,
    label: &'static str,
    values: Values,
    help: &'static str,
) -> Setting {
    Setting {
        field,
        place: Place::Custom {
            id,
            label,
            group,
            help,
        },
        values,
        filter_mode: None,
    }
}

impl Setting {
    const fn only_in(self, mode: FilterMode) -> Self {
        Self {
            filter_mode: Some(mode),
            ..self
        }
    }
}

const END_STOPS: &str = "End stops";
const FORCES: &str = "Force feedback";
const FILTER: &str = "Force feedback filter";
const FEEL: &str = "Wheel feel";

pub const SETTINGS: &[Setting] = &[
    standard(Field::RotationDegrees, WheelBaseParam::Rotation, ROTATION),
    standard(Field::FfbForce, WheelBaseParam::FfbStrength, PERCENT),
    standard(Field::Damping, WheelBaseParam::NaturalDamper, PERCENT),
    standard(Field::Friction, WheelBaseParam::NaturalFriction, PERCENT),
    standard(Field::Inertia, WheelBaseParam::NaturalInertia, PERCENT),
    custom(
        Field::EndStopMaxForce,
        END_STOPS,
        "end_stop_force",
        "End stop force",
        PERCENT,
        "The strongest force at the end of the rotation.",
    ),
    custom(
        Field::EndStopStiffness,
        END_STOPS,
        "end_stop_stiffness",
        "End stop stiffness",
        number(1, 5, 1, ""),
        "How sharp the end stop feels: 1 is the softest.",
    ),
    custom(
        Field::IsSoftEndStopEnabled,
        END_STOPS,
        "soft_end_stop",
        "Software end stop",
        Values::Switch,
        "Stops the wheel before the end of the rotation, with the same steering ratio.",
    ),
    custom(
        Field::SoftEndStopDegrees,
        END_STOPS,
        "soft_end_stop_rotation",
        "Software end stop rotation",
        ROTATION,
        "How far the wheel turns between the software end stops: never more than the rotation.",
    ),
    custom(
        Field::StaticForceReduction,
        FORCES,
        "static_force_reduction",
        "Static force reduction",
        number(0, 70, 1, "%"),
        "Weakens the forces that last, as in long corners, and keeps the short ones, as on curbs.",
    ),
    custom(
        Field::NonLinearity,
        FORCES,
        "non_linearity",
        "Non-linearity",
        number(0, 10, 1, ""),
        "Makes weak forces stronger and compresses strong ones: 0 keeps the forces of the game.",
    ),
    custom(
        Field::FilterMode,
        FILTER,
        "filter_mode",
        "Filter mode",
        Values::Choice(FilterMode::CHOICES),
        "How the base smooths the forces of the game. Legacy and Advanced have their own settings.",
    ),
    custom(
        Field::Smoothing,
        FILTER,
        "smoothing",
        "Smoothing",
        number(0, 10, 1, ""),
        "0 is off, 1 to 4 the original filters, 5 and 6 the responsive ones, 7 the optimal one, \
         8 to 10 the soft ones.",
    )
    .only_in(FilterMode::Legacy),
    custom(
        Field::SlewRate,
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
    .only_in(FilterMode::Legacy),
    custom(
        Field::MotorSlewRate,
        FILTER,
        "motor_slew_rate",
        "Motor slew rate",
        number(30, 100, 1, "%"),
        "How fast the motor reacts. Above 90% it can hiss and vibrate slightly.",
    )
    .only_in(FilterMode::Advanced),
    custom(
        Field::SoftwareSlewRate,
        FILTER,
        "software_slew_rate",
        "Software slew rate",
        number(1, 100, 1, "%"),
        "Limits how fast the force can change, against harsh spikes: 100% is no limit.",
    )
    .only_in(FilterMode::Advanced),
    custom(
        Field::PredictionLevel,
        FILTER,
        "prediction_level",
        "Prediction level",
        PERCENT,
        "Predicts the force to reduce the delay: 0% is off, and high levels can add jolts.",
    )
    .only_in(FilterMode::Advanced),
    custom(
        Field::PredictionPeakDamp,
        FILTER,
        "prediction_peak_damping",
        "Prediction peak damping",
        PERCENT,
        "Reduces the jolts of a high prediction level.",
    )
    .only_in(FilterMode::Advanced),
    custom(
        Field::StepBandStartFreq,
        FILTER,
        "step_band_start",
        "Step band start",
        FREQUENCY,
        "The step band damping weakens the vibrations above this frequency: 1000 Hz is off.",
    )
    .only_in(FilterMode::Advanced),
    custom(
        Field::StepBandDamping,
        FILTER,
        "step_band_damping",
        "Step band damping",
        number(0, 40, 1, "dB"),
        "How much the vibrations above the start frequency are weakened.",
    )
    .only_in(FilterMode::Advanced),
    custom(
        Field::LowPassCutoffFreq,
        FILTER,
        "low_pass_cutoff",
        "Low pass cutoff",
        FREQUENCY,
        "Removes the vibrations above this frequency, and adds delay: 1000 Hz is off.",
    )
    .only_in(FilterMode::Advanced),
    custom(
        Field::Spring,
        FEEL,
        "centering_spring",
        "Centering spring",
        PERCENT,
        "Pulls the wheel back to the center, for games without force feedback.",
    ),
    custom(
        Field::SpringOverride,
        FEEL,
        "spring_source",
        "Spring from",
        SOURCES,
        "Uses the centering spring set here, the spring effects of the game, or both.",
    ),
    custom(
        Field::DampingOverride,
        FEEL,
        "damper_source",
        "Damper from",
        SOURCES,
        "Uses the natural damper set here, the damper effects of the game, or both.",
    ),
    custom(
        Field::FrictionOverride,
        FEEL,
        "friction_source",
        "Friction from",
        SOURCES,
        "Uses the natural friction set here, the friction effects of the game, or both.",
    ),
    custom(
        Field::InertiaOverride,
        FEEL,
        "inertia_source",
        "Inertia from",
        SOURCES,
        "Uses the natural inertia set here, the inertia effects of the game, or both.",
    ),
];

pub fn find_standard_setting(param: WheelBaseParam) -> Option<&'static Setting> {
    SETTINGS.iter().find(|s| s.place == Place::Standard(param))
}

pub fn find_custom_setting(custom_id: &str) -> Option<&'static Setting> {
    SETTINGS
        .iter()
        .find(|s| matches!(s.place, Place::Custom { id, .. } if id == custom_id))
}

/// The number of the filter mode in use. A firmware without modes has the legacy filter only.
fn get_filter_mode(profile: &Profile) -> u32 {
    profile
        .get(Field::FilterMode)
        .unwrap_or(FilterMode::Legacy as u32)
}

impl Values {
    fn spec(&self, current: u32) -> ParamSpec {
        match *self {
            Values::Number { min, max, step, .. } => ParamSpec::float(
                f64::from(current.clamp(min, max)),
                f64::from(min),
                f64::from(max),
                f64::from(step),
            ),
            Values::Switch => ParamSpec::bool(current != 0),
            Values::Choice(choices) => {
                let options: Vec<(&str, &str)> = choices.iter().map(|c| (c.1, c.2)).collect();
                let id = choices.iter().find(|c| c.0 == current).map_or("", |c| c.1);
                ParamSpec::choice(id, &options)
            }
        }
    }

    /// The number on the base for a value of SimRig.
    fn to_raw(self, value: &Value) -> Result<u32> {
        let raw = match (self, value) {
            (Values::Switch, Value::Bool(on)) => Some(u32::from(*on)),
            (Values::Choice(choices), Value::Choice(id)) => {
                choices.iter().find(|c| c.1 == id).map(|c| c.0)
            }
            (Values::Number { min, max, .. }, value) => value
                .as_f64()
                .map(|number| number.round())
                .filter(|number| (f64::from(min)..=f64::from(max)).contains(number))
                .map(|number| number as u32),
            _ => None,
        };
        raw.ok_or_else(|| Error::InvalidValue(format!("the base does not take '{value}'")))
    }
}

impl Setting {
    pub fn to_raw(&self, value: &Value) -> Result<u32> {
        self.values.to_raw(value)
    }

    pub fn spec(&self, state: std::result::Result<&BaseState, Unsupported>) -> Support<ParamSpec> {
        let state = match state {
            Ok(state) => state,
            Err(unsupported) => return Support::Unsupported(unsupported),
        };
        let Some(current) = state.profile.get(self.field) else {
            return Support::Unsupported(
                Unsupported::new(Reason::NotInHardware)
                    .with_detail("The firmware of the base does not have this setting."),
            );
        };
        if let Some(mode) = self.filter_mode
            && mode as u32 != get_filter_mode(&state.profile)
        {
            let id = FilterMode::CHOICES[mode as usize].1;
            return Support::depends_on("the filter mode", Value::Choice(id.into()));
        }
        let spec = self.values.spec(current).persistent();
        Support::Supported(if state.versions.firmware == TESTED_FIRMWARE {
            spec
        } else {
            spec.with_caveat(Caveat::unverified().with_detail(format!(
                "Tried with firmware {TESTED_FIRMWARE} only, and this base has {}.",
                state.versions.firmware
            )))
        })
    }

    /// As a custom parameter, for a [`Place::Custom`] setting.
    pub fn custom_param(
        &self,
        state: std::result::Result<&BaseState, Unsupported>,
        order: i32,
    ) -> Option<CustomParam> {
        let Place::Custom {
            id,
            label,
            group,
            help,
        } = self.place
        else {
            return None;
        };
        // An unsupported one still shows what the base has, if it can be read.
        let current = state.as_ref().ok().and_then(|s| s.profile.get(self.field));
        let shown = self.values.spec(current.unwrap_or(0));
        let mut param = CustomParam::new(id, label, shown.ty, shown.value)
            .group(group)
            .help(help)
            .order(order)
            .persistent();
        if let Values::Number { unit, .. } = self.values
            && !unit.is_empty()
        {
            param = param.unit(unit);
        }
        Some(match self.spec(state) {
            Support::Supported(spec) => param.caveat(spec.caveat),
            Support::Unsupported(u) => param.availability(Support::Unsupported(u)),
        })
    }
}

/// The limit of the motor: shown, never set. The app hides the value of a parameter that cannot be
/// set, so the reason tells it.
pub fn torque_limit_param(state: &BaseState, order: i32) -> Option<CustomParam> {
    let limit = state.profile.torque_limit_nm()?;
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

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn every_setting_has_its_own_field_and_id() {
        let fields: BTreeSet<u32> = SETTINGS.iter().map(|s| s.field as u32).collect();
        assert_eq!(fields.len(), SETTINGS.len());
        let ids: BTreeSet<String> = SETTINGS
            .iter()
            .map(|s| match s.place {
                Place::Standard(param) => format!("{param:?}"),
                Place::Custom { id, .. } => id.into(),
            })
            .collect();
        assert_eq!(ids.len(), SETTINGS.len());
    }

    #[test]
    fn the_modes_are_listed_by_their_number() {
        for (index, choice) in FilterMode::CHOICES.iter().enumerate() {
            assert_eq!(choice.0 as usize, index);
        }
    }

    /// What SimRig shows for a number of the base, it writes back as the same number.
    #[test]
    fn values_go_both_ways() {
        for setting in SETTINGS {
            let numbers: Vec<u32> = match setting.values {
                Values::Number { min, max, .. } => vec![min, max],
                Values::Switch => vec![0, 1],
                Values::Choice(choices) => choices.iter().map(|c| c.0).collect(),
            };
            for number in numbers {
                let shown = setting.values.spec(number).value;
                assert_eq!(setting.to_raw(&shown).unwrap(), number, "{setting:?}");
            }
        }
    }

    #[test]
    fn a_value_out_of_range_is_refused() {
        let rotation = find_standard_setting(WheelBaseParam::Rotation).unwrap();
        for degrees in [179.0, 2161.0, -1.0, f64::NAN] {
            assert!(
                rotation.to_raw(&Value::Float(degrees)).is_err(),
                "{degrees}"
            );
        }
        let mode = find_custom_setting("filter_mode").unwrap();
        assert!(mode.to_raw(&Value::Choice("other".into())).is_err());
        assert!(mode.to_raw(&Value::Float(1.0)).is_err());
    }
}
