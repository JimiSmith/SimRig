//! End to end through the host: a fake VRS base, and the pedals and the R295 on their own USB.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

use simrig_host::testing::{PluginEnv, reason, step, until};
use simrig_host::{Host, Image, Target};
use simrig_model::{
    ComponentKind, ControlKind, CustomParam, ParamType, Persistence, ProcedureState, RimShape,
    Value,
};
use simrig_plugin_vrs::control::FAKE_BASE;
use simrig_plugin_vrs::models::{MODELS, VENDOR};
use simrig_plugin_vrs::profile::{Field, Profile};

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

/// Profile 4, "Test", with these values.
fn profile(values: &[(u32, u32)]) -> Vec<u8> {
    let mut message = vec![0x0a, 8, 0x08, 4, 0x12, 4, b'T', b'e', b's', b't'];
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

/// A base plugged in, a quarter turn to the right.
struct Base {
    env: PluginEnv,
    hid: PathBuf,
}

impl Base {
    fn plug(name: &str) -> Self {
        let env = env(name);
        let hid = env.plug(
            "1-8",
            VENDOR,
            0xa355,
            "VRS DirectForce Pro Wheel Base",
            "1-8:1.0/0003:0483:A355.0007",
            Some("hid-universal-pidff"),
        );
        env.input(&hid, "abs 0 49151 0 65535\nff gain autocenter\n");
        Self { env, hid }
    }

    fn with_settings(name: &str, firmware_minor: u8, values: &[(u32, u32)]) -> Self {
        let base = Self::plug(name);
        base.set_lines(&[
            (
                "versions",
                &[0x0a, 2, 8, 4, 0x12, 4, 8, 1, 0x10, firmware_minor],
            ),
            ("header", &[8, 7, 0x10, 4]),
            ("last", &[0x0a, 2, 8, 6, 0x40, 20]),
            ("profile", &profile(values)),
        ]);
        base
    }

    fn file(&self) -> PathBuf {
        self.env.root.join("usb/1-8").join(FAKE_BASE)
    }

    fn set_lines(&self, lines: &[(&str, &[u8])]) {
        let text: String = lines
            .iter()
            .map(|(n, bytes)| format_line(n, bytes))
            .collect();
        fs::write(self.file(), text).unwrap();
    }

    /// Adds a line to the fake base, or changes one, as another program would.
    fn set_line(&self, name: &str, bytes: &[u8]) {
        let text = fs::read_to_string(self.file()).unwrap();
        let others = text.lines().filter(|l| l.split(' ').next() != Some(name));
        let mut text: String = others.map(|line| format!("{line}\n")).collect();
        text += &format_line(name, bytes);
        fs::write(self.file(), text).unwrap();
    }

    /// A line of the fake base.
    fn line(&self, name: &str) -> Option<String> {
        let text = fs::read_to_string(self.file()).unwrap();
        let mut lines = text.lines().filter_map(|line| line.split_once(' '));
        lines.find(|(n, _)| *n == name).map(|(_, c)| c.to_string())
    }

    /// A profile of the fake base: `profile`, the one in use, or `saved`.
    fn profile(&self, name: &str) -> Option<Profile> {
        let line = self.line(name)?;
        let bytes = line.split(' ').map(|b| u8::from_str_radix(b, 16).unwrap());
        Profile::parse(bytes.collect())
    }

    fn start(&self) -> (Host, String) {
        let mut host = self.env.start();
        until(&mut host, "base", |h| !h.components().is_empty());
        let address = host.find("base").unwrap().address.clone();
        (host, address)
    }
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
    let base = Base::with_settings("base", 27, VALUES);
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
        Some(&Value::Text("ok, profile \"Test\"".into()))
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
    let base = Base::with_settings("change", 27, VALUES);
    let (mut host, address) = base.start();
    let before = base.profile("profile").unwrap();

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
        .with(Field::RotationDegrees, 540)
        .and_then(|p| p.with(Field::SoftEndStopDegrees, 540))
        .and_then(|p| p.with(Field::DampingOverride, 1))
        .and_then(|p| p.with(Field::IsSoftEndStopEnabled, 1));
    assert_eq!(base.profile("profile"), expected);
    assert_eq!(base.line("saved"), None);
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
    assert_eq!(base.profile("saved"), expected);
    assert_eq!(base.line("saves").as_deref(), Some("1"));

    host.set(&address, "rotation", Value::Float(900.0)).unwrap();
    host.save(&address, "rotation").unwrap();
    assert_eq!(base.line("saves").as_deref(), Some("2"));
}

/// The memory wears: a base that does not confirm a save gets it once, not once per setting.
#[test]
fn a_save_without_an_answer_is_not_sent_again() {
    let base = Base::with_settings("silent", 27, VALUES);
    let (mut host, address) = base.start();
    host.set(&address, "rotation", Value::Float(540.0)).unwrap();
    host.set(&address, "natural_damper", Value::Float(20.0))
        .unwrap();
    base.set_line("silent", &[]);
    for item in ["rotation", "natural_damper"] {
        let error = host.save(&address, item).unwrap_err();
        assert!(error.to_string().contains("did not answer"), "{error}");
    }
    assert_eq!(base.line("saves").as_deref(), Some("1"));
}

/// Nothing was written: the next try goes to the base.
#[test]
fn a_save_refused_by_another_program_can_be_tried_again() {
    let base = Base::with_settings("busy", 27, VALUES);
    let (mut host, address) = base.start();
    let free = fs::read_to_string(base.file()).unwrap();
    base.set_line("held", &[]);
    let error = host.save(&address, "rotation").unwrap_err();
    assert!(error.to_string().contains("Another program"), "{error}");
    fs::write(base.file(), free).unwrap();
    host.save(&address, "rotation").unwrap();
    assert_eq!(base.line("saves").as_deref(), Some("1"));
}

/// The same value is written again when another program saved a different one in between.
#[test]
fn a_save_after_another_program_is_not_skipped() {
    let base = Base::with_settings("between", 27, VALUES);
    let (mut host, address) = base.start();
    let mut save_strength = |strength: f64| {
        host.set(&address, "ffb_strength", Value::Float(strength))
            .unwrap();
        host.save(&address, "ffb_strength").unwrap();
        let saved = base.profile("saved").unwrap();
        saved.get(Field::FfbForce)
    };
    assert_eq!(save_strength(40.0), Some(40));
    let other = base.profile("profile").unwrap();
    let other = other.with(Field::FfbForce, 100).unwrap();
    base.set_line("profile", other.message());
    base.set_line("saved", other.message());
    assert_eq!(save_strength(40.0), Some(40));
    assert_eq!(base.line("saves").as_deref(), Some("2"));
}

#[test]
fn each_filter_mode_has_its_settings() {
    let base = Base::with_settings("filter", 27, VALUES);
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
    let profile = base.profile("profile").unwrap();
    assert_eq!(profile.get(Field::SlewRate), Some(2));
    assert_eq!(profile.get(Field::LowPassCutoffFreq), Some(1000));
}

/// The base makes the software end stop as narrow as the rotation, and never wider again by itself.
/// Undo and presets set the end stop before the rotation: they get both back all the same.
#[test]
fn the_software_end_stop_follows_the_rotation_and_comes_back() {
    let base = Base::with_settings("end-stop", 27, VALUES);
    let (mut host, address) = base.start();
    let end_stop = "custom.soft_end_stop_rotation";
    let mut set = |item: &str, degrees: f64| {
        host.set(&address, item, Value::Float(degrees)).unwrap();
        let profile = base.profile("profile").unwrap();
        (
            profile.get(Field::RotationDegrees).unwrap(),
            profile.get(Field::SoftEndStopDegrees).unwrap(),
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

    // What is shown is what the base has.
    assert_eq!(set(end_stop, 2000.0), (1080, 1080));
    let shown = custom(&mut host, &address, "soft_end_stop_rotation");
    assert_eq!(shown.value, Value::Float(1080.0));
}

/// The end stop that is meant for one profile is not written to another one.
#[test]
fn another_profile_keeps_its_own_end_stop() {
    let base = Base::with_settings("switch", 27, VALUES);
    let (mut host, address) = base.start();
    host.set(&address, "rotation", Value::Float(540.0)).unwrap();

    let mut other = base.profile("profile").unwrap().message().to_vec();
    assert_eq!(other[2..4], [0x08, 4]);
    other[3] = 5;
    base.set_line("header", &[8, 7, 0x10, 5]);
    base.set_line("profile", &other);
    host.set(&address, "rotation", Value::Float(1080.0))
        .unwrap();
    let profile = base.profile("profile").unwrap();
    assert_eq!(profile.get(Field::RotationDegrees), Some(1080));
    assert_eq!(profile.get(Field::SoftEndStopDegrees), Some(540));
}

/// The torque limit is shown, and nothing can change it.
#[test]
fn the_torque_limit_is_only_shown() {
    let base = Base::with_settings("torque", 27, VALUES);
    let (mut host, address) = base.start();
    let limit = custom(&mut host, &address, "torque_limit");
    assert_eq!(limit.value, Value::Float(12.0));
    let why = custom_reason(&mut host, &address, "torque_limit");
    assert!(why.contains("up to 12 Nm"), "{why}");
    let set = host.set(&address, "custom.torque_limit", Value::Float(20.0));
    assert!(set.is_err());
    let profile = base.profile("profile").unwrap();
    assert_eq!(profile.torque_limit_nm(), Some(12));
}

#[test]
fn another_firmware_is_marked_and_can_have_fewer_settings() {
    let without_filter: Vec<(u32, u32)> = VALUES.iter().copied().filter(|v| v.0 < 30).collect();
    let base = Base::with_settings("firmware", 20, &without_filter);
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
    let base = Base::with_settings("held", 27, VALUES);
    let free = fs::read_to_string(base.file()).unwrap();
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
    fs::write(base.file(), format!("{free}held\n")).unwrap();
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
    let base = Base::plug("old");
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
    let base = Base::plug("plain");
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
    let base = Base::plug("denied");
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
    let env = env("r295");
    let hid = env.plug(
        "1-9",
        0x0483,
        0xa44c,
        "VRS R295 [USB]",
        "1-9:1.0/0003:0483:A44C.0008",
        Some("hid-generic"),
    );
    // Buttons of both ranges: BTN_JOYSTICK and BTN_TRIGGER_HAPPY.
    env.input(
        &hid,
        "abs 0 65535 0 65535\nabs 1 0 0 65535\nkey 288 0\nkey 704 1\n",
    );
    let mut host = env.start();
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
    assert!(rim.description.procedures.is_empty());
    let target = Target::Device {
        plugin: "vrs".into(),
        device: "usb-0483-a44c".into(),
    };
    assert!(host.procedures(&target).unwrap().is_empty());
    assert!(host.start_procedure(&target, "map-pedals").is_err());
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
