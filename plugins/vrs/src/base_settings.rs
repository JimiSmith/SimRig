//! The settings of one base, as the app sees them: what the base said last, asked again when old.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use simrig_plugin_sdk::prelude::*;

use crate::control::{BaseState, Control, ControlError};
use crate::profile::{Field, Profile, ProfileNumber};
use crate::protocol::Command;

/// One look at a component asks for every setting: they share one answer of the base.
const MAX_AGE: Duration = Duration::from_secs(2);
/// The app saves the changed settings one by one: saves closer than this are the same one.
const SAVE_GAP: Duration = Duration::from_secs(2);
/// The rotation shown while the base does not tell its own, in degrees.
const USUAL_ROTATION: u32 = 900;

type ControlResult<T> = std::result::Result<T, ControlError>;

/// The software end stop that is meant for a profile, while a narrower rotation limits it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct WiderEndStop {
    profile: ProfileNumber,
    degrees: u32,
}

/// How writing a profile to the memory of the base went, when the base can have it.
struct LastSave {
    at: Instant,
    profile: Profile,
    outcome: ControlResult<()>,
}

pub struct BaseSettings {
    usb: PathBuf,
    control: Option<Control>,
    state: ControlResult<BaseState>,
    asked_at: Instant,
    wider_end_stop: Option<WiderEndStop>,
    last_save: Option<LastSave>,
}

impl BaseSettings {
    pub fn new(usb: PathBuf) -> Self {
        let mut settings = Self {
            usb,
            control: None,
            state: Err(ControlError::NoNode),
            asked_at: Instant::now(),
            wider_end_stop: None,
            last_save: None,
        };
        settings.refresh();
        settings
    }

    fn ask(&mut self) -> ControlResult<BaseState> {
        let control = match &mut self.control {
            Some(control) => control,
            None => self.control.insert(Control::open(&self.usb)?),
        };
        control.get_state()
    }

    fn refresh(&mut self) {
        match self.ask() {
            Ok(state) => self.state = Ok(state),
            // Another program changes the base for a moment: what it said before still counts.
            Err(ControlError::Held) if self.state.is_ok() => {}
            Err(e) => {
                self.control = None;
                self.state = Err(e);
            }
        }
        self.asked_at = Instant::now();
    }

    /// What the base says, asked again when the last answer is old.
    pub fn get_state(&mut self) -> std::result::Result<&BaseState, Unsupported> {
        if self.asked_at.elapsed() > MAX_AGE {
            self.refresh();
        }
        self.state.as_ref().map_err(explain)
    }

    /// Asks again, but only a base whose settings could not be read.
    pub fn retry(&mut self) {
        if self.state.is_err() {
            let _ = self.get_state();
        }
    }

    /// Why the settings are not available, if they are not. Asks nothing.
    pub fn unavailable(&self) -> Option<Unsupported> {
        self.state.as_ref().err().map(explain)
    }

    /// The base has no settings for SimRig, now or later: its firmware is too old. Asks nothing.
    pub fn is_firmware_too_old(&self) -> bool {
        self.state == Err(ControlError::NoSettingsReport)
    }

    /// The rotation of the base as it said last, in degrees. Asks nothing: the steering angle needs
    /// it many times a second.
    pub fn rotation(&self) -> f64 {
        let state = self.state.as_ref().ok();
        f64::from(
            state
                .and_then(|s| s.profile.get(Field::RotationDegrees))
                .unwrap_or(USUAL_ROTATION),
        )
    }

    pub fn apply_setting(&mut self, field: Field, value: u32) -> Result<()> {
        let state = self.state.as_mut().map_err(|e| to_error(e))?;
        let control = self.control.as_mut().ok_or_else(Error::unsupported)?;
        let mut wider_end_stop = self.wider_end_stop;
        let mut is_change = false;
        let applied = control.change_active_profile(|current| {
            let (changed, wider) = change_setting(current, wider_end_stop, field, value)?;
            wider_end_stop = wider;
            is_change = changed != *current;
            Some(changed)
        });
        if is_change {
            self.last_save = None;
        }
        match applied {
            Ok(profile) => {
                state.profile = profile;
                self.wider_end_stop = wider_end_stop;
                self.asked_at = Instant::now();
                Ok(())
            }
            Err(e) => {
                // The base can have the new value all the same.
                self.refresh();
                Err(to_error(&e))
            }
        }
    }

    /// Writes the settings in use to the memory of the base, all at once. The memory wears, so the
    /// app gets the answer to the first of the settings it saves together for the others too, also
    /// when that is an error after which the base can have them.
    pub fn save(&mut self) -> Result<()> {
        let state = self.state.as_mut().map_err(|e| to_error(e))?;
        if let Some(last) = &mut self.last_save
            && last.at.elapsed() < SAVE_GAP
            && last.profile == state.profile
        {
            if last.outcome.is_ok() {
                last.at = Instant::now();
            }
            return last.outcome.clone().map_err(|e| to_error(&e));
        }
        let control = self.control.as_mut().ok_or_else(Error::unsupported)?;
        let outcome = control
            .save_active_profile(state.profile.number())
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
        if outcome == Err(ControlError::ProfileChanged) {
            // The app has to show the profile that is active now.
            self.refresh();
        }
        outcome.map_err(|e| to_error(&e))
    }
}

/// A profile with one setting changed, and the software end stop that is meant if the rotation
/// limits it. The base narrows the end stop with the rotation and never widens it again, so both
/// change together: the end stop comes back with a wider rotation.
fn change_setting(
    profile: &Profile,
    wider: Option<WiderEndStop>,
    field: Field,
    value: u32,
) -> Option<(Profile, Option<WiderEndStop>)> {
    let end_stop = profile.get(Field::SoftEndStopDegrees);
    let is_limited = end_stop == profile.get(Field::RotationDegrees);
    // Another profile, or an end stop another program set, is not what was meant.
    let wider = wider.filter(|w| is_limited && w.profile == profile.number());
    let (rotation, end_stop) = match field {
        Field::RotationDegrees => (value, wider.map(|w| w.degrees).or(end_stop)),
        Field::SoftEndStopDegrees => (profile.get(Field::RotationDegrees)?, Some(value)),
        _ => return Some((profile.with(field, value)?, wider)),
    };
    let changed = profile.with(Field::RotationDegrees, rotation)?;
    let Some(degrees) = end_stop else {
        return Some((changed, None));
    };
    let changed = changed.with(Field::SoftEndStopDegrees, degrees.min(rotation))?;
    let wider = (degrees > rotation).then_some(WiderEndStop {
        profile: profile.number(),
        degrees,
    });
    Some((changed, wider))
}

fn to_error(error: &ControlError) -> Error {
    Error::failed(error.to_string())
}

fn explain(error: &ControlError) -> Unsupported {
    let reason = match error {
        // SimRig's udev rules give the user the settings node.
        ControlError::Denied(_) => Reason::NeedsDriver,
        ControlError::NoSettingsReport | ControlError::NotInFirmware => Reason::NotInHardware,
        ControlError::NoNode
        | ControlError::Held
        | ControlError::NoAnswer(_)
        | ControlError::Refused
        | ControlError::ProfileChanged
        | ControlError::Io(_) => Reason::Unavailable,
    };
    Unsupported::new(reason).with_detail(error.to_string())
}
