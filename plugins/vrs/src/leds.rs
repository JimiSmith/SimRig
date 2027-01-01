//! The LEDs of the R295: a color for each push button and each rotary, and one brightness. The rim
//! does not tell its colors and forgets them without power, so SimRig keeps them in a file of its
//! own.

use std::fs;
use std::io::{self, ErrorKind};
use std::iter;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use simrig_plugin_sdk::model::{CUSTOM_PREFIX, StdItem};
use simrig_plugin_sdk::prelude::*;
use toml::{Table, Value as Toml};

use crate::control::{ControlError, DeviceState, set_rim_leds};
use crate::protocol::{LED_COUNT, LedFrame, Rgb};
use crate::rim;
use crate::settings::{PERCENT, Values};

/// In the directory of the plugin's configuration file, which keeps only what the kit knows.
const FILE_NAME: &str = "vrs-r295-leds.toml";
const BRIGHTNESS: &str = "brightness";
const GROUP: &str = "LED colors";

/// The switch without which SimRig leaves the LEDs alone. An undo in the app goes through the
/// settings by id: this one has to come before the colors that need it.
const CONTROL: &str = "color_control";
const CONTROL_LABEL: &str = "Color control";
const CONTROL_HELP: &str = "On: the push buttons and the rotaries have the colors below. Off: \
                            SimRig sends none, and the rim has its own again once it is unplugged \
                            and plugged in.";

/// How long SimRig waits before it gives the rim the saved colors again, when it did not take them.
const RETRY_GAP: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LedColor {
    id: &'static str,
    label: &'static str,
    rgb: Rgb,
}

impl LedColor {
    const fn new(id: &'static str, label: &'static str, rgb: Rgb) -> Self {
        Self { id, label, rgb }
    }
}

const RED: LedColor = LedColor::new("red", "Red", [255, 0, 0]);
const YELLOW: LedColor = LedColor::new("yellow", "Yellow", [255, 255, 0]);
const GREEN: LedColor = LedColor::new("green", "Green", [0, 255, 0]);
const LIGHT_CYAN: LedColor = LedColor::new("light_cyan", "Light cyan", [170, 255, 255]);
const CYAN: LedColor = LedColor::new("cyan", "Cyan", [0, 255, 255]);
const BLUE: LedColor = LedColor::new("blue", "Blue", [0, 0, 255]);
const MAGENTA: LedColor = LedColor::new("magenta", "Magenta", [255, 0, 255]);
const PINK: LedColor = LedColor::new("pink", "Pink", [255, 170, 255]);

const COLORS: &[LedColor] = &[
    LedColor::new("off", "Off", [0, 0, 0]),
    LedColor::new("white", "White", [255, 255, 255]),
    RED,
    LedColor::new("orange", "Orange", [255, 128, 0]),
    YELLOW,
    GREEN,
    LIGHT_CYAN,
    CYAN,
    BLUE,
    LedColor::new("purple", "Purple", [128, 0, 255]),
    MAGENTA,
    PINK,
];

/// One LED of a push button, or the 12 of a rotary: they have one color together.
struct Light {
    id: &'static str,
    label: &'static str,
    leds: Range<usize>,
    /// The color that VRS One starts with.
    stock: LedColor,
}

impl Light {
    const fn new(
        id: &'static str,
        label: &'static str,
        leds: Range<usize>,
        stock: LedColor,
    ) -> Self {
        Self {
            id,
            label,
            leds,
            stock,
        }
    }
}

/// The LEDs between the buttons and the rotaries are the rev bar and the side lights, which need a
/// game: they stay dark.
const LIGHTS: [Light; 13] = [
    Light::new("led_push_left_1", "Push L1", 0..1, YELLOW),
    Light::new("led_push_left_2", "Push L2", 1..2, GREEN),
    Light::new("led_push_left_3", "Push L3", 2..3, BLUE),
    Light::new("led_push_left_4", "Push L4", 3..4, LIGHT_CYAN),
    Light::new("led_push_left_5", "Push L5", 4..5, RED),
    Light::new("led_push_right_1", "Push R1", 5..6, CYAN),
    Light::new("led_push_right_2", "Push R2", 6..7, YELLOW),
    Light::new("led_push_right_3", "Push R3", 7..8, MAGENTA),
    Light::new("led_push_right_4", "Push R4", 8..9, PINK),
    Light::new("led_push_right_5", "Push R5", 9..10, YELLOW),
    Light::new("led_left_rotary", "Left rotary", 24..36, CYAN),
    Light::new("led_center_rotary", "Center rotary", 48..60, RED),
    Light::new("led_right_rotary", "Right rotary", 36..48, GREEN),
];

#[derive(Clone, Debug, PartialEq)]
struct LedSettings {
    /// SimRig colors the LEDs. If not, the rest is only kept.
    is_controlled: bool,
    brightness_percent: u8,
    /// In the order of [`LIGHTS`].
    colors: [LedColor; LIGHTS.len()],
}

impl Default for LedSettings {
    /// The colors and the brightness that VRS One starts with.
    fn default() -> Self {
        Self {
            is_controlled: false,
            brightness_percent: 50,
            colors: LIGHTS.map(|light| light.stock),
        }
    }
}

impl LedSettings {
    /// What the rim gets: it has no brightness of its own, so the colors are darker.
    fn to_frame(&self) -> LedFrame {
        let brightness = u16::from(self.brightness_percent);
        let mut frame = [[0; 3]; LED_COUNT];
        for (light, color) in LIGHTS.iter().zip(self.colors) {
            let rgb = color
                .rgb
                .map(|level| ((u16::from(level) * brightness + 50) / 100) as u8);
            frame[light.leds.clone()].fill(rgb);
        }
        LedFrame(frame)
    }

    /// What is missing or unknown in the file gets the default.
    fn parse(text: &str) -> std::result::Result<Self, toml::de::Error> {
        let table: Table = toml::from_str(text)?;
        let mut settings = Self::default();
        let is_controlled = table.get(CONTROL).and_then(Toml::as_bool);
        settings.is_controlled = is_controlled.unwrap_or_default();
        let brightness = table.get(BRIGHTNESS).and_then(Toml::as_integer);
        if let Some(percent) = brightness.filter(|percent| (0..=100).contains(percent)) {
            settings.brightness_percent = percent as u8;
        }
        for (light, color) in LIGHTS.iter().zip(&mut settings.colors) {
            let id = table.get(light.id).and_then(Toml::as_str);
            *color = id.and_then(find_color).unwrap_or(*color);
        }
        Ok(settings)
    }

    fn format(&self) -> String {
        let mut table = Table::new();
        table.insert(CONTROL.into(), self.is_controlled.into());
        let brightness = i64::from(self.brightness_percent);
        table.insert(BRIGHTNESS.into(), brightness.into());
        for (light, color) in LIGHTS.iter().zip(self.colors) {
            table.insert(light.id.into(), color.id.into());
        }
        table.to_string()
    }
}

fn find_color(id: &str) -> Option<LedColor> {
    COLORS.iter().find(|color| color.id == id).copied()
}

/// Whether the rim has the colors that SimRig keeps for it.
enum Delivery {
    Done,
    /// It has to get them, and what went wrong the last time.
    Waiting(Option<FailedDelivery>),
}

struct FailedDelivery {
    at: Instant,
    error: ControlError,
}

/// The LEDs of a rim that is plugged in.
pub struct RimLeds {
    usb: PathBuf,
    file: PathBuf,
    settings: LedSettings,
    delivery: Delivery,
}

impl RimLeds {
    /// `config` is the plugin's configuration file.
    pub fn new(usb: PathBuf, config: &Path) -> Self {
        let file = config.with_file_name(FILE_NAME);
        let saved = match fs::read_to_string(&file) {
            Ok(text) => LedSettings::parse(&text).map_err(|e| e.to_string()),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(LedSettings::default()),
            Err(e) => Err(e.to_string()),
        };
        let settings = saved.unwrap_or_else(|e| {
            eprintln!("the LED colors in {}: {e}", file.display());
            LedSettings::default()
        });
        let delivery = if settings.is_controlled {
            Delivery::Waiting(None)
        } else {
            Delivery::Done
        };
        Self {
            usb,
            file,
            settings,
            delivery,
        }
    }

    /// Gives the rim the saved colors, if it does not have them yet.
    pub fn send_saved_colors(&mut self) {
        let Delivery::Waiting(last_failure) = &self.delivery else {
            return;
        };
        let last_failure = last_failure.as_ref();
        if last_failure.is_some_and(|last| last.at.elapsed() < RETRY_GAP) {
            return;
        }
        self.delivery = match set_rim_leds(&self.usb, &self.settings.to_frame()) {
            Ok(()) => Delivery::Done,
            Err(error) => {
                if last_failure.is_none_or(|last| last.error != error) {
                    eprintln!("the LED colors: {}", error.describe(&rim::SCHEMA));
                }
                Delivery::Waiting(Some(FailedDelivery {
                    at: Instant::now(),
                    error,
                }))
            }
        };
    }

    /// The app's item is one of the LEDs, not a setting in the profile of the rim.
    pub fn has_item(&self, item: &str) -> bool {
        let custom_id = item.strip_prefix(CUSTOM_PREFIX);
        item == SteeringWheelParam::LedBrightness.key()
            || custom_id.is_some_and(|id| self.has_custom_param(id))
    }

    pub fn has_custom_param(&self, id: &str) -> bool {
        id == CONTROL || LIGHTS.iter().any(|light| light.id == id)
    }

    pub fn set_custom(&mut self, id: &str, value: &Value) -> Result<()> {
        let mut settings = self.settings.clone();
        if id == CONTROL {
            settings.is_controlled = Values::Switch.to_raw(value)? != 0;
            return self.change_settings(settings);
        }
        let index = LIGHTS.iter().position(|light| light.id == id);
        let index = index.ok_or_else(|| Error::NotFound(format!("no LEDs '{id}'")))?;
        let color = match value {
            Value::Choice(id) => find_color(id),
            _ => None,
        };
        settings.colors[index] =
            color.ok_or_else(|| Error::InvalidValue(format!("no color '{value}'")))?;
        self.change_settings(settings)
    }

    pub fn set_brightness(&mut self, value: &Value) -> Result<()> {
        let brightness_percent = PERCENT.to_raw(value)? as u8;
        self.change_settings(LedSettings {
            brightness_percent,
            ..self.settings.clone()
        })
    }

    /// The rim gets the colors at once. Without [`RimLeds::save`] they are gone with its power.
    fn change_settings(&mut self, settings: LedSettings) -> Result<()> {
        if settings.is_controlled {
            set_rim_leds(&self.usb, &settings.to_frame())
                .map_err(|e| Error::failed(e.describe(&rim::SCHEMA)))?;
        }
        self.settings = settings;
        self.delivery = Delivery::Done;
        Ok(())
    }

    /// Keeps the settings for the next time that SimRig finds the rim.
    pub fn save(&self) -> Result<()> {
        self.write_file()
            .map_err(|e| Error::failed(format!("{}: {e}", self.file.display())))
    }

    fn write_file(&self) -> io::Result<()> {
        if let Some(directory) = self.file.parent() {
            fs::create_dir_all(directory)?;
        }
        fs::write(&self.file, self.settings.format())
    }

    pub fn create_brightness_spec(
        &self,
        state: std::result::Result<&DeviceState, Unsupported>,
    ) -> Support<ParamSpec> {
        let state = match state {
            Ok(state) => state,
            Err(unsupported) => return Support::Unsupported(unsupported),
        };
        if !self.settings.is_controlled {
            return Support::depends_on(get_control_item(), Value::Bool(true));
        }
        let brightness = u32::from(self.settings.brightness_percent);
        let spec = PERCENT.spec(brightness).restored_by_app();
        Support::Supported(spec.with_caveat(create_caveat(state)))
    }

    /// The switch and the colors, with their place in the list from `first_order`.
    pub fn list_custom_params(
        &self,
        state: std::result::Result<&DeviceState, Unsupported>,
        first_order: i32,
    ) -> Vec<CustomParam> {
        let is_controlled = self.settings.is_controlled;
        let shown = ParamSpec::bool(is_controlled);
        let control = CustomParam::new(CONTROL, CONTROL_LABEL, shown.ty, shown.value)
            .help(CONTROL_HELP)
            .persistent();
        // While it is off, there is nothing to set again.
        let control = if is_controlled {
            control.restored_by_app()
        } else {
            control
        };
        let options: Vec<(&str, &str)> = COLORS.iter().map(|c| (c.id, c.label)).collect();
        let lights = LIGHTS.iter().zip(self.settings.colors);
        let colors = lights.map(|(light, color)| {
            let shown = ParamSpec::choice(color.id, &options);
            let caveat = state.as_ref().ok().filter(|_| is_controlled);
            CustomParam::new(light.id, light.label, shown.ty, shown.value)
                .restored_by_app()
                .enabled_if(
                    &get_control_item(),
                    Value::Bool(true),
                    &Value::Bool(is_controlled),
                )
                .caveat(caveat.map(|state| create_caveat(state)))
        });
        let params = iter::once(control).chain(colors).zip(first_order..);
        let params = params.map(|(param, order)| {
            let param = param.group(GROUP).order(order);
            match &state {
                Ok(_) => param,
                Err(unsupported) => param.availability(Support::Unsupported(unsupported.clone())),
            }
        });
        params.collect()
    }
}

/// The switch, as the other items name it.
fn get_control_item() -> String {
    format!("{CUSTOM_PREFIX}{CONTROL}")
}

fn create_caveat(state: &DeviceState) -> Caveat {
    let memory = "The rim forgets it without power. SimRig sets it again when it finds the rim: \
                  until then, the rim has its own.";
    let untested = rim::SCHEMA.describe_untested(&state.versions);
    Caveat::write_only().with_detail(match untested {
        Some(untested) => format!("{memory} {untested}"),
        None => memory.into(),
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::buttons::R295;
    use crate::control::{FAKE_DEVICE, fault};

    #[test]
    fn every_led_has_one_light_but_for_those_of_a_game() {
        let mut leds: Vec<usize> = LIGHTS.iter().flat_map(|light| light.leds.clone()).collect();
        leds.sort_unstable();
        assert_eq!(leds, (0..10).chain(24..60).collect::<Vec<usize>>());
    }

    /// The first ten LEDs are in the order of the push buttons, confirmed on a real rim.
    #[test]
    fn a_button_light_has_the_name_of_its_button() {
        let names = R295.iter().map(|(_, name)| *name);
        let names: Vec<&str> = names.filter(|name| name.starts_with("Push ")).collect();
        let labels: Vec<&str> = LIGHTS[..10].iter().map(|light| light.label).collect();
        assert_eq!(labels, names);
    }

    #[test]
    fn ids_are_unique() {
        let lights: BTreeSet<&str> = LIGHTS.iter().map(|light| light.id).collect();
        assert_eq!(lights.len(), LIGHTS.len());
        let colors: BTreeSet<&str> = COLORS.iter().map(|color| color.id).collect();
        assert_eq!(colors.len(), COLORS.len());
    }

    #[test]
    fn every_color_is_read_back_from_the_file() {
        for color in COLORS {
            let settings = LedSettings {
                is_controlled: true,
                brightness_percent: 7,
                colors: [*color; LIGHTS.len()],
            };
            assert_eq!(LedSettings::parse(&settings.format()), Ok(settings));
        }
    }

    #[test]
    fn what_is_wrong_in_the_file_gets_the_default() {
        let text = "brightness = 101\nled_push_left_1 = \"plaid\"\nled_push_left_2 = \"red\"\n";
        let mut expected = LedSettings::default();
        expected.colors[1] = RED;
        assert_eq!(LedSettings::parse(text), Ok(expected));
        assert!(LedSettings::parse("not toml").is_err());
    }

    /// An undo in the app sets its items in the order of their ids.
    #[test]
    fn the_control_comes_before_what_needs_it() {
        let control = get_control_item();
        let colors = LIGHTS
            .iter()
            .map(|light| format!("{CUSTOM_PREFIX}{}", light.id));
        let brightness = SteeringWheelParam::LedBrightness.key().to_string();
        for item in colors.chain([brightness]) {
            assert!(control < item, "{item}");
        }
    }

    /// The colors as the fake rim got them, if it did.
    fn find_sent_colors(usb: &Path) -> Option<String> {
        let text = fs::read_to_string(usb.join(FAKE_DEVICE)).unwrap();
        let mut lines = text.lines();
        lines.find(|line| line.starts_with("leds ")).map(Into::into)
    }

    #[test]
    fn saved_colors_are_sent_once_and_again_only_after_a_failure() {
        let usb = std::env::temp_dir().join(format!("simrig-vrs-rim-leds-{}", std::process::id()));
        let _ = fs::remove_dir_all(&usb);
        fs::create_dir_all(&usb).unwrap();
        let saved = LedSettings {
            is_controlled: true,
            ..LedSettings::default()
        };
        fs::write(usb.join(FILE_NAME), saved.format()).unwrap();
        fs::write(usb.join(FAKE_DEVICE), fault::HELD).unwrap();
        let mut leds = RimLeds::new(usb.clone(), &usb.join("vrs.toml"));

        leds.send_saved_colors();
        assert_eq!(find_sent_colors(&usb), None);
        fs::write(usb.join(FAKE_DEVICE), "").unwrap();
        leds.send_saved_colors();
        assert_eq!(find_sent_colors(&usb), None, "too early");
        let Delivery::Waiting(Some(failure)) = &mut leds.delivery else {
            panic!("the rim has the colors")
        };
        assert_eq!(failure.error, ControlError::Held);
        failure.at -= RETRY_GAP;
        leds.send_saved_colors();
        assert!(find_sent_colors(&usb).is_some());

        fs::write(usb.join(FAKE_DEVICE), "").unwrap();
        leds.send_saved_colors();
        assert_eq!(find_sent_colors(&usb), None, "the rim has them already");
        let _ = fs::remove_dir_all(&usb);
    }
}
