//! The procedure that gives a device a profile of SimRig, as a copy of one the user made, or copies
//! another one to it later. The profiles of the user are only read.

use std::collections::BTreeMap;

use simrig_plugin_sdk::model::ChoiceOption;
use simrig_plugin_sdk::prelude::*;

use crate::device::Shared;
use crate::device_settings::DeviceSettings;
use crate::profile::{Profile, SIMRIG_PROFILE};

pub const ID: &str = "set-up-profile";
pub const ADD_LABEL: &str = "Set up the SimRig profile";
const COPY_LABEL: &str = "Copy a profile to the SimRig profile";
/// The field with the number of the profile to copy.
const SOURCE: &str = "source";

pub fn descriptor(settings: &DeviceSettings) -> ProcedureDescriptor {
    let noun = settings.noun();
    let (label, help) = if settings.has_simrig_profile() {
        let help =
            "Replaces the settings of the SimRig profile with those of another profile of the";
        (COPY_LABEL, format!("{help} {noun}."))
    } else {
        let help = format!("Adds a profile to the {noun} for SimRig to change, as a copy of one");
        (ADD_LABEL, format!("{help} that is there."))
    };
    let descriptor = ProcedureDescriptor::new(ID, label).help(&help);
    match settings.unreadable() {
        Some(unsupported) => descriptor.availability(Support::Unsupported(unsupported)),
        None => descriptor,
    }
}

pub fn start(device: &Shared) -> Box<dyn Procedure> {
    Box::new(ProfileSetup {
        device: device.clone(),
        profiles: Vec::new(),
    })
}

fn format_name(profile: &Profile) -> String {
    match profile.name() {
        name if name.is_empty() => format!("No name, number {}", profile.number()),
        name => name,
    }
}

struct ProfileSetup {
    device: Shared,
    /// The profiles of the user, as the choice shows them.
    profiles: Vec<Profile>,
}

impl ProfileSetup {
    fn with_settings<T>(&self, action: impl FnOnce(&mut DeviceSettings) -> Result<T>) -> Result<T> {
        let mut device = self.device.borrow_mut();
        let settings = device.settings.as_mut();
        action(settings.ok_or_else(Error::unsupported)?)
    }
}

impl Procedure for ProfileSetup {
    fn start(&mut self, _host: &mut HostLink<'_>) -> Result<Outcome> {
        let (profiles, active, has_simrig_profile, noun) = self.with_settings(|settings| {
            let profiles = settings.list_profiles()?;
            let state = settings.get_state().ok();
            let active = state.map(|state| state.profile.number());
            let has_simrig_profile = settings.has_simrig_profile();
            Ok((profiles, active, has_simrig_profile, settings.noun()))
        })?;
        let is_active = |profile: &Profile| Some(profile.number()) == active;
        self.profiles = profiles;
        self.profiles.retain(|profile| !profile.is_simrig_profile());
        let in_use = self.profiles.iter().find(|profile| is_active(profile));
        let Some(source) = in_use.or(self.profiles.first()) else {
            return Err(Error::failed(format!(
                "The {noun} has no other profile to copy."
            )));
        };
        let source = Value::Choice(source.number().to_string());
        let options = self.profiles.iter().map(|profile| {
            let note = if is_active(profile) { " (in use)" } else { "" };
            let label = format!("{}{note}", format_name(profile));
            ChoiceOption::new(&profile.number().to_string(), &label)
        });
        let options = options.collect();
        let (step, button) = if has_simrig_profile {
            let step = Step::new(COPY_LABEL)
                .text(format!(
                    "The settings of \"{SIMRIG_PROFILE}\" become those of the chosen profile, and \
                     the {noun} uses it. The chosen profile stays as it is."
                ))
                .element(Element::notice(
                    Level::Warning,
                    "The settings that the SimRig profile has now are lost, unless a preset has \
                     them.",
                ));
            (step, "Copy")
        } else {
            let step = Step::new(ADD_LABEL).text(format!(
                "SimRig only changes a profile of its own. It adds \"{SIMRIG_PROFILE}\" to the \
                 {noun}, as a copy of the chosen profile, and switches to it now and each time it \
                 starts. The other profiles stay as they are."
            ));
            (step, "Add")
        };
        Ok(Outcome::Step(
            step.element(Element::notice(
                Level::Info,
                "Close VRS One first: it can undo the change with the profiles it read before.",
            ))
            .element(Element::field(
                SOURCE,
                "Profile to copy",
                ParamType::Choice { options },
                source,
            ))
            .action(StepAction::new("copy", button, ActionRole::Primary))
            .action(StepAction::cancel()),
        ))
    }

    fn submit(
        &mut self,
        action: &str,
        values: &BTreeMap<String, Value>,
        _host: &mut HostLink<'_>,
    ) -> Result<Outcome> {
        match action {
            "cancel" => Ok(Outcome::Cancelled),
            "copy" => {
                let is_chosen = |profile: &&Profile| {
                    let number = Value::Choice(profile.number().to_string());
                    values.get(SOURCE) == Some(&number)
                };
                let source = self.profiles.iter().find(is_chosen);
                let source =
                    source.ok_or_else(|| Error::InvalidValue("no profile is chosen".into()))?;
                let noun = self.with_settings(|settings| {
                    settings.copy_to_simrig_profile(source)?;
                    Ok(settings.noun())
                })?;
                Ok(Outcome::finished(format!(
                    "The {noun} uses the SimRig profile, with the settings of \"{}\".",
                    format_name(source)
                )))
            }
            other => Err(Error::InvalidValue(format!("unexpected action '{other}'"))),
        }
    }
}
