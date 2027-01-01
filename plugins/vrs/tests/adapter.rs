//! End to end through the host: a fake VRS base, and the pedals and the R295 on their own USB.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

use simrig_host::testing::{PluginEnv, reason, step, until};
use simrig_host::{ApplyOutcome, Host, Image, Target};
use simrig_model::{
    CaveatReason, ComponentKind, ControlKind, CustomParam, ParamType, Persistence, ProcedureState,
    RimShape, Value,
};
use simrig_plugin_vrs::base::*;
use simrig_plugin_vrs::control::{FAKE_DEVICE, fault};
use simrig_plugin_vrs::models::{MODELS, VENDOR};
use simrig_plugin_vrs::profile::{Profile, ProfileNumber, SIMRIG_PROFILE};
use simrig_plugin_vrs::{base, rim};

fn env(name: &str) -> PluginEnv {
    PluginEnv::new(
        Path::new(env!("CARGO_MANIFEST_DIR")),
        "vrs",
        Path::new(env!("CARGO_BIN_EXE_simrig-plugin-vrs")),
        name,
        &["universal-pidff"],
    )
}

/// The settings of the fake base, as fields and values: 1080°, in the advanced filter mode.
const VALUES: &[(u32, u32)] = &[
    (3, 1080),
    (6, 80),
    (7, 3),
    (8, 10),
    (9, 0),
    (10, 5),
    (11, 0),
    (12, 2),
    (13, 2),
    (14, 2),
    (15, 1),
    (17, 0),
    (18, 0),
    (19, 1),
    (20, 100),
    (21, 3),
    (22, 900),
    (23, 0),
    (24, 12),
    (30, 2),
    (31, 90),
    (32, 100),
    (33, 50),
    (34, 0),
    (35, 1000),
    (36, 0),
    (37, 1000),
];

/// A profile with these values.
fn profile(number: u8, name: &str, values: &[(u32, u32)]) -> Vec<u8> {
    let mut message = vec![0x0a, name.len() as u8 + 4, 0x08, number];
    message.extend([0x12, name.len() as u8]);
    message.extend(name.as_bytes());
    for (field, value) in values {
        for mut number in [field << 3, *value] {
            while number >= 0x80 {
                message.push(number as u8 | 0x80);
                number >>= 7;
            }
            message.push(number as u8);
        }
    }
    message
}

fn format_line(name: &str, bytes: &[u8]) -> String {
    let hex: String = bytes.iter().map(|b| format!(" {b:02x}")).collect();
    format!("{name}{hex}\n")
}

/// A device plugged in, with its settings in the file of a fake one.
struct Fake {
    env: PluginEnv,
    hid: PathBuf,
    usb: &'static str,
    /// The end of the address of its component.
    component: &'static str,
}

impl Fake {
    fn file(&self) -> PathBuf {
        self.env.root.join("usb").join(self.usb).join(FAKE_DEVICE)
    }

    fn set_lines(&self, lines: &[(&str, &[u8])]) {
        let text: String = lines
            .iter()
            .map(|(n, bytes)| format_line(n, bytes))
            .collect();
        fs::write(self.file(), text).unwrap();
    }

    /// Adds a line to the fake device, or changes one, as another program would.
    fn set_line(&self, name: &str, bytes: &[u8]) {
        self.remove_line(name);
        let text = fs::read_to_string(self.file()).unwrap();
        fs::write(self.file(), text + &format_line(name, bytes)).unwrap();
    }

    /// A line of the fake device.
    fn line(&self, name: &str) -> Option<String> {
        let text = fs::read_to_string(self.file()).unwrap();
        let mut lines = text.lines().filter_map(|line| line.split_once(' '));
        lines.find(|(n, _)| *n == name).map(|(_, c)| c.to_string())
    }

    /// A profile of the fake device: `profile-4`, or `saved-profile-4` for the one in its memory.
    fn profile(&self, name: &str) -> Option<Profile> {
        let line = self.line(name)?;
        let bytes = line.split(' ').map(|b| u8::from_str_radix(b, 16).unwrap());
        Profile::parse(bytes.collect())
    }

    fn remove_line(&self, name: &str) {
        let text = fs::read_to_string(self.file()).unwrap();
        let others = text.lines().filter(|l| l.split(' ').next() != Some(name));
        let text: String = others.map(|line| format!("{line}\n")).collect();
        fs::write(self.file(), text).unwrap();
    }

    fn start(&self) -> (Host, String) {
        let mut host = self.env.start();
        until(&mut host, self.component, |h| !h.components().is_empty());
        let address = host.find(self.component).unwrap().address.clone();
        (host, address)
    }
}

/// A base plugged in, a quarter turn to the right.
fn plug_base(name: &str) -> Fake {
    let env = env(name);
    let hid = env.plug(
        "1-8",
        VENDOR,
        base::PRODUCT,
        "VRS DirectForce Pro Wheel Base",
        "1-8:1.0/0003:0483:A355.0007",
        Some("hid-universal-pidff"),
    );
    env.input(&hid, "abs 0 49151 0 65535\nff gain autocenter\n");
    Fake {
        env,
        hid,
        usb: "1-8",
        component: "base",
    }
}

/// A base that uses the profile of SimRig, number 4 of 0 to 6.
fn plug_base_with_settings(name: &str, firmware_minor: u8, values: &[(u32, u32)]) -> Fake {
    plug_base_with_profile(name, SIMRIG_PROFILE, firmware_minor, values)
}

/// A base whose profile in use has this name.
fn plug_base_with_profile(
    name: &str,
    profile_name: &str,
    firmware_minor: u8,
    values: &[(u32, u32)],
) -> Fake {
    let base = plug_base(name);
    base.set_lines(&[
        (
            "versions",
            &[0x0a, 2, 8, 4, 0x12, 4, 8, 1, 0x10, firmware_minor],
        ),
        ("header", &[8, 7, 0x10, 4, 0x18, 100]),
        ("profile-4", &profile(4, profile_name, values)),
        ("profile-6", &profile(6, "Last", &[(3, 900), (8, 20)])),
    ]);
    for number in [0, 1, 2, 3, 5] {
        let name = format!("Profile {number}");
        base.set_line(
            &format!("profile-{number}"),
            &profile(number, &name, &[(8, 0)]),
        );
    }
    base
}

/// The profile of a new R295.
const RIM_PROFILE: &[u8] = &[
    0x0a, 9, 0x12, 7, b'D', b'e', b'f', b'a', b'u', b'l', b't', // the header
    0x10, 5, 0x18, 5, 0x20, 5, 0x28, 5, // the dead zones
    0x30, 0, 0x38, 1, // dual clutch, the right one is the master
    0x45, 0, 0, 0x48, 0x42, // the bite point, 50.0
    0x48, 0, 0x50, 0, 0x58, 1, // the left and right rotary, the pulse width
    0x65, 0, 0, 0xf0, 0x41, // the attack point, 30.0
    0x6d, 0, 0, 0x20, 0x41, // the hysteresis, 10.0
    0x70, 10, 0x78, 0, 0x80, 1, 1, // the brightness, a byte, the center rotary
    0x88, 1, 0, 0x90, 1, 0, // the alt buttons
];

/// An R295 as it is new, with its clutch pulled.
fn plug_rim(name: &str, firmware_minor: u8) -> Fake {
    let env = env(name);
    let hid = env.plug(
        "1-9",
        VENDOR,
        rim::PRODUCT,
        "VRS R295 [USB]",
        "1-9:1.0/0003:0483:A44C.0008",
        Some("hid-generic"),
    );
    // Buttons of both ranges: BTN_JOYSTICK and BTN_TRIGGER_HAPPY.
    env.input(
        &hid,
        "abs 0 65535 0 65535\nabs 1 0 0 65535\nkey 288 0\nkey 704 1\n",
    );
    let rim = Fake {
        env,
        hid,
        usb: "1-9",
        component: "wheel",
    };
    rim.set_lines(&[
        (
            "versions",
            &[0x0a, 2, 8, 3, 0x12, 4, 8, 1, 0x10, firmware_minor],
        ),
        // One profile, number 0: as in a message of the real one, the 0 is left out.
        ("header", &[8, 1, 0x18, 100, 0x20, 1]),
        ("profile-0", RIM_PROFILE),
    ]);
    rim
}

fn custom(host: &mut Host, address: &str, id: &str) -> CustomParam {
    let description = host.describe(address).unwrap();
    description.custom_param(id).unwrap().clone()
}

fn custom_reason(host: &mut Host, address: &str, id: &str) -> String {
    let param = custom(host, address, id);
    match param.availability {
        simrig_model::Support::Supported(()) => String::new(),
        simrig_model::Support::Unsupported(u) => u.explain(),
    }
}

#[test]
fn a_base_and_its_settings() {
    let base = plug_base_with_settings("base", 27, VALUES);
    let (mut host, address) = base.start();
    // VRS rims are USB devices of their own: the base gives none.
    assert_eq!(host.components().len(), 1);
    let component = host.find(&address).unwrap().clone();
    assert_eq!(component.description.kind, ComponentKind::WheelBase);
    assert_eq!(component.description.name, "VRS DirectForce Pro");

    // Shown over the rotation of the base: a quarter of 1080°.
    let inputs = host.read_inputs(&address).unwrap();
    let Some(Value::Float(angle)) = inputs.get("angle") else {
        panic!("{inputs:?}")
    };
    assert!((angle - 270.0).abs() < 0.1, "{angle}");
    assert_eq!(
        inputs.get("firmware"),
        Some(&Value::Text("1.27 (hardware 4.0)".into()))
    );
    assert_eq!(
        inputs.get("status"),
        Some(&Value::Text("ok, profile \"__SimRig__Gen\"".into()))
    );

    let rotation = host.param(&address, "rotation").unwrap();
    assert_eq!(rotation.value, Value::Float(1080.0));
    assert!(
        matches!(rotation.ty, ParamType::Float { min, max, .. } if (min, max) == (180.0, 2160.0))
    );
    assert_eq!(rotation.persistence, Persistence::Persistent);
    assert!(rotation.caveat.is_none());
    for (item, value) in [
        ("ffb_strength", 80.0),
        ("natural_damper", 10.0),
        ("natural_friction", 0.0),
        ("natural_inertia", 5.0),
    ] {
        let spec = host.param(&address, item).unwrap();
        assert_eq!(spec.value, Value::Float(value), "{item}");
    }
    let source = custom(&mut host, &address, "damper_source");
    assert_eq!(source.value, Value::Choice("both".into()));
    assert!(reason(&mut host, &address, "test_effect").is_empty());
}

#[test]
fn a_change_is_live_and_saved_only_when_asked() {
    let base = plug_base_with_settings("change", 27, VALUES);
    let (mut host, address) = base.start();
    let before = base.profile("profile-4").unwrap();

    host.set(&address, "rotation", Value::Float(540.0)).unwrap();
    host.set(
        &address,
        "custom.damper_source",
        Value::Choice("game".into()),
    )
    .unwrap();
    host.set(&address, "custom.soft_end_stop", Value::Bool(true))
        .unwrap();
    // What is not changed stays as it was, the torque limit too. The base narrows the software end
    // stop with the rotation.
    let expected = before
        .with(ROTATION_DEGREES, 540)
        .and_then(|p| p.with(SOFT_END_STOP_DEGREES, 540))
        .and_then(|p| p.with(DAMPING_OVERRIDE, 1))
        .and_then(|p| p.with(IS_SOFT_END_STOP_ENABLED, 1));
    assert_eq!(base.profile("profile-4"), expected);
    assert_eq!(base.line("saved-profile-4"), None);
    // The angle follows the new rotation at once.
    let inputs = host.read_inputs(&address).unwrap();
    let Some(Value::Float(angle)) = inputs.get("angle") else {
        panic!("{inputs:?}")
    };
    assert!((angle - 135.0).abs() < 0.1, "{angle}");

    // The app saves every changed setting: the memory is written once.
    for item in ["rotation", "custom.damper_source", "custom.soft_end_stop"] {
        host.save(&address, item).unwrap();
    }
    assert_eq!(base.profile("saved-profile-4"), expected);
    assert_eq!(base.line("saves").as_deref(), Some("1"));

    host.set(&address, "rotation", Value::Float(900.0)).unwrap();
    host.save(&address, "rotation").unwrap();
    assert_eq!(base.line("saves").as_deref(), Some("2"));
}

/// The memory wears: a base that does not confirm a save gets it once, not once per setting.
#[test]
fn a_save_without_an_answer_is_not_sent_again() {
    let base = plug_base_with_settings("silent", 27, VALUES);
    let (mut host, address) = base.start();
    host.set(&address, "rotation", Value::Float(540.0)).unwrap();
    host.set(&address, "natural_damper", Value::Float(20.0))
        .unwrap();
    base.set_line(fault::SILENT, &[]);
    for item in ["rotation", "natural_damper"] {
        let error = host.save(&address, item).unwrap_err();
        assert!(error.to_string().contains("did not answer"), "{error}");
    }
    assert_eq!(base.line("saves").as_deref(), Some("1"));
}

/// Nothing was written: the next try goes to the base.
#[test]
fn a_save_refused_by_another_program_can_be_tried_again() {
    let base = plug_base_with_settings("busy", 27, VALUES);
    let (mut host, address) = base.start();
    let free = fs::read_to_string(base.file()).unwrap();
    base.set_line(fault::HELD, &[]);
    let error = host.save(&address, "rotation").unwrap_err();
    assert!(error.to_string().contains("Another program"), "{error}");
    fs::write(base.file(), free).unwrap();
    host.save(&address, "rotation").unwrap();
    assert_eq!(base.line("saves").as_deref(), Some("1"));
}

/// The same value is written again when another program saved a different one in between.
#[test]
fn a_save_after_another_program_is_not_skipped() {
    let base = plug_base_with_settings("between", 27, VALUES);
    let (mut host, address) = base.start();
    let mut save_strength = |strength: f64| {
        host.set(&address, "ffb_strength", Value::Float(strength))
            .unwrap();
        host.save(&address, "ffb_strength").unwrap();
        let saved = base.profile("saved-profile-4").unwrap();
        saved.get(FFB_FORCE)
    };
    assert_eq!(save_strength(40.0), Some(40));
    let other = base.profile("profile-4").unwrap();
    let other = other.with(FFB_FORCE, 100).unwrap();
    base.set_line("profile-4", other.message());
    base.set_line("saved-profile-4", other.message());
    assert_eq!(save_strength(40.0), Some(40));
    assert_eq!(base.line("saves").as_deref(), Some("2"));
}

#[test]
fn each_filter_mode_has_its_settings() {
    let base = plug_base_with_settings("filter", 27, VALUES);
    let (mut host, address) = base.start();
    let mut availability = |mode: Option<&str>| {
        if let Some(mode) = mode {
            host.set(&address, "custom.filter_mode", Value::Choice(mode.into()))
                .unwrap();
        }
        [
            "smoothing",
            "slew_rate",
            "motor_slew_rate",
            "low_pass_cutoff",
        ]
        .map(|id| custom_reason(&mut host, &address, id).is_empty())
    };
    assert_eq!(availability(None), [false, false, true, true]);
    assert_eq!(availability(Some("basic")), [false; 4]);
    assert_eq!(availability(Some("legacy")), [true, true, false, false]);

    let why = custom_reason(&mut host, &address, "low_pass_cutoff");
    assert_eq!(why, "Available when the filter mode is advanced.");
    let set = host.set(&address, "custom.low_pass_cutoff", Value::Float(100.0));
    assert!(set.is_err());
    host.set(&address, "custom.slew_rate", Value::Choice("quiet".into()))
        .unwrap();
    let profile = base.profile("profile-4").unwrap();
    assert_eq!(profile.get(SLEW_RATE), Some(2));
    assert_eq!(profile.get(LOW_PASS_CUTOFF_FREQ), Some(1000));
}

/// The base makes the software end stop as narrow as the rotation, and never wider again by itself.
/// Undo and presets set the end stop before the rotation: they get both back all the same.
#[test]
fn the_software_end_stop_follows_the_rotation_and_comes_back() {
    let base = plug_base_with_settings("end-stop", 27, VALUES);
    let (mut host, address) = base.start();
    let end_stop = "custom.soft_end_stop_rotation";
    let mut set = |item: &str, degrees: f64| {
        host.set(&address, item, Value::Float(degrees)).unwrap();
        let profile = base.profile("profile-4").unwrap();
        (
            profile.get(ROTATION_DEGREES).unwrap(),
            profile.get(SOFT_END_STOP_DEGREES).unwrap(),
        )
    };
    assert_eq!(set("rotation", 540.0), (540, 540));
    assert_eq!(set("rotation", 720.0), (720, 720));
    assert_eq!(set("rotation", 1080.0), (1080, 900));

    assert_eq!(set("rotation", 540.0), (540, 540));
    assert_eq!(set(end_stop, 900.0), (540, 540));
    assert_eq!(set("rotation", 1080.0), (1080, 900));

    // A narrower one is meant: it stays.
    assert_eq!(set("rotation", 540.0), (540, 540));
    assert_eq!(set(end_stop, 360.0), (540, 360));
    assert_eq!(set("rotation", 1080.0), (1080, 360));

    // Another setting in between changes nothing.
    assert_eq!(set(end_stop, 900.0), (1080, 900));
    assert_eq!(set("rotation", 540.0), (540, 540));
    assert_eq!(set("natural_damper", 20.0), (540, 540));
    assert_eq!(set("rotation", 1080.0), (1080, 900));

    // Another program sets one: then that one is meant.
    let set_elsewhere = |field, degrees| {
        let other = base.profile("profile-4").unwrap();
        let other = other.with(field, degrees).unwrap();
        base.set_line("profile-4", other.message());
    };
    assert_eq!(set("rotation", 540.0), (540, 540));
    set_elsewhere(SOFT_END_STOP_DEGREES, 300);
    assert_eq!(set("rotation", 1080.0), (1080, 300));
    assert_eq!(set(end_stop, 900.0), (1080, 900));
    assert_eq!(set("rotation", 540.0), (540, 540));
    set_elsewhere(ROTATION_DEGREES, 720);
    assert_eq!(set("natural_damper", 30.0), (720, 540));
    set_elsewhere(SOFT_END_STOP_DEGREES, 720);
    assert_eq!(set("rotation", 1080.0), (1080, 720));

    // What is shown is what the base has.
    assert_eq!(set(end_stop, 2000.0), (1080, 1080));
    let shown = custom(&mut host, &address, "soft_end_stop_rotation");
    assert_eq!(shown.value, Value::Float(1080.0));
}

/// Runs the procedure that copies a profile to the one of SimRig. Returns the message at its end.
fn copy_profile(host: &mut Host, target: &Target, label: &str, source: Option<&str>) -> String {
    let procedures = host.procedures(target).unwrap();
    let procedure = procedures.iter().find(|p| p.label == label).unwrap();
    assert!(procedure.availability.is_supported());
    let (session, state) = host.start_procedure(target, &procedure.id).unwrap();
    let ProcedureState::Step(step) = state else {
        panic!("{state:?}")
    };
    let mut values = step.defaults();
    // SimRig's own profile is not one to copy.
    assert!(!format!("{step:?}").contains(&format!("label: \"{SIMRIG_PROFILE}")));
    if let Some(source) = source {
        values.insert("source".into(), Value::Choice(source.into()));
    }
    let state = host.submit_procedure(&session, "copy", values).unwrap();
    let ProcedureState::Finished { message } = state else {
        panic!("{state:?}")
    };
    message.unwrap()
}

/// The profiles of the user are not changed: SimRig asks for one of its own, a copy.
#[test]
fn a_base_gets_a_profile_of_simrig() {
    let base = plug_base_with_profile("add", "Mine", 27, VALUES);
    let (mut host, address) = base.start();
    let before = fs::read_to_string(base.file()).unwrap();
    for item in ["rotation", "ffb_strength"] {
        let why = reason(&mut host, &address, item);
        assert!(why.contains("Requires a SimRig profile"), "{why}");
        assert!(host.set(&address, item, Value::Float(50.0)).is_err());
    }
    let why = custom_reason(&mut host, &address, "filter_mode");
    assert!(why.contains("Set up the SimRig profile"), "{why}");
    // What the base uses is shown all the same.
    let inputs = host.read_inputs(&address).unwrap();
    let status = Value::Text("ok, profile \"Mine\"".into());
    assert_eq!(inputs.get("status"), Some(&status));
    let Some(Value::Float(angle)) = inputs.get("angle") else {
        panic!("{inputs:?}")
    };
    assert!((angle - 270.0).abs() < 0.1, "{angle}");
    assert_eq!(fs::read_to_string(base.file()).unwrap(), before);

    let target = Target::Component(address.clone());
    let message = copy_profile(&mut host, &target, "Set up the SimRig profile", None);
    assert!(message.contains("\"Mine\""), "{message}");
    until(&mut host, "settings", |h| {
        h.find("base").is_ok_and(|c| {
            let filter_mode = c.description.custom_param("filter_mode");
            filter_mode.is_some_and(|p| p.availability.is_supported())
        })
    });
    let rotation = host.param(&address, "rotation").unwrap();
    assert_eq!(rotation.value, Value::Float(1080.0));
    host.set(&address, "rotation", Value::Float(540.0)).unwrap();
    host.save(&address, "rotation").unwrap();
    for name in ["profile-7", "saved-profile-7"] {
        let own = base.profile(name).unwrap();
        assert!(own.is_simrig_profile());
        assert_eq!(own.get(ROTATION_DEGREES), Some(540));
    }
    for name in ["profile-4", "profile-6"] {
        assert!(before.contains(&format!("{name} {}\n", base.line(name).unwrap())));
        assert_eq!(base.line(&format!("saved-{name}")), None);
    }
    assert_eq!(base.line("header").as_deref(), Some("08 08 10 07 18 64"));
    assert_eq!(base.line("saved-header"), base.line("header"));
}

/// Another copy replaces the settings, and what was meant before it is forgotten.
#[test]
fn a_profile_can_be_copied_again() {
    let base = plug_base_with_settings("copy", 27, VALUES);
    let other = [(3, 540), (8, 33), (22, 540)];
    base.set_line("profile-2", &profile(2, "Other", &other));
    let (mut host, address) = base.start();
    // The software end stop of 900° comes back with a wider rotation, but not in the copy.
    host.set(&address, "rotation", Value::Float(540.0)).unwrap();
    let target = Target::Device {
        plugin: "vrs".into(),
        device: "usb-0483-a355".into(),
    };
    let label = "Copy a profile to the SimRig profile";
    copy_profile(&mut host, &target, label, Some("2"));
    host.set(&address, "rotation", Value::Float(1080.0))
        .unwrap();
    let own = base.profile("profile-4").unwrap();
    assert!(own.is_simrig_profile());
    assert_eq!(own.get(DAMPING), Some(33));
    assert_eq!(own.get(ROTATION_DEGREES), Some(1080));
    assert_eq!(own.get(SOFT_END_STOP_DEGREES), Some(540));
    let source = base.profile("profile-2").unwrap();
    assert_eq!(source.message(), profile(2, "Other", &other));
}

/// A profile without a name can be copied like the others.
#[test]
fn a_profile_without_a_name_is_shown_by_its_number() {
    let base = plug_base_with_profile("unnamed", "", 27, VALUES);
    let (mut host, address) = base.start();
    let target = Target::Component(address);
    let (_, outcome) = host.start_procedure(&target, "set-up-profile").unwrap();
    assert!(
        format!("{outcome:?}").contains("No name, number 4 (in use)"),
        "{outcome:?}"
    );
    let message = copy_profile(&mut host, &target, "Set up the SimRig profile", Some("4"));
    assert!(message.contains("No name, number 4"), "{message}");
}

/// SimRig chooses its profile when it starts, and not again: a choice in VRS One stays.
#[test]
fn the_simrig_profile_is_chosen_at_the_start_only() {
    const OTHER: &[u8] = &[8, 7, 0x10, 6, 0x18, 100];
    let base = plug_base_with_settings("choice", 27, VALUES);
    base.set_line("header", OTHER);
    let header = |name: &str| base.line(name).unwrap();
    let (mut host, address) = base.start();
    assert_eq!(header("header"), "08 07 10 04 18 64");
    assert_eq!(header("saved-header"), "08 07 10 04 18 64");
    assert!(reason(&mut host, &address, "rotation").is_empty());
    let preset = host.capture_preset("mine").unwrap();
    assert!(!preset.kinds.is_empty());

    base.set_line("header", OTHER);
    let before = fs::read_to_string(base.file()).unwrap();
    let error = host
        .set(&address, "rotation", Value::Float(540.0))
        .unwrap_err();
    assert!(error.to_string().contains("another profile"), "{error}");
    let why = reason(&mut host, &address, "rotation");
    assert!(why.contains("uses the profile \"Last\""), "{why}");
    assert!(why.contains("start SimRig again"), "{why}");
    // A preset does not go to the profile of the user.
    for entry in host.apply_preset(&preset) {
        assert!(
            matches!(entry.outcome, ApplyOutcome::Ignored(_)),
            "{entry:?}"
        );
    }
    assert_eq!(fs::read_to_string(base.file()).unwrap(), before);

    // The user goes back to SimRig's profile in VRS One, or starts SimRig again.
    base.set_line("header", &[8, 7, 0x10, 4, 0x18, 100]);
    wait_for_settings(&mut host, &address);
    base.set_line("header", OTHER);
    drop(host);
    let (mut host, address) = base.start();
    assert!(reason(&mut host, &address, "rotation").is_empty());
    assert_eq!(header("header"), "08 07 10 04 18 64");
}

/// Looks at the settings, as an open screen does, until SimRig can change them.
fn wait_for_settings(host: &mut Host, address: &str) {
    for _ in 0..40 {
        if reason(host, address, "rotation").is_empty() {
            return;
        }
        thread::sleep(Duration::from_millis(100));
    }
    panic!("{}", reason(host, address, "rotation"));
}

/// The base got the choice and did not confirm it: its memory is not written again and again.
#[test]
fn an_unconfirmed_choice_is_not_repeated() {
    let base = plug_base_with_settings("unconfirmed", 27, VALUES);
    base.set_line("header", &[8, 7, 0x10, 6, 0x18, 100]);
    base.set_line(fault::SILENT, &[]);
    let (mut host, address) = base.start();
    assert_eq!(base.line("saves").as_deref(), Some("1"));
    // The base forgets the choice before SimRig looks again.
    base.set_line("header", &[8, 7, 0x10, 6, 0x18, 100]);
    thread::sleep(Duration::from_millis(2100));
    let why = reason(&mut host, &address, "rotation");
    assert!(why.contains("uses the profile \"Last\""), "{why}");
    assert_eq!(base.line("saves").as_deref(), Some("1"));
}

/// The base did not take the choice at the start: it does not get it a second time.
#[test]
fn a_failed_choice_is_not_repeated() {
    for fault in [fault::REFUSES_HEADER, fault::MUTE] {
        let base = plug_base_with_settings("failed", 27, VALUES);
        base.set_line("header", &[8, 7, 0x10, 6, 0x18, 100]);
        base.set_line(fault, &[]);
        let (mut host, address) = base.start();
        // It would take the next one.
        base.remove_line(fault);
        for _ in 0..2 {
            let why = reason(&mut host, &address, "rotation");
            assert!(why.contains("uses the profile \"Last\""), "{fault}: {why}");
            thread::sleep(Duration::from_millis(2100));
        }
        assert_eq!(base.line("header").as_deref(), Some("08 07 10 06 18 64"));
        assert_eq!(base.line("saves"), None);
    }
}

/// Nobody knows what a base has that stopped halfway: it gets nothing more, and the user reads
/// what to do. The base is in the app all the same, so the start did not take too long.
#[test]
fn a_base_that_stops_halfway_is_left_alone() {
    let base = plug_base_with_settings("stops", 27, VALUES);
    base.set_line("header", &[8, 7, 0x10, 6, 0x18, 100]);
    base.set_line(fault::STOPS, &[]);
    let (mut host, address) = base.start();
    check_base_is_left_alone(&base, &mut host, &address);
}

#[test]
fn a_base_that_stops_in_a_copy_is_left_alone() {
    let base = plug_base_with_profile("copy-stops", "Mine", 27, VALUES);
    let (mut host, address) = base.start();
    let target = Target::Component(address.clone());
    let (session, state) = host.start_procedure(&target, "set-up-profile").unwrap();
    let ProcedureState::Step(step) = state else {
        panic!("{state:?}")
    };
    base.set_line(fault::STOPS, &[]);
    // The step stays open after an error: a second try says the same.
    for _ in 0..2 {
        let error = host.submit_procedure(&session, "copy", step.defaults());
        let error = error.unwrap_err().to_string();
        assert!(error.contains("Switch it off and on"), "{error}");
    }
    check_base_is_left_alone(&base, &mut host, &address);
}

/// The base stopped halfway, and answers again.
fn check_base_is_left_alone(base: &Fake, host: &mut Host, address: &str) {
    base.remove_line(fault::STOPS);
    base.remove_line(fault::STOPPED);
    let before = fs::read_to_string(base.file()).unwrap();
    for _ in 0..2 {
        let why = reason(host, address, "rotation");
        assert!(why.contains("Switch it off and on"), "{why}");
        thread::sleep(Duration::from_millis(2100));
    }
    let procedures = host.procedures(&Target::Component(address.into())).unwrap();
    let procedure = procedures.iter().find(|p| p.id == "set-up-profile");
    assert!(!procedure.unwrap().availability.is_supported());
    assert_eq!(fs::read_to_string(base.file()).unwrap(), before);
}

/// The torque limit is shown, and nothing can change it.
#[test]
fn the_torque_limit_is_only_shown() {
    let base = plug_base_with_settings("torque", 27, VALUES);
    let (mut host, address) = base.start();
    let limit = custom(&mut host, &address, "torque_limit");
    assert_eq!(limit.value, Value::Float(12.0));
    let why = custom_reason(&mut host, &address, "torque_limit");
    assert!(why.contains("up to 12 Nm"), "{why}");
    let set = host.set(&address, "custom.torque_limit", Value::Float(20.0));
    assert!(set.is_err());
    let profile = base.profile("profile-4").unwrap();
    assert_eq!(profile.get(TORQUE_UPPER_BOUND), Some(12));
}

#[test]
fn another_firmware_is_marked_and_can_have_fewer_settings() {
    let without_filter: Vec<(u32, u32)> = VALUES.iter().copied().filter(|v| v.0 < 30).collect();
    let base = plug_base_with_settings("firmware", 20, &without_filter);
    let (mut host, address) = base.start();
    let caveat = host.param(&address, "rotation").unwrap().caveat.unwrap();
    assert!(caveat.explain().contains("this base has 1.20"));
    let why = custom_reason(&mut host, &address, "filter_mode");
    assert!(why.contains("firmware of the base does not have"), "{why}");
    // Without modes, the settings of the legacy one are used.
    assert!(custom_reason(&mut host, &address, "smoothing").is_empty());
}

/// While VRS One holds the base there are no settings, and they come back after it.
#[test]
fn a_base_held_by_another_program() {
    let base = plug_base_with_settings("held", 27, VALUES);
    let free = fs::read_to_string(base.file()).unwrap();
    // Another profile is chosen: SimRig's is, once the base is free.
    let free = free.replace("header 08 07 10 04", "header 08 07 10 06");
    fs::write(base.file(), format!("{free}held\n")).unwrap();
    let (mut host, address) = base.start();
    let why = reason(&mut host, &address, "rotation");
    assert!(why.contains("Another program"), "{why}");
    // A strength set through the driver would stay on top of the base's own one: not offered.
    let why = reason(&mut host, &address, "ffb_strength");
    assert!(why.contains("Another program"), "{why}");

    fs::write(base.file(), &free).unwrap();
    until(&mut host, "settings", |h| {
        h.find("base")
            .is_ok_and(|c| c.description.custom_param("torque_limit").is_some())
    });
    let strength = host.param(&address, "ffb_strength").unwrap();
    assert_eq!(strength.value, Value::Float(80.0));

    // Once the settings are known, a base held for a moment keeps them and refuses changes.
    base.set_line(fault::HELD, &[]);
    let error = host
        .set(&address, "rotation", Value::Float(540.0))
        .unwrap_err();
    assert!(error.to_string().contains("Another program"), "{error}");
    let rotation = host.param(&address, "rotation").unwrap();
    assert_eq!(rotation.value, Value::Float(1080.0));
}

/// The strength of a base whose firmware is too old for the settings goes through the driver.
#[test]
fn a_firmware_without_settings_still_has_a_strength() {
    let base = plug_base("old");
    fs::create_dir_all(base.hid.join("hidraw/hidraw7")).unwrap();
    fs::write(base.hid.join("report_descriptor"), [0x85, 0x01]).unwrap();
    let (mut host, address) = base.start();
    let why = reason(&mut host, &address, "rotation");
    assert!(why.contains("firmware of the base is too old"), "{why}");
    let strength = host.param(&address, "ffb_strength").unwrap();
    assert_eq!(strength.persistence, Persistence::Volatile);
    assert!(strength.caveat.is_some());
    host.set(&address, "ffb_strength", Value::Float(50.0))
        .unwrap();
    let forces = fs::read_to_string(base.hid.join("simrig-fake-ff")).unwrap();
    assert!(forces.contains("gain 32768"), "{forces}");
}

#[test]
fn a_base_without_a_settings_interface_still_works() {
    let base = plug_base("plain");
    let (mut host, address) = base.start();
    assert!(reason(&mut host, &address, "rotation").contains("no settings interface"));
    assert!(reason(&mut host, &address, "test_effect").is_empty());
    // Shown over its usual rotation, 900°.
    let inputs = host.read_inputs(&address).unwrap();
    let Some(Value::Float(angle)) = inputs.get("angle") else {
        panic!("{inputs:?}")
    };
    assert!((angle - 225.0).abs() < 0.1, "{angle}");
}

/// The input node is there but does not open: the reason is that, not the driver.
#[test]
fn a_base_that_does_not_open_says_why() {
    let base = plug_base("denied");
    fs::remove_file(base.hid.join("simrig-fake-input")).unwrap();
    let (mut host, address) = base.start();
    let why = reason(&mut host, &address, "angle");
    assert!(why.contains("input node"), "{why}");
    for item in ["test_effect", "stop_force"] {
        assert_eq!(reason(&mut host, &address, item), why, "{item}");
    }
}

/// Ctrl+C reaches the adapter too. Killed in the middle of an operation, it would leave the base
/// locked: it ends when the app closes its input.
#[test]
fn a_signal_does_not_stop_the_adapter() {
    let mut adapter = Command::new(env!("CARGO_BIN_EXE_simrig-plugin-vrs"))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    thread::sleep(Duration::from_millis(300));
    for signal in ["-INT", "-TERM", "-HUP"] {
        let kill = Command::new("kill")
            .args([signal, &adapter.id().to_string()])
            .status();
        assert!(kill.unwrap().success());
    }
    thread::sleep(Duration::from_millis(100));
    assert!(adapter.try_wait().unwrap().is_none());
    drop(adapter.stdin.take());
    assert!(adapter.wait().unwrap().success());
}

/// The vendor id is that of STMicroelectronics: other devices with it are not VRS's.
#[test]
fn another_device_with_the_vendor_id_is_not_taken() {
    let env = env("other");
    env.plug(
        "1-4",
        VENDOR,
        0x5740,
        "Virtual COM Port",
        "1-4:1.0/0003:0483:5740.0001",
        None,
    );
    let mut host = env.start();
    assert!(host.components().is_empty());
    host.choose_plugin("usb:0483:5740", Some("vrs")).unwrap();
    assert!(host.components().is_empty());
    let problems = host.problems();
    assert!(
        problems.iter().any(|p| p.contains("not a VRS device")),
        "{problems:?}"
    );
}

/// The VRS R295 on its own USB: a rim with buttons and one clutch axis, and no pedals.
#[test]
fn a_vrs_r295_is_a_steering_wheel_only() {
    let rim = plug_rim("r295", 9);
    let mut host = rim.env.start();
    until(&mut host, "rim", |h| !h.components().is_empty());
    assert_eq!(host.components().len(), 1);
    let rim = host.components()[0].clone();
    assert_eq!(rim.description.kind, ComponentKind::SteeringWheel);
    assert_eq!(rim.description.name, "VRS R295");
    assert_eq!(rim.description.model.as_deref(), Some("vrs/r295"));
    assert_eq!(rim.description.appearance.rim, Some(RimShape::Gt));
    match host.image(&rim.address).unwrap() {
        Image::Model(path) => assert!(path.ends_with("images/vrs-r295.svg"), "{path:?}"),
        other => panic!("not the plugin's own picture: {other:?}"),
    }
    let controls: Vec<(ControlKind, u32, Option<&str>)> = rim
        .description
        .controls
        .iter()
        .map(|c| (c.kind, c.number, c.label.as_deref()))
        .collect();
    assert_eq!(
        controls,
        [
            (ControlKind::Button, 1, Some("Left shifter")),
            (ControlKind::Button, 2, Some("Funky L down")),
            (ControlKind::Axis, 1, Some("Clutch")),
        ]
    );
    let inputs = host.read_inputs(&rim.address).unwrap();
    assert_eq!(
        inputs.get("buttons"),
        Some(&Value::Buttons(vec![false, true]))
    );
    assert_eq!(
        inputs.get("analog_paddles"),
        Some(&Value::Floats(vec![1.0]))
    );

    // Its axes are never pedals: nothing offers to map them.
    let target = Target::Device {
        plugin: "vrs".into(),
        device: "usb-0483-a44c".into(),
    };
    for procedures in [
        rim.description.procedures,
        host.procedures(&target).unwrap(),
    ] {
        let ids: Vec<&str> = procedures.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["set-up-profile"]);
    }
    assert!(host.start_procedure(&target, "map-pedals").is_err());
}

/// The rim gets a profile of SimRig, and the one of the user stays as it is.
#[test]
fn a_rim_gets_a_profile_of_simrig() {
    let rim = plug_rim("rim-add", 9);
    let (mut host, address) = rim.start();
    let why = reason(&mut host, &address, "analog_paddle_mode");
    assert!(why.contains("a SimRig profile in the rim"), "{why}");
    let why = custom_reason(&mut host, &address, "master_clutch");
    assert!(why.contains("Set up the SimRig profile"), "{why}");

    let target = Target::Component(address.clone());
    let message = copy_profile(&mut host, &target, "Set up the SimRig profile", None);
    assert!(message.contains("The rim uses"), "{message}");
    assert_eq!(
        rim.line("header").as_deref(),
        Some("08 02 10 01 18 64 20 01")
    );
    assert_eq!(rim.line("saved-header"), rim.line("header"));
    assert_eq!(rim.profile("profile-0").unwrap().message(), RIM_PROFILE);
    assert_eq!(rim.line("saved-profile-0"), None);
    let own = rim.profile("saved-profile-1").unwrap();
    assert!(own.is_simrig_profile());
    assert!(own.message().ends_with(&RIM_PROFILE[11..]));
}

/// A rim that uses a profile of SimRig already.
fn plug_rim_with_settings(name: &str) -> Fake {
    let rim = plug_rim(name, 9);
    let own = Profile::parse(RIM_PROFILE.to_vec()).unwrap();
    let number = ProfileNumber::parse(&[8, 1]).unwrap();
    let own = own.to_simrig_profile(number).unwrap();
    rim.set_line("profile-1", own.message());
    rim.set_line("header", &[8, 2, 0x10, 1, 0x18, 100, 0x20, 1]);
    rim
}

#[test]
fn a_rim_and_its_settings() {
    let rim = plug_rim_with_settings("rim-settings");
    let (mut host, address) = rim.start();
    let mode = host.param(&address, "analog_paddle_mode").unwrap();
    assert_eq!(mode.value, Value::Choice("dual".into()));
    assert!(mode.caveat.is_none());
    for (id, value) in [
        ("master_clutch", choice("right")),
        ("clutch_bite_point", Value::Float(50.0)),
        ("left_top_deadzone", Value::Float(5.0)),
        ("shifter_attack_point", Value::Float(30.0)),
        ("shifter_hysteresis", Value::Float(10.0)),
        ("left_rotary_mode", choice("encoder")),
        ("center_rotary_mode", choice("positions")),
        ("encoder_pulse_width", choice("30")),
        ("alt_button_1", choice("off")),
    ] {
        assert_eq!(custom(&mut host, &address, id).value, value, "{id}");
        assert!(custom_reason(&mut host, &address, id).is_empty(), "{id}");
    }

    for (id, is_partial) in [
        ("alt_button_1", true),
        ("alt_button_2", true),
        ("master_clutch", false),
    ] {
        let caveat = custom(&mut host, &address, id).caveat;
        let reason = caveat.map(|c| c.reason);
        assert_eq!(reason == Some(CaveatReason::Partial), is_partial, "{id}");
    }

    let before = rim.profile("profile-1").unwrap();
    for (item, value) in [
        ("custom.left_top_deadzone", Value::Float(20.0)),
        ("custom.clutch_bite_point", Value::Float(35.0)),
        ("custom.right_rotary_mode", choice("pulsed_positions")),
        ("custom.alt_button_1", choice("push_left_1")),
        ("custom.alt_button_2", choice("push_right_5")),
    ] {
        host.set(&address, item, value).unwrap();
    }
    let expected = before
        .with(rim::X_TOP_DEADZONE, 20)
        .and_then(|p| p.with(rim::CLUTCH_BITE_POINT, 35))
        .and_then(|p| p.with(rim::ROTARY_SWITCH_MODE_RIGHT, 2))
        .and_then(|p| p.with(rim::ALT_KEY_1, 2))
        .and_then(|p| p.with(rim::ALT_KEY_2, 11));
    assert_eq!(rim.profile("profile-1"), expected);
    assert_eq!(rim.line("saves"), None);
    host.save(&address, "custom.left_top_deadzone").unwrap();
    assert_eq!(rim.profile("saved-profile-1"), expected);
    assert_eq!(rim.profile("profile-0").unwrap().message(), RIM_PROFILE);
}

/// The colors of a new R295 as VRS One has them: the push buttons L1 to L5 and R1 to R5, and the
/// left, right and center rotary.
const STOCK_COLORS: [[u8; 3]; 13] = [
    [255, 255, 0],
    [0, 255, 0],
    [0, 0, 255],
    [170, 255, 255],
    [255, 0, 0],
    [0, 255, 255],
    [255, 255, 0],
    [255, 0, 255],
    [255, 170, 255],
    [255, 255, 0],
    [0, 255, 255],
    [0, 255, 0],
    [255, 0, 0],
];

/// What the rim gets for these colors: 60 LEDs, each as green, red, blue.
fn led_bytes(colors: [[u8; 3]; 13], brightness_percent: u32) -> String {
    let dark = [[0; 3]; 14];
    let rotaries = colors[10..].iter().flat_map(|color| [*color; 12]);
    let leds = colors[..10].iter().copied().chain(dark).chain(rotaries);
    let bytes: Vec<String> = leds
        .flat_map(|[red, green, blue]| [green, red, blue])
        .map(|level| (u32::from(level) * brightness_percent + 50) / 100)
        .map(|level| format!("{level:02x}"))
        .collect();
    bytes.join(" ")
}

const COLOR_CONTROL: &str = "custom.color_control";

fn choice(id: &str) -> Value {
    Value::Choice(id.into())
}

/// Off and on again, with SimRig started after it: the rim has its own colors.
fn restart_rim(rim: &Fake) -> (Host, String) {
    rim.remove_line("leds");
    rim.start()
}

/// Sets values and saves them, as the app does: first all the values, then all the saves.
fn set_and_save(host: &mut Host, address: &str, values: &[(&str, Value)]) {
    for (item, value) in values {
        host.set(address, item, value.clone()).unwrap();
    }
    for (item, _) in values {
        host.save(address, item).unwrap();
    }
}

/// The rim keeps its own colors until the user wants those of SimRig.
#[test]
fn the_leds_are_left_alone_until_simrig_controls_them() {
    let rim = plug_rim_with_settings("rim-leds-off");
    let (mut host, address) = rim.start();
    let control = custom(&mut host, &address, "color_control");
    assert_eq!(control.value, Value::Bool(false));
    assert_eq!(control.persistence, Persistence::Persistent);
    let why = reason(&mut host, &address, "led_brightness");
    assert!(why.contains("color control is on"), "{why}");
    let why = custom_reason(&mut host, &address, "led_push_left_1");
    assert!(why.contains("color control is on"), "{why}");
    assert_eq!(rim.line("leds"), None);
    assert!(host.problems().is_empty(), "{:?}", host.problems());

    host.set(&address, COLOR_CONTROL, Value::Bool(true))
        .unwrap();
    assert_eq!(rim.line("leds"), Some(led_bytes(STOCK_COLORS, 50)));
    for (id, color) in [
        ("led_push_left_1", "yellow"),
        ("led_push_right_4", "pink"),
        ("led_left_rotary", "cyan"),
        ("led_right_rotary", "green"),
        ("led_center_rotary", "red"),
    ] {
        let param = custom(&mut host, &address, id);
        assert_eq!(param.value, choice(color), "{id}");
        assert_eq!(param.persistence, Persistence::RestoredByApp, "{id}");
        let caveat = param.caveat.unwrap();
        assert_eq!(caveat.reason, CaveatReason::WriteOnly, "{id}");
    }
    let brightness = host.param(&address, "led_brightness").unwrap();
    assert_eq!(brightness.value, Value::Float(50.0));
    assert_eq!(brightness.persistence, Persistence::RestoredByApp);

    // Nothing is sent any more, and the colors are still there for the next time.
    host.set(&address, "custom.led_push_left_1", choice("red"))
        .unwrap();
    rim.remove_line("leds");
    host.set(&address, COLOR_CONTROL, Value::Bool(false))
        .unwrap();
    assert_eq!(rim.line("leds"), None);
    let shown = custom(&mut host, &address, "led_push_left_1").value;
    assert_eq!(shown, choice("red"));
}

/// The rim forgets its colors without power, so SimRig gives it the saved ones again.
#[test]
fn saved_led_colors_come_back_after_a_replug() {
    let rim = plug_rim_with_settings("rim-leds");
    let (mut host, address) = rim.start();
    let profile = rim.profile("profile-1");
    let mut colors = STOCK_COLORS;
    let on = (COLOR_CONTROL, Value::Bool(true));
    set_and_save(&mut host, &address, std::slice::from_ref(&on));
    colors[0] = [255, 0, 0];
    host.set(&address, "custom.led_push_left_1", choice("red"))
        .unwrap();
    assert_eq!(rim.line("leds"), Some(led_bytes(colors, 50)));

    drop(host);
    let (mut host, address) = restart_rim(&rim);
    let stock = led_bytes(STOCK_COLORS, 50);
    assert_eq!(rim.line("leds"), Some(stock), "nobody saved the red one");
    let values = [
        ("custom.led_push_left_1", choice("red")),
        ("custom.led_center_rotary", choice("blue")),
        ("led_brightness", Value::Float(20.0)),
    ];
    set_and_save(&mut host, &address, &values);
    assert_eq!(rim.line("saves"), None, "the memory of the rim has none");

    drop(host);
    let (mut host, address) = restart_rim(&rim);
    colors[12] = [0, 0, 255];
    assert_eq!(rim.line("leds"), Some(led_bytes(colors, 20)));
    let shown = custom(&mut host, &address, "led_center_rotary").value;
    assert_eq!(shown, choice("blue"));
    let brightness = host.param(&address, "led_brightness").unwrap();
    assert_eq!(brightness.value, Value::Float(20.0));
    assert_eq!(rim.profile("profile-1"), profile);

    set_and_save(&mut host, &address, &[(COLOR_CONTROL, Value::Bool(false))]);
    drop(host);
    let _running = restart_rim(&rim);
    assert_eq!(rim.line("leds"), None, "SimRig does not control them now");
}

/// A preset made before the user wanted the colors of SimRig does not send any.
#[test]
fn a_preset_has_the_led_colors_only_when_simrig_controls_them() {
    let rim = plug_rim_with_settings("rim-leds-preset");
    let (mut host, address) = rim.start();
    let without = host.capture_preset("Without").unwrap();
    for entry in host.apply_preset(&without) {
        assert!(!entry.item.contains("led_"), "{entry:?}");
    }
    assert_eq!(rim.line("leds"), None);

    let mut colors = STOCK_COLORS;
    colors[9] = [0, 0, 0];
    for (item, value) in [
        (COLOR_CONTROL, Value::Bool(true)),
        ("custom.led_push_right_5", choice("off")),
        ("led_brightness", Value::Float(100.0)),
    ] {
        host.set(&address, item, value).unwrap();
    }
    let with = host.capture_preset("With").unwrap();
    host.apply_preset(&without);
    rim.remove_line("leds");
    for entry in host.apply_preset(&with) {
        let expected = if entry.item.contains("led_") {
            ApplyOutcome::SavedByApp
        } else {
            ApplyOutcome::Saved
        };
        assert_eq!(entry.outcome, expected, "{}", entry.item);
    }
    assert_eq!(rim.line("leds"), Some(led_bytes(colors, 100)));
}

/// The colors are not in a profile of the rim: they need none of SimRig's. A firmware that SimRig was
/// not tried with is marked, as for the settings.
#[test]
fn the_leds_need_no_simrig_profile() {
    let rim = plug_rim("rim-leds-no-profile", 10);
    let (mut host, address) = rim.start();
    host.set(&address, COLOR_CONTROL, Value::Bool(true))
        .unwrap();
    assert_eq!(rim.line("leds"), Some(led_bytes(STOCK_COLORS, 50)));
    let caveat = host.param(&address, "led_brightness").unwrap().caveat;
    let detail = caveat.and_then(|caveat| caveat.detail).unwrap();
    assert!(detail.contains("Tried with firmware 1.9 only"), "{detail}");
    assert_eq!(rim.profile("profile-0").unwrap().message(), RIM_PROFILE);
}

/// A color that the rim did not get is not shown.
#[test]
fn led_colors_are_not_changed_while_another_program_has_the_rim() {
    let rim = plug_rim_with_settings("rim-leds-held");
    let (mut host, address) = rim.start();
    let item = "custom.led_push_left_1";
    host.set(&address, COLOR_CONTROL, Value::Bool(true))
        .unwrap();
    rim.set_line(fault::HELD, &[]);
    let error = host.set(&address, item, choice("blue")).unwrap_err();
    assert!(error.to_string().contains("Another program"), "{error}");
    let shown = custom(&mut host, &address, "led_push_left_1").value;
    assert_eq!(shown, choice("yellow"));
}

/// The number of the command could mean something else to it.
#[test]
fn a_rim_with_an_older_firmware_gets_no_saved_led_colors() {
    let rim = plug_rim_with_settings("rim-leds-old");
    let (mut host, address) = rim.start();
    set_and_save(&mut host, &address, &[(COLOR_CONTROL, Value::Bool(true))]);
    drop(host);
    rim.set_line("versions", &[0x0a, 2, 8, 3, 0x12, 4, 8, 1, 0x10, 8]);
    let (mut host, address) = restart_rim(&rim);
    for id in ["color_control", "led_push_left_1"] {
        let why = custom_reason(&mut host, &address, id);
        assert!(why.contains("firmware of the rim is too old"), "{why}");
    }
    // Time for the looks at the device that follow.
    thread::sleep(Duration::from_millis(600));
    host.poll();
    assert_eq!(rim.line("leds"), None);
}

/// Two axes when the paddles are independent, and then no bite point.
#[test]
fn independent_clutches_are_two_paddles() {
    let rim = plug_rim_with_settings("rim-paddles");
    let (mut host, address) = rim.start();
    let list_paddles = |host: &mut Host| -> (Vec<String>, Option<Value>) {
        let description = host.describe(&address).unwrap();
        let axes = description
            .controls
            .iter()
            .filter(|c| c.kind == ControlKind::Axis);
        let labels = axes.filter_map(|c| c.label.clone()).collect();
        let mut inputs = host.read_inputs(&address).unwrap();
        (labels, inputs.remove("analog_paddles"))
    };
    let (labels, values) = list_paddles(&mut host);
    assert_eq!(labels, ["Clutch"]);
    assert_eq!(values, Some(Value::Floats(vec![1.0])));

    let mode = |id: &str| Value::Choice(id.into());
    host.set(&address, "analog_paddle_mode", mode("independent"))
        .unwrap();
    let (labels, values) = list_paddles(&mut host);
    assert_eq!(labels, ["Left clutch", "Right clutch"]);
    assert_eq!(values, Some(Value::Floats(vec![1.0, 0.0])));
    let why = custom_reason(&mut host, &address, "clutch_bite_point");
    assert_eq!(why, "Available when the analog paddle mode is dual.");

    host.set(&address, "analog_paddle_mode", mode("dual"))
        .unwrap();
    assert!(custom_reason(&mut host, &address, "clutch_bite_point").is_empty());
}

/// The rim keeps the attack point half the hysteresis away from both ends, and does not move it
/// back by itself. Undo and presets set the attack point first: they get both back all the same.
#[test]
fn the_attack_point_follows_the_hysteresis_and_comes_back() {
    let rim = plug_rim_with_settings("rim-shifters");
    let (mut host, address) = rim.start();
    let (attack, hysteresis) = ("custom.shifter_attack_point", "custom.shifter_hysteresis");
    let mut set = |item: &str, percent: f64| {
        host.set(&address, item, Value::Float(percent)).unwrap();
        let profile = rim.profile("profile-1").unwrap();
        (
            profile.get(rim::SHIFTERS_ATTACK_POINT).unwrap(),
            profile.get(rim::SHIFTERS_HYSTERESIS).unwrap(),
        )
    };
    assert_eq!(set(attack, 0.0), (5, 10));
    assert_eq!(set(hysteresis, 40.0), (20, 40));
    assert_eq!(set(hysteresis, 10.0), (5, 10));
    assert_eq!(set(attack, 100.0), (95, 10));
    // An odd one: the half is rounded to the safe side.
    assert_eq!(set(hysteresis, 11.0), (94, 11));
    assert_eq!(set(attack, 50.0), (50, 11));
    assert_eq!(set(hysteresis, 40.0), (50, 40));
}

/// The rim moved the attack point to half of an odd hysteresis: 5.5.
#[test]
fn an_attack_point_with_decimals() {
    let rim = plug_rim_with_settings("rim-decimals");
    let own = rim.profile("profile-1").unwrap();
    let own = own.with(rim::SHIFTERS_HYSTERESIS, 11).unwrap();
    let replace = |message: &[u8], from: f32, to: f32| {
        let from = from.to_le_bytes();
        let at = message.windows(4).position(|bytes| bytes == from).unwrap();
        [&message[..at], &to.to_le_bytes(), &message[at + 4..]].concat()
    };
    let own = replace(own.message(), 30.0, 5.5);
    rim.set_line("profile-1", &own);
    let (mut host, address) = rim.start();

    // Another setting leaves it as it is.
    host.set(&address, "custom.left_top_deadzone", Value::Float(11.0))
        .unwrap();
    let own = Profile::parse(own).unwrap();
    let own = own.with(rim::X_TOP_DEADZONE, 11).unwrap();
    assert_eq!(rim.profile("profile-1").as_ref(), Some(&own));

    // The rim would not take 5.5 with 12: SimRig sends the whole number that fits.
    let hysteresis = "custom.shifter_hysteresis";
    host.set(&address, hysteresis, Value::Float(12.0)).unwrap();
    let own = own.with(rim::SHIFTERS_HYSTERESIS, 12).unwrap();
    let own = replace(own.message(), 5.5, 6.0);
    assert_eq!(rim.profile("profile-1").unwrap().message(), own);
}

/// A change of profile that stopped, on a rim that kept its power, leaves a profile that was never
/// written. SimRig neither offers it nor writes it to the memory of the rim.
#[test]
fn a_profile_that_was_never_written_is_not_copied() {
    for (name, header) in [
        ("rim-unwritten", &[8, 2, 0x18, 100, 0x20, 1][..]),
        ("rim-unwritten-active", &[8, 2, 0x10, 1, 0x18, 100, 0x20, 1]),
    ] {
        let rim = plug_rim(name, 9);
        rim.set_line("header", header);
        let before = fs::read_to_string(rim.file()).unwrap();
        let (mut host, address) = rim.start();
        let target = Target::Component(address);
        let error = host.start_procedure(&target, "set-up-profile").unwrap_err();
        assert!(error.to_string().contains("was never written"), "{error}");
        assert!(error.to_string().contains("Disconnect it"), "{error}");
        assert_eq!(fs::read_to_string(rim.file()).unwrap(), before);
    }
}

/// VRS One reads no settings from an older firmware: neither does SimRig, and it writes nothing.
#[test]
fn a_rim_with_an_older_firmware_has_no_settings() {
    let rim = plug_rim_with_settings("rim-old");
    rim.set_line("versions", &[0x0a, 2, 8, 3, 0x12, 4, 8, 1, 0x10, 8]);
    // Another profile is in use: SimRig would choose its own.
    rim.set_line("header", &[8, 2, 0x18, 100, 0x20, 1]);
    let before = fs::read_to_string(rim.file()).unwrap();
    let (mut host, address) = rim.start();
    for item in ["analog_paddle_mode", "led_brightness"] {
        let why = reason(&mut host, &address, item);
        assert!(why.contains("firmware of the rim is too old"), "{why}");
    }
    // The buttons and the clutch work all the same.
    let inputs = host.read_inputs(&address).unwrap();
    assert_eq!(
        inputs.get("analog_paddles"),
        Some(&Value::Floats(vec![1.0]))
    );
    assert_eq!(fs::read_to_string(rim.file()).unwrap(), before);

    // SimRig does not ask again: VRS One can be updating it. A new firmware starts the rim again.
    rim.set_line("versions", &[0x0a, 2, 8, 3, 0x12, 4, 8, 1, 0x10, 9]);
    thread::sleep(Duration::from_millis(2100));
    let why = reason(&mut host, &address, "analog_paddle_mode");
    assert!(why.contains("firmware of the rim is too old"), "{why}");
    drop(host);
    let (mut host, address) = rim.start();
    assert!(reason(&mut host, &address, "analog_paddle_mode").is_empty());
}

/// VRS pedals on their own USB: a pedal set, set up by pressing each pedal.
#[test]
fn vrs_pedals_are_set_up_by_pressing_them() {
    let env = env("vrs-pedals");
    let hid = env.plug(
        "1-7",
        0x0483,
        0xa3be,
        "VRS DirectForce Pro Pedals",
        "1-7:1.0/0003:0483:A3BE.0006",
        Some("hid-generic"),
    );
    let press = |x: u16, y: u16, z: u16| {
        env.input(
            &hid,
            &format!("abs 0 {x} 0 65535\nabs 1 {y} 0 65535\nabs 2 {z} 0 65535\n"),
        );
    };
    press(0, 0, 0);
    let mut host = env.start();
    let device = "usb-0483-a3be";
    let target = Target::Device {
        plugin: "vrs".into(),
        device: device.into(),
    };
    let procedures = host.procedures(&target).unwrap();
    assert_eq!(procedures[0].label, "Map the pedals");
    assert!(procedures[0].setup);
    assert!(host.components().is_empty());

    let (session, _) = host.start_procedure(&target, "map-pedals").unwrap();
    host.submit_procedure(&session, "next", BTreeMap::new())
        .unwrap();
    press(0, 0, 65535);
    step(&mut host, "brake");
    press(0, 65535, 0);
    step(&mut host, "clutch");
    press(65535, 0, 0);
    step(&mut host, "Check");
    let state = host
        .submit_procedure(&session, "save", BTreeMap::new())
        .unwrap();
    assert!(
        matches!(state, ProcedureState::Finished { .. }),
        "{state:?}"
    );

    // Only pedals: no base, no rim.
    until(&mut host, "pedals", |h| h.components().len() == 1);
    let pedals = host.components()[0].clone();
    assert_eq!(pedals.description.kind, ComponentKind::Pedals);
    assert_eq!(pedals.description.name, "VRS DirectForce Pro Pedals");
    assert_eq!(
        pedals.description.model.as_deref(),
        Some("vrs/directforce-pro-pedals")
    );
    assert_eq!(pedals.description.pedals.len(), 3);
    press(0, 0, 32768);
    let inputs = host.read_inputs(&pedals.address).unwrap();
    let Some(Value::Axis(throttle)) = inputs.get("throttle.position") else {
        panic!("{inputs:?}")
    };
    assert!((throttle.value - 0.5).abs() < 0.01);
}

/// The manifest claims exactly the plugin's models.
#[test]
fn manifest_matches_the_models() {
    let manifest = simrig_host::Manifest::load(Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/plugin.toml"
    )))
    .unwrap();
    let mut claimed: Vec<(u16, u16)> = manifest
        .matching
        .usb
        .iter()
        .map(|m| (m.vid, m.pid.unwrap()))
        .collect();
    claimed.sort();
    let mut modelled: Vec<(u16, u16)> = MODELS.iter().map(|m| (VENDOR, m.pid)).collect();
    modelled.sort();
    assert_eq!(claimed, modelled);
}
