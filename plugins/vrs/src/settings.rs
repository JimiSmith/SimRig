//! The settings of a VRS device as the app shows them. Each kind of device has its own schema
//! (`base.rs`, `rim.rs`).

use std::ops::RangeInclusive;

use simrig_plugin_sdk::prelude::*;

use crate::control::DeviceState;
use crate::profile::{Field, Profile, Version, Versions};

/// What SimRig knows of the settings of one kind of device.
pub struct Schema {
    /// The product id of the device.
    pub product: u16,
    /// What the texts for the user call the device.
    pub noun: &'static str,
    /// How the user takes the power of the device away for a moment.
    pub restart: &'static str,
    /// The firmware the settings and their ranges were read from.
    pub tested_firmware: Version,
    /// An older one has no settings, if known.
    pub oldest_firmware: Option<Version>,
    pub settings: &'static [Setting],
    pub limit: Limit,
}

/// A setting that the device keeps inside a range, which another setting gives. The device moves
/// the value into the range by itself, and never back.
pub struct Limit {
    pub field: Field,
    pub by: Field,
    pub range: fn(u32) -> RangeInclusive<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Place {
    Base(WheelBaseParam),
    Rim(SteeringWheelParam),
    Custom {
        id: &'static str,
        label: &'static str,
        group: &'static str,
        help: &'static str,
    },
}

/// One option of a setting: its number on the device, its id and its label.
pub type Choice = (u32, &'static str, &'static str);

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

/// The choice in another setting without which a setting does nothing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Need {
    pub field: Field,
    /// What the texts for the user call the other setting.
    pub what: &'static str,
    pub choice: Choice,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Setting {
    pub field: Field,
    pub place: Place,
    pub values: Values,
    pub need: Option<Need>,
    /// The part of it that does not work.
    pub caveat: Option<&'static str>,
}

pub const PERCENT: Values = number(0, 100, 1, "%");

pub const fn number(min: u32, max: u32, step: u32, unit: &'static str) -> Values {
    Values::Number {
        min,
        max,
        step,
        unit,
    }
}

pub const fn standard(field: Field, place: Place, values: Values) -> Setting {
    Setting {
        field,
        place,
        values,
        need: None,
        caveat: None,
    }
}

pub const fn custom(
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
        need: None,
        caveat: None,
    }
}

impl Schema {
    /// What the user reads on a firmware that SimRig was not tried with.
    pub fn describe_untested(&self, versions: &Versions) -> Option<String> {
        (versions.firmware != self.tested_firmware).then(|| {
            format!(
                "Tried with firmware {} only, and this {} has {}.",
                self.tested_firmware, self.noun, versions.firmware
            )
        })
    }

    pub fn find_setting(&self, place: Place) -> Option<&'static Setting> {
        self.settings.iter().find(|s| s.place == place)
    }

    pub fn find_custom_setting(&self, custom_id: &str) -> Option<&'static Setting> {
        self.settings
            .iter()
            .find(|s| matches!(s.place, Place::Custom { id, .. } if id == custom_id))
    }
}

impl Limit {
    /// The value that the limited setting gets in a profile when it is set to `value`.
    pub fn limit(&self, profile: &Profile, value: u32) -> u32 {
        let range = profile.get(self.by).map(self.range);
        range.map_or(value, |range| value.max(*range.start()).min(*range.end()))
    }

    /// The profile as the device keeps it.
    pub fn apply(&self, profile: &Profile) -> Profile {
        let value = profile.get(self.field);
        let limited = value.map(|value| self.limit(profile, value));
        // A value inside the range keeps its decimals.
        limited
            .filter(|_| limited != value)
            .and_then(|value| profile.with(self.field, value))
            .unwrap_or_else(|| profile.clone())
    }
}

impl Values {
    pub fn spec(&self, current: u32) -> ParamSpec {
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

    /// The number on the device for a value of SimRig.
    pub fn to_raw(self, value: &Value) -> Result<u32> {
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
        raw.ok_or_else(|| Error::InvalidValue(format!("the device does not take '{value}'")))
    }
}

impl Setting {
    pub const fn with_need(self, need: Need) -> Self {
        Self {
            need: Some(need),
            ..self
        }
    }

    pub const fn with_caveat(self, caveat: &'static str) -> Self {
        Self {
            caveat: Some(caveat),
            ..self
        }
    }

    pub fn to_raw(&self, value: &Value) -> Result<u32> {
        self.values.to_raw(value)
    }

    pub fn spec(
        &self,
        schema: &Schema,
        state: std::result::Result<&DeviceState, Unsupported>,
    ) -> Support<ParamSpec> {
        let state = match state {
            Ok(state) => state,
            Err(unsupported) => return Support::Unsupported(unsupported),
        };
        let Some(current) = state.profile.get(self.field) else {
            return Support::not_in_hardware(format!(
                "The firmware of the {} does not have this setting.",
                schema.noun
            ));
        };
        // A firmware without the other setting has its first choice only.
        if let Some(need) = self.need
            && need.choice.0 != state.profile.get(need.field).unwrap_or(0)
        {
            return Support::depends_on(need.what, Value::Choice(need.choice.1.into()));
        }
        let spec = self.values.spec(current).persistent();
        let untested = schema.describe_untested(&state.versions);
        let caveat = match (self.caveat, untested) {
            (None, None) => return Support::Supported(spec),
            (Some(part), None) => Caveat::partial(part),
            (None, Some(untested)) => Caveat::unverified().with_detail(untested),
            (Some(part), Some(untested)) => {
                Caveat::unverified().with_detail(format!("{part} {untested}"))
            }
        };
        Support::Supported(spec.with_caveat(caveat))
    }

    /// As a custom parameter, for a [`Place::Custom`] setting.
    pub fn custom_param(
        &self,
        schema: &Schema,
        state: std::result::Result<&DeviceState, Unsupported>,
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
        // An unsupported one still shows what the device has, if it can be read.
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
        Some(match self.spec(schema, state) {
            Support::Supported(spec) => param.caveat(spec.caveat),
            Support::Unsupported(u) => param.availability(Support::Unsupported(u)),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::models::MODELS;

    fn schemas() -> impl Iterator<Item = (&'static Schema, u16)> {
        MODELS.iter().filter_map(|m| Some((m.schema?, m.pid)))
    }

    #[test]
    fn every_setting_has_its_own_field_and_id() {
        for (schema, product) in schemas() {
            assert_eq!(schema.product, product);
            let settings = schema.settings;
            let fields: BTreeSet<Field> = settings.iter().map(|s| s.field).collect();
            assert_eq!(fields.len(), settings.len());
            let ids: BTreeSet<String> = settings
                .iter()
                .map(|s| match s.place {
                    Place::Custom { id, .. } => id.into(),
                    place => format!("{place:?}"),
                })
                .collect();
            assert_eq!(ids.len(), settings.len());
            assert!(fields.contains(&schema.limit.field) && fields.contains(&schema.limit.by));
        }
    }

    /// A setting that needs a choice which is not there would never be available.
    #[test]
    fn every_need_is_a_choice_of_another_setting() {
        for (schema, _) in schemas() {
            for need in schema.settings.iter().filter_map(|s| s.need) {
                let other = schema.settings.iter().find(|s| s.field == need.field);
                let Values::Choice(choices) = other.unwrap().values else {
                    panic!("{need:?}")
                };
                assert!(choices.contains(&need.choice), "{need:?}");
            }
        }
    }

    /// What SimRig shows for a number of the device, it writes back as the same number.
    #[test]
    fn values_go_both_ways() {
        for setting in schemas().flat_map(|(schema, _)| schema.settings) {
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
        let rotation = number(180, 2160, 10, "°");
        for degrees in [179.0, 2161.0, -1.0, f64::NAN] {
            assert!(
                rotation.to_raw(&Value::Float(degrees)).is_err(),
                "{degrees}"
            );
        }
        let mode = Values::Choice(&[(0, "one", "One"), (1, "two", "Two")]);
        assert!(mode.to_raw(&Value::Choice("other".into())).is_err());
        assert!(mode.to_raw(&Value::Float(1.0)).is_err());
    }
}
