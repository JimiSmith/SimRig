//! The settings of one base, as the app sees them: what the base said last, asked again when old.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use simrig_plugin_sdk::prelude::*;

use crate::control::{ActivationError, BaseState, Control, ControlError, SimrigProfile};
use crate::profile::{Field, Profile, SIMRIG_PROFILE};
use crate::profile_setup;
use crate::protocol::Command;

/// One look at a component asks for every setting: they share one answer of the base.
const MAX_AGE: Duration = Duration::from_secs(2);
/// The app saves the changed settings one by one: saves closer than this are the same one.
const SAVE_GAP: Duration = Duration::from_secs(2);
/// The rotation shown while the base does not tell its own, in degrees.
const USUAL_ROTATION: u32 = 900;

type ControlResult<T> = std::result::Result<T, ControlError>;

/// How writing a profile to the memory of the base went, when the base can have it.
struct LastSave {
    at: Instant,
    profile: Profile,
    outcome: ControlResult<()>,
}

/// The base gets the profile of SimRig once: a profile chosen later in another program stays.
#[derive(Clone, Copy, PartialEq)]
enum Activation {
    Waiting,
    /// Also when the base did not take it.
    Done,
    /// The base stopped halfway, and gets nothing more until it is found again.
    Unfinished,
}

pub struct BaseSettings {
    usb: PathBuf,
    control: Option<Control>,
    state: ControlResult<BaseState>,
    asked_at: Instant,
    activation: Activation,
    /// The software end stop that is meant, in degrees, while a narrower rotation limits it.
    wider_end_stop: Option<u32>,
    last_save: Option<LastSave>,
}

impl BaseSettings {
    pub fn new(usb: PathBuf) -> Self {
        let mut settings = Self {
            usb,
            control: None,
            state: Err(ControlError::NoNode),
            asked_at: Instant::now(),
            activation: Activation::Waiting,
            wider_end_stop: None,
            last_save: None,
        };
        settings.refresh();
        settings
    }

    fn ask(&mut self) -> ControlResult<BaseState> {
        if self.activation == Activation::Unfinished {
            return Err(ControlError::HalfChanged);
        }
        let control = match &mut self.control {
            Some(control) => control,
            None => self.control.insert(Control::open(&self.usb)?),
        };
        if self.activation == Activation::Waiting {
            let outcome = control.activate_simrig_profile();
            self.activation = match &outcome {
                Err(ActivationError::NotTried(_)) => Activation::Waiting,
                Err(ActivationError::Unfinished(_)) => Activation::Unfinished,
                _ => Activation::Done,
            };
            match outcome {
                Ok(()) => {}
                Err(ActivationError::NotTried(e)) => return Err(e),
                Err(e) => {
                    eprintln!("the SimRig profile: {e}");
                    match e {
                        ActivationError::Unfinished(_) => return Err(ControlError::HalfChanged),
                        // The base did not answer for long: the next look asks it again.
                        ActivationError::NotSaved(e) => return Err(e),
                        _ => {}
                    }
                }
            }
        }
        control.get_state()
    }

    fn refresh(&mut self) {
        let answer = self.ask();
        self.keep(answer);
    }

    fn keep(&mut self, answer: ControlResult<BaseState>) {
        match answer {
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

    /// What the base says, asked again when the last answer is old. It can use any profile.
    pub fn get_state(&mut self) -> std::result::Result<&BaseState, Unsupported> {
        if self.asked_at.elapsed() > MAX_AGE {
            self.refresh();
        }
        self.state.as_ref().map_err(explain)
    }

    /// The settings that SimRig can change: those of its own profile, while the base uses it.
    pub fn get_settings(&mut self) -> std::result::Result<&BaseState, Unsupported> {
        let state = self.get_state()?;
        explain_profile(state).map_or(Ok(state), Err)
    }

    /// Asks again, but only a base whose settings could not be read.
    pub fn retry(&mut self) {
        if self.state.is_err() {
            let _ = self.get_state();
        }
    }

    /// Why the settings are not available, if they are not. Asks nothing.
    pub fn unavailable(&self) -> Option<Unsupported> {
        match &self.state {
            Ok(state) => explain_profile(state),
            Err(e) => Some(explain(e)),
        }
    }

    /// Why the profiles of the base cannot be read, if they cannot. Asks nothing.
    pub fn unreadable(&self) -> Option<Unsupported> {
        self.state.as_ref().err().map(explain)
    }

    /// The base has a SimRig profile, as it said last. Asks nothing.
    pub fn has_simrig_profile(&self) -> bool {
        let state = self.state.as_ref();
        state.is_ok_and(|s| s.simrig_profile != SimrigProfile::Missing)
    }

    /// The open base, or why the settings are not available.
    fn get_control(&mut self) -> Result<&mut Control> {
        if let Err(e) = &self.state {
            return Err(to_error(e));
        }
        self.control.as_mut().ok_or_else(Error::unsupported)
    }

    pub fn list_profiles(&mut self) -> Result<Vec<Profile>> {
        let profiles = self.get_control()?.list_profiles();
        profiles.map_err(|e| to_error(&e))
    }

    /// Copies a profile to the one of SimRig, which the base uses and keeps from now on.
    pub fn copy_to_simrig_profile(&mut self, source: &Profile) -> Result<()> {
        let outcome = self.get_control()?.copy_to_simrig_profile(source);
        self.wider_end_stop = None;
        self.last_save = None;
        if let Err(ActivationError::Unfinished(_)) = outcome {
            self.activation = Activation::Unfinished;
        }
        match &outcome {
            // The base did not answer for long: the next look asks it again.
            Err(ActivationError::NotSaved(e)) => self.keep(Err(e.clone())),
            _ => self.refresh(),
        }
        outcome.map_err(|e| Error::failed(e.to_string()))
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
        outcome.map_err(|e| to_error(&e))
    }
}

/// A profile with one setting changed, and the software end stop that is meant if the rotation
/// limits it. The base narrows the end stop with the rotation and never widens it again, so both
/// change together: the end stop comes back with a wider rotation.
fn change_setting(
    profile: &Profile,
    wider: Option<u32>,
    field: Field,
    value: u32,
) -> Option<(Profile, Option<u32>)> {
    let end_stop = profile.get(Field::SoftEndStopDegrees);
    let is_limited = end_stop == profile.get(Field::RotationDegrees);
    // An end stop that another program set is not what was meant.
    let wider = wider.filter(|_| is_limited);
    let (rotation, end_stop) = match field {
        Field::RotationDegrees => (value, wider.or(end_stop)),
        Field::SoftEndStopDegrees => (profile.get(Field::RotationDegrees)?, Some(value)),
        _ => return Some((profile.with(field, value)?, wider)),
    };
    let changed = profile.with(Field::RotationDegrees, rotation)?;
    let Some(degrees) = end_stop else {
        return Some((changed, None));
    };
    let changed = changed.with(Field::SoftEndStopDegrees, degrees.min(rotation))?;
    Some((changed, (degrees > rotation).then_some(degrees)))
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
        | ControlError::Refused(_)
        | ControlError::OtherProfile
        | ControlError::SourceChanged
        | ControlError::Full
        | ControlError::HalfChanged
        | ControlError::Io(_) => Reason::Unavailable,
    };
    Unsupported::new(reason).with_detail(error.to_string())
}

/// Why SimRig does not change the settings in use, if it does not.
fn explain_profile(state: &BaseState) -> Option<Unsupported> {
    match state.simrig_profile {
        SimrigProfile::Active => None,
        SimrigProfile::Inactive => {
            Some(Unsupported::new(Reason::Unavailable).with_detail(format!(
                "The base uses the profile \"{}\", and SimRig only changes its own. Choose \
                 \"{SIMRIG_PROFILE}\" in VRS One, or start SimRig again.",
                state.profile.name()
            )))
        }
        SimrigProfile::Missing => Some(
            Unsupported::new(Reason::NeedsComponent {
                what: "a SimRig profile in the base".into(),
            })
            .with_detail(format!(
                "Run the guided procedure \"{}\" to add it.",
                profile_setup::ADD_LABEL
            )),
        ),
    }
}
