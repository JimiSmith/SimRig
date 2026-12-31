//! The devices as standard components: inputs and force feedback through the kernel, the settings
//! of a base over its settings report.

use simrig_plugin_kit::input::FfControl;
use simrig_plugin_kit::pedals::{self, PedalNotes, PedalSet};
use simrig_plugin_sdk::model::{Appearance, RimShape};
use simrig_plugin_sdk::prelude::*;

use crate::base_settings::BaseSettings;
use crate::buttons::labels;
use crate::device::{Shared, VrsDevice};
use crate::models::Kind;
use crate::profile_setup;
use crate::settings::{self, SETTINGS, Setting};

/// The clutch of a rim: both paddles move `ABS_X`. The R295 also declares `ABS_Y`, which rests.
const PADDLES: [(u16, &str); 1] = [(0, "Clutch")];

const NOT_A_BASE: &str = "The device is not a wheel base.";

/// What a base or a set of pedals offers, on the device and on its component.
pub fn list_procedures(device: &Shared) -> Vec<ProcedureDescriptor> {
    let d = device.borrow();
    let profile_setup = d.settings.as_ref().map(profile_setup::descriptor);
    let takes_pedals = d.model.kind.takes_pedals();
    let pedals = takes_pedals.then(|| pedals::descriptor(device));
    profile_setup.into_iter().chain(pedals).collect()
}

pub fn start_procedure(device: &Shared, id: &str) -> Result<Box<dyn Procedure>> {
    let kind = device.borrow().model.kind;
    match id {
        profile_setup::ID if kind == Kind::Base => Ok(profile_setup::start(device)),
        id if kind.takes_pedals() => pedals::start(device, id),
        id => Err(Error::NotFound(format!("no procedure '{id}'"))),
    }
}

pub struct Base {
    pub device: Shared,
}

impl Base {
    /// Does something with the settings of the base.
    fn with_settings<T>(&self, action: impl FnOnce(&mut BaseSettings) -> T) -> Result<T> {
        let mut device = self.device.borrow_mut();
        let settings = device.settings.as_mut();
        settings
            .map(action)
            .ok_or_else(|| Error::failed(NOT_A_BASE))
    }

    /// The force feedback strength through the input interface, for a firmware without settings.
    /// Not while the settings are away for a moment: this strength would stay, unseen, on top of
    /// theirs.
    fn ff_gain(&self, param: WheelBaseParam) -> Option<ParamSpec> {
        let device = self.device.borrow();
        let is_too_old = device.settings.as_ref()?.is_firmware_too_old();
        if param != WheelBaseParam::FfbStrength || !is_too_old {
            return None;
        }
        device.hid.ff_spec(FfControl::Gain)
    }

    fn write(&self, setting: &Setting, value: &Value) -> Result<()> {
        let raw = setting.to_raw(value)?;
        self.with_settings(|settings| settings.apply_setting(setting.field, raw))?
    }
}

impl Component for Base {
    fn id(&self) -> String {
        format!("{}/base", self.device.borrow().hid.id)
    }

    fn name(&self) -> String {
        self.device.borrow().model.name.into()
    }

    fn model(&self) -> Option<String> {
        Some(self.device.borrow().model.model.into())
    }

    fn custom_params(&mut self) -> Vec<CustomParam> {
        self.with_settings(|base| {
            let settings = base.get_settings();
            let orders = 0..;
            let mut params: Vec<CustomParam> = SETTINGS
                .iter()
                .zip(orders)
                .filter_map(|(setting, order)| setting.custom_param(settings.clone(), order))
                .collect();
            if let Ok(state) = base.get_state() {
                params.extend(settings::torque_limit_param(state, SETTINGS.len() as i32));
            }
            params
        })
        .unwrap_or_default()
    }

    fn set_custom(&mut self, id: &str, value: &Value) -> Result<()> {
        let setting = settings::find_custom_setting(id)
            .ok_or_else(|| Error::NotFound(format!("no setting '{id}'")))?;
        self.write(setting, value)
    }

    fn save(&mut self, _item: &str, _value: &Value, _host: &mut HostLink<'_>) -> Result<()> {
        self.with_settings(BaseSettings::save)?
    }

    fn procedures(&mut self) -> Vec<ProcedureDescriptor> {
        list_procedures(&self.device)
    }

    fn start_procedure(&mut self, id: &str) -> Result<Box<dyn Procedure>> {
        start_procedure(&self.device, id)
    }
}

impl WheelBase for Base {
    fn angle(&mut self) -> Support<Degrees> {
        let device = self.device.borrow();
        match &device.settings {
            Some(settings) => device.hid.angle(settings.rotation()),
            None => Support::not_in_driver(),
        }
    }

    fn angular_velocity(&mut self) -> Support<f64> {
        Support::not_in_driver()
    }

    fn status(&mut self) -> Support<String> {
        let driver = self.device.borrow().hid.driver();
        let profile = self
            .with_settings(|base| base.get_state().map(|s| s.profile.name()).ok())
            .ok()
            .flatten();
        Support::Supported(match (driver, profile) {
            (None, _) => "no driver bound".into(),
            (Some(driver), None) => format!("ok ({driver})"),
            (Some(_), Some(profile)) => format!("ok, profile \"{profile}\""),
        })
    }

    fn firmware(&mut self) -> Support<String> {
        let versions = self.with_settings(|base| base.get_state().map(|state| state.versions));
        match versions {
            Ok(Ok(v)) => Support::Supported(format!("{} (hardware {})", v.firmware, v.hardware)),
            Ok(Err(u)) => Support::Unsupported(u),
            Err(_) => Support::not_in_driver(),
        }
    }

    fn param(&mut self, param: WheelBaseParam) -> Support<ParamSpec> {
        if let Some(spec) = self.ff_gain(param) {
            return Support::Supported(spec);
        }
        let Some(setting) = settings::find_standard_setting(param) else {
            return Support::Unsupported(Unsupported::new(Reason::NotInHardware));
        };
        self.with_settings(|base| setting.spec(base.get_settings()))
            .unwrap_or_else(|_| Support::not_in_driver())
    }

    fn set_param(&mut self, param: WheelBaseParam, value: &Value) -> Result<()> {
        if self.ff_gain(param).is_some() {
            return self.device.borrow_mut().hid.set_ff(FfControl::Gain, value);
        }
        let setting = settings::find_standard_setting(param).ok_or_else(Error::unsupported)?;
        self.write(setting, value)
    }

    fn action(&mut self, action: WheelBaseAction) -> Support<ActionSpec> {
        let d = self.device.borrow();
        match action {
            WheelBaseAction::TestEffect | WheelBaseAction::StopForce => match d.no_force() {
                Some(u) => Support::Unsupported(u),
                None => d
                    .hid
                    .force_action(action)
                    .unwrap_or_else(Support::not_in_driver),
            },
            WheelBaseAction::SetCenter | WheelBaseAction::Reset => {
                Support::Unsupported(Unsupported::not_in_driver().with_detail("It is in VRS One."))
            }
        }
    }

    fn run_action(&mut self, action: WheelBaseAction, _args: &Value) -> Result<ActionOutcome> {
        self.device
            .borrow_mut()
            .hid
            .run_force_action(action)
            .unwrap_or_else(|| Err(Error::unsupported()))
    }
}

/// A rim on its own USB.
pub struct Wheel {
    pub device: Shared,
    pub shape: RimShape,
    /// The buttons' names, by HID button number.
    pub buttons: &'static [(u16, &'static str)],
}

impl Component for Wheel {
    fn controls(&mut self) -> Vec<Control> {
        let d = self.device.borrow();
        d.hid.controls(&PADDLES, &labels(self.buttons))
    }

    fn id(&self) -> String {
        format!("{}/wheel", self.device.borrow().hid.id)
    }

    fn name(&self) -> String {
        self.device.borrow().model.name.into()
    }

    fn model(&self) -> Option<String> {
        Some(self.device.borrow().model.model.into())
    }

    fn appearance(&self) -> Appearance {
        Appearance::rim(self.shape)
    }
}

impl SteeringWheel for Wheel {
    fn hats(&mut self) -> Support<Vec<i64>> {
        self.device.borrow().hid.hats()
    }

    fn buttons(&mut self) -> Support<Vec<bool>> {
        let d = self.device.borrow();
        if let Some(u) = d.hid.unbound() {
            return Support::Unsupported(u);
        }
        d.hid.buttons()
    }

    fn analog_paddles(&mut self) -> Support<Vec<f64>> {
        let d = self.device.borrow();
        match d.hid.unreadable() {
            Some(u) => Support::Unsupported(u),
            None => d.hid.analog_paddles(&PADDLES.map(|(code, _)| code)),
        }
    }

    fn rim_id(&mut self) -> Support<String> {
        Support::Supported(self.name())
    }
}

/// Pedals, once mapped: plugged into the base, or on their own USB.
pub fn pedals(device: &Shared) -> PedalSet<VrsDevice> {
    let model = device.borrow().model;
    let (name, id) = match model.kind {
        Kind::Base => (format!("Pedals on the {}", model.name), None),
        Kind::Pedals | Kind::Rim { .. } => (model.name.into(), Some(model.model.into())),
    };
    PedalSet {
        device: device.clone(),
        name,
        model: id,
        notes: PedalNotes::default(),
    }
}
