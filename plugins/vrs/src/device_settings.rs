//! The settings of one device, as the app sees them: what it said last, asked again when old.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use simrig_plugin_sdk::prelude::*;

use crate::control::{ActivationError, Control, ControlError, DeviceState, SimrigProfile};
use crate::profile::{Field, Profile, SIMRIG_PROFILE};
use crate::profile_setup;
use crate::protocol::Command;
use crate::settings::{Limit, Place, Schema, Setting};

/// One look at a component asks for every setting: they share one answer of the device.
const MAX_AGE: Duration = Duration::from_secs(2);
/// The app saves the changed settings one by one: saves closer than this are the same one.
const SAVE_GAP: Duration = Duration::from_secs(2);

type ControlResult<T> = std::result::Result<T, ControlError>;

/// How writing a profile to the memory of the device went, when the device can have it.
struct LastSave {
    at: Instant,
    profile: Profile,
    outcome: ControlResult<()>,
}

/// The device gets the profile of SimRig once: a profile chosen later in another program stays.
#[derive(Clone, Copy, PartialEq)]
enum Activation {
    Waiting,
    /// Also when the device did not take it.
    Done,
    /// The device stopped halfway, and gets nothing more until it is found again.
    Unfinished,
}

pub struct DeviceSettings {
    usb: PathBuf,
    schema: &'static Schema,
    control: Option<Control>,
    state: ControlResult<DeviceState>,
    asked_at: Instant,
    activation: Activation,
    /// The value that is meant for the limited setting, while the device has another one.
    meant: Option<u32>,
    last_save: Option<LastSave>,
}

impl DeviceSettings {
    pub fn new(usb: PathBuf, schema: &'static Schema) -> Self {
        let mut settings = Self {
            usb,
            schema,
            control: None,
            state: Err(ControlError::NoNode),
            asked_at: Instant::now(),
            activation: Activation::Waiting,
            meant: None,
            last_save: None,
        };
        settings.refresh();
        settings
    }

    /// What the texts for the user call the device.
    pub fn noun(&self) -> &'static str {
        self.schema.noun
    }

    fn ask(&mut self) -> ControlResult<DeviceState> {
        if self.activation == Activation::Unfinished {
            return Err(ControlError::HalfChanged);
        }
        let control = match &mut self.control {
            Some(control) => control,
            None => self.control.insert(Control::open(&self.usb, self.schema)?),
        };
        let state = control.get_state()?;
        if self.activation != Activation::Waiting {
            return Ok(state);
        }
        if state.simrig_profile != SimrigProfile::Inactive {
            self.activation = Activation::Done;
            return Ok(state);
        }
        let outcome = control.activate_simrig_profile();
        self.activation = match &outcome {
            Err(ActivationError::NotTried(_)) => Activation::Waiting,
            Err(ActivationError::Unfinished(_)) => Activation::Unfinished,
            _ => Activation::Done,
        };
        if let Err(e) = &outcome {
            eprintln!("the SimRig profile: {}", e.describe(self.schema));
        }
        match outcome {
            Ok(()) | Err(ActivationError::Undone(_)) => control.get_state(),
            Err(ActivationError::Unfinished(_)) => Err(ControlError::HalfChanged),
            // After an unanswered save the next look asks again: this one took long already.
            Err(ActivationError::NotTried(e) | ActivationError::NotSaved(e)) => Err(e),
        }
    }

    fn refresh(&mut self) {
        let answer = self.ask();
        self.keep(answer);
    }

    fn keep(&mut self, answer: ControlResult<DeviceState>) {
        match answer {
            Ok(state) => self.state = Ok(state),
            // Another program changes the device for a moment: what it said before still counts.
            Err(ControlError::Held) if self.state.is_ok() => {}
            Err(e) => {
                self.control = None;
                self.state = Err(e);
            }
        }
        self.asked_at = Instant::now();
    }

    /// What the device says, asked again when the last answer is old. It can use any profile. A
    /// device with an old firmware is not asked again: VRS One can be updating it, and then the
    /// device starts again.
    pub fn get_state(&mut self) -> std::result::Result<&DeviceState, Unsupported> {
        if self.asked_at.elapsed() > MAX_AGE && !self.is_firmware_too_old() {
            self.refresh();
        }
        self.state.as_ref().map_err(|e| explain(self.schema, e))
    }

    /// The settings that SimRig can change: those of its own profile, while the device uses it.
    pub fn get_settings(&mut self) -> std::result::Result<&DeviceState, Unsupported> {
        let schema = self.schema;
        let state = self.get_state()?;
        explain_profile(schema, state).map_or(Ok(state), Err)
    }

    /// Asks again, but only a device whose settings could not be read.
    pub fn retry(&mut self) {
        if self.state.is_err() {
            let _ = self.get_state();
        }
    }

    /// Why the settings are not available, if they are not. Asks nothing.
    pub fn unavailable(&self) -> Option<Unsupported> {
        match &self.state {
            Ok(state) => explain_profile(self.schema, state),
            Err(e) => Some(explain(self.schema, e)),
        }
    }

    /// Why the profiles of the device cannot be read, if they cannot. Asks nothing.
    pub fn unreadable(&self) -> Option<Unsupported> {
        let error = self.state.as_ref().err();
        error.map(|e| explain(self.schema, e))
    }

    /// The device has a SimRig profile, as it said last. Asks nothing.
    pub fn has_simrig_profile(&self) -> bool {
        let state = self.state.as_ref();
        state.is_ok_and(|s| s.simrig_profile != SimrigProfile::Missing)
    }

    /// The open device, or why the settings are not available.
    fn get_control(&mut self) -> Result<&mut Control> {
        if let Err(e) = &self.state {
            return Err(to_error(self.schema, e));
        }
        self.control.as_mut().ok_or_else(Error::unsupported)
    }

    pub fn list_profiles(&mut self) -> Result<Vec<Profile>> {
        let profiles = self.get_control()?.list_profiles();
        let profiles = profiles.and_then(|profiles| {
            let is_named = profiles.iter().all(|profile| !profile.name().is_empty());
            is_named.then_some(profiles).ok_or(ControlError::Unnamed)
        });
        profiles.map_err(|e| to_error(self.schema, &e))
    }

    /// Copies a profile to the one of SimRig, which the device uses and keeps from now on.
    pub fn copy_to_simrig_profile(&mut self, source: &Profile) -> Result<()> {
        let outcome = self.get_control()?.copy_to_simrig_profile(source);
        self.meant = None;
        self.last_save = None;
        if let Err(ActivationError::Unfinished(_)) = outcome {
            self.activation = Activation::Unfinished;
        }
        match &outcome {
            // The device did not answer for long: the next look asks it again.
            Err(ActivationError::NotSaved(e)) => self.keep(Err(e.clone())),
            _ => self.refresh(),
        }
        outcome.map_err(|e| Error::failed(e.describe(self.schema)))
    }

    /// The device has no settings for SimRig, now or later: its firmware is too old. Asks nothing.
    pub fn is_firmware_too_old(&self) -> bool {
        self.state == Err(ControlError::FirmwareTooOld)
    }

    /// The value of a setting as the device said it last, if it did. Asks nothing: the live inputs
    /// need some settings, many times a second.
    pub fn get_last_value(&self, field: Field) -> Option<u32> {
        self.state.as_ref().ok()?.profile.get(field)
    }

    /// A standard parameter of the app, or why SimRig cannot change it.
    pub fn get_spec(&mut self, place: Place) -> Support<ParamSpec> {
        let schema = self.schema;
        match schema.find_setting(place) {
            Some(setting) => setting.spec(schema, self.get_settings()),
            None => Support::Unsupported(Unsupported::new(Reason::NotInHardware)),
        }
    }

    pub fn list_custom_params(&mut self) -> Vec<CustomParam> {
        let schema = self.schema;
        let state = self.get_settings();
        let params = schema
            .settings
            .iter()
            .zip(0..)
            .filter_map(|(setting, order)| setting.custom_param(schema, state.clone(), order));
        params.collect()
    }

    pub fn set_standard(&mut self, place: Place, value: &Value) -> Result<()> {
        let setting = self.schema.find_setting(place);
        self.apply_setting(setting.ok_or_else(Error::unsupported)?, value)
    }

    pub fn set_custom(&mut self, id: &str, value: &Value) -> Result<()> {
        let setting = self.schema.find_custom_setting(id);
        let setting = setting.ok_or_else(|| Error::NotFound(format!("no setting '{id}'")))?;
        self.apply_setting(setting, value)
    }

    fn apply_setting(&mut self, setting: &Setting, value: &Value) -> Result<()> {
        let (field, value) = (setting.field, setting.to_raw(value)?);
        let schema = self.schema;
        let state = self.state.as_mut().map_err(|e| to_error(schema, e))?;
        let control = self.control.as_mut().ok_or_else(Error::unsupported)?;
        let mut meant = self.meant;
        let mut is_change = false;
        let applied = control.change_active_profile(|current| {
            let (changed, still_meant) =
                change_setting(&schema.limit, current, meant, field, value)?;
            meant = still_meant;
            is_change = changed != *current;
            Some(changed)
        });
        if is_change {
            self.last_save = None;
        }
        match applied {
            Ok(profile) => {
                state.profile = profile;
                self.meant = meant;
                self.asked_at = Instant::now();
                Ok(())
            }
            Err(e) => {
                // The device can have the new value all the same.
                self.refresh();
                Err(to_error(schema, &e))
            }
        }
    }

    /// Writes the settings in use to the memory of the device, all at once. The memory wears, so
    /// the app gets the answer to the first of the settings it saves together for the others too,
    /// also when that is an error after which the device can have them.
    pub fn save(&mut self) -> Result<()> {
        let schema = self.schema;
        let state = self.state.as_mut().map_err(|e| to_error(schema, e))?;
        if let Some(last) = &mut self.last_save
            && last.at.elapsed() < SAVE_GAP
            && last.profile == state.profile
        {
            if last.outcome.is_ok() {
                last.at = Instant::now();
            }
            return last.outcome.clone().map_err(|e| to_error(schema, &e));
        }
        let control = self.control.as_mut().ok_or_else(Error::unsupported)?;
        let outcome = control
            .save_active_profile()
            .map(|saved| state.profile = saved);
        let can_be_written = match &outcome {
            Ok(()) | Err(ControlError::Io(_)) => true,
            Err(e) => *e == ControlError::NoAnswer(Command::SaveProfile),
        };
        self.last_save = can_be_written.then(|| LastSave {
            at: Instant::now(),
            profile: state.profile.clone(),
            outcome: outcome.clone(),
        });
        if outcome == Err(ControlError::OtherProfile) {
            // The app has to show the profile that is active now.
            self.refresh();
        }
        outcome.map_err(|e| to_error(schema, &e))
    }
}

/// A profile with one setting changed, and the value that is meant for the limited setting when the
/// device has another one. The device moves that setting into its range and never back, so both
/// change together: it comes back with a wider range.
fn change_setting(
    limit: &Limit,
    profile: &Profile,
    meant: Option<u32>,
    field: Field,
    value: u32,
) -> Option<(Profile, Option<u32>)> {
    let changed = profile.with(field, value)?;
    if ![limit.field, limit.by].contains(&field) {
        return Some((changed, meant));
    }
    let current = profile.get(limit.field);
    // A value that another program set is not what was meant.
    let meant = meant.filter(|meant| current == Some(limit.limit(profile, *meant)));
    let target = if field == limit.field {
        Some(value)
    } else {
        meant.or(current)
    };
    let Some(target) = target else {
        return Some((changed, None));
    };
    let limited = limit.limit(&changed, target);
    let changed = changed.with(limit.field, limited)?;
    Some((changed, (limited != target).then_some(target)))
}

fn to_error(schema: &Schema, error: &ControlError) -> Error {
    Error::failed(error.describe(schema))
}

fn explain(schema: &Schema, error: &ControlError) -> Unsupported {
    let reason = match error {
        // SimRig's udev rules give the user the settings node.
        ControlError::Denied(_) => Reason::NeedsDriver,
        ControlError::FirmwareTooOld | ControlError::NotInFirmware => Reason::NotInHardware,
        ControlError::NoNode
        | ControlError::Held
        | ControlError::NoAnswer(_)
        | ControlError::Refused(_)
        | ControlError::OtherProfile
        | ControlError::SourceChanged
        | ControlError::Unnamed
        | ControlError::Full
        | ControlError::HalfChanged
        | ControlError::Io(_) => Reason::Unavailable,
    };
    Unsupported::new(reason).with_detail(error.describe(schema))
}

/// Why SimRig does not change the settings in use, if it does not.
fn explain_profile(schema: &Schema, state: &DeviceState) -> Option<Unsupported> {
    let noun = schema.noun;
    match state.simrig_profile {
        SimrigProfile::Active => None,
        SimrigProfile::Inactive => {
            Some(Unsupported::new(Reason::Unavailable).with_detail(format!(
                "The {noun} uses the profile \"{}\", and SimRig only changes its own. Choose \
                 \"{SIMRIG_PROFILE}\" in VRS One, or start SimRig again.",
                state.profile.name()
            )))
        }
        SimrigProfile::Missing => Some(
            Unsupported::new(Reason::NeedsComponent {
                what: format!("a SimRig profile in the {noun}"),
            })
            .with_detail(format!(
                "Run the guided procedure \"{}\" to add it.",
                profile_setup::ADD_LABEL
            )),
        ),
    }
}
