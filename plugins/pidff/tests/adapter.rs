//! End to end through the host: fake bases on the standard force feedback protocol.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use simrig_host::testing::{PluginEnv, reason, step, until};
use simrig_host::{Image, Target};
use simrig_model::{ComponentKind, ControlKind, Persistence, ProcedureState, RimShape, Value};

fn env(name: &str) -> PluginEnv {
    PluginEnv::new(
        Path::new(env!("CARGO_MANIFEST_DIR")),
        "pidff",
        Path::new(env!("CARGO_BIN_EXE_simrig-plugin-pidff")),
        name,
        &["universal-pidff"],
    )
}

#[test]
fn a_cammus_c5_with_force_feedback() {
    let env = env("c5");
    let hid = env.plug(
        "1-2",
        0x3416,
        0x0301,
        "CAMMUS C5",
        "1-2:1.0/0003:3416:0301.0001",
        Some("hid-universal-pidff"),
    );
    env.input(&hid, "abs 0 65535 0 65535\nkey 288 1\nff gain autocenter\n");
    let mut host = env.start();
    until(&mut host, "base and rim", |h| h.components().len() == 2);
    let base = host.find("base").unwrap().address.clone();
    assert_eq!(host.find(&base).unwrap().description.name, "Cammus C5");

    // Shown over its usual rotation: the base's own cannot be read.
    let inputs = host.read_inputs(&base).unwrap();
    assert_eq!(inputs.get("angle"), Some(&Value::Float(540.0)));
    assert!(reason(&mut host, &base, "rotation").contains("own software"));

    // Strength and centering through the input interface: supported, marked.
    let spec = host.param(&base, "ffb_strength").unwrap();
    assert_eq!(spec.persistence, Persistence::Volatile);
    assert!(spec.caveat.is_some());
    host.set(&base, "ffb_strength", Value::Float(75.0)).unwrap();
    host.set(&base, "custom.autocenter", Value::Float(10.0))
        .unwrap();
    let ff = fs::read_to_string(hid.join("simrig-fake-ff")).unwrap();
    assert!(ff.contains("gain 49151"), "{ff}");
    assert!(ff.contains("autocenter 6554"), "{ff}");
    assert!(reason(&mut host, &base, "test_effect").is_empty());
}

#[test]
fn any_base_is_taken_when_chosen() {
    let env = env("unknown");
    let hid = env.plug(
        "1-4",
        0x1d50,
        0x6100,
        "DIY FFB wheel",
        "1-4:1.0/0003:1D50:6100.0001",
        Some("hid-generic"),
    );
    env.input(&hid, "abs 0 32768 0 65535\n");
    // A joystick that declares force feedback (the PID usage page).
    fs::write(
        hid.join("report_descriptor"),
        [
            0x05, 0x01, 0x09, 0x04, 0xa1, 0x01, 0x05, 0x0f, 0x09, 0x21, 0xc0,
        ],
    )
    .unwrap();
    let mut host = env.start();
    assert!(host.components().is_empty());

    host.choose_plugin("usb:1d50:6100", Some("pidff")).unwrap();
    until(&mut host, "base and rim", |h| h.components().len() == 2);
    let base = host.find("base").unwrap().address.clone();
    assert_eq!(
        host.find(&base).unwrap().description.name,
        "Force feedback wheel base"
    );
    // Not in hid-universal-pidff: only the kernel's generic driver can give it forces.
    let why = reason(&mut host, &base, "test_effect");
    assert!(
        why.contains("6.15") && !why.contains("hid-universal-pidff"),
        "{why}"
    );
}

#[test]
fn a_device_without_force_feedback_is_not_taken_for_a_base() {
    let env = env("handbrake");
    let hid = env.plug(
        "1-5",
        0x1d50,
        0x6101,
        "DIY handbrake",
        "1-5:1.0/0003:1D50:6101.0003",
        Some("hid-generic"),
    );
    env.input(&hid, "abs 0 0 0 4095\n");
    fs::write(
        hid.join("report_descriptor"),
        [
            0x05, 0x01, 0x09, 0x04, 0xa1, 0x01, 0x05, 0x02, 0x09, 0xc5, 0xc0,
        ],
    )
    .unwrap();
    let mut host = env.start();
    host.choose_plugin("usb:1d50:6101", Some("pidff")).unwrap();
    assert!(host.components().is_empty());
    assert!(
        host.problems()
            .iter()
            .any(|p| p.contains("1d50:6101 is not a wheel base: it declares no force feedback")),
        "{:?}",
        host.problems()
    );
}

#[test]
fn without_the_module_there_is_no_force_feedback() {
    let env = env("noffb");
    let hid = env.plug(
        "1-3",
        0x2433,
        0xf301,
        "Asetek Forte",
        "1-3:1.0/0003:2433:F301.0002",
        Some("hid-generic"),
    );
    env.input(&hid, "abs 0 32767 0 65535\n");
    let mut host = env.start();
    until(&mut host, "base and rim", |h| h.components().len() == 2);
    let base = host.find("base").unwrap().address.clone();
    assert!(reason(&mut host, &base, "test_effect").contains("hid-universal-pidff"));
    assert!(reason(&mut host, &base, "ffb_strength").contains("does not take it"));
}

/// The input node is there but does not open: the reason is that, not the driver.
#[test]
fn a_base_that_does_not_open_says_why() {
    let env = env("denied");
    env.plug(
        "1-6",
        0x0483,
        0xa355,
        "VRS DirectForce Pro Wheel Base",
        "1-6:1.0/0003:0483:A355.0005",
        Some("hid-universal-pidff"),
    );
    let mut host = env.start();
    until(&mut host, "base", |h| h.components().len() == 1);
    let base = host.find("base").unwrap().address.clone();
    let why = reason(&mut host, &base, "angle");
    assert!(why.contains("input node"), "{why}");
    for item in ["test_effect", "stop_force", "ffb_strength"] {
        assert_eq!(reason(&mut host, &base, item), why, "{item}");
    }
}

/// VRS rims are USB devices of their own: the base has no buttons, so it gives no rim.
#[test]
fn a_vrs_base_has_no_rim() {
    let env = env("vrs-base");
    let hid = env.plug(
        "1-8",
        0x0483,
        0xa355,
        "VRS DirectForce Pro Wheel Base",
        "1-8:1.0/0003:0483:A355.0007",
        Some("hid-universal-pidff"),
    );
    env.input(&hid, "abs 0 32768 0 65535\nff gain autocenter\n");
    let mut host = env.start();
    until(&mut host, "base", |h| !h.components().is_empty());
    assert_eq!(host.components().len(), 1);
    assert_eq!(
        host.components()[0].description.kind,
        ComponentKind::WheelBase
    );
}

/// The VRS R295 on its own USB: a rim with buttons and two analog paddles, and no pedals.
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
            (ControlKind::Axis, 2, Some("Second clutch")),
        ]
    );
    let inputs = host.read_inputs(&rim.address).unwrap();
    assert_eq!(
        inputs.get("buttons"),
        Some(&Value::Buttons(vec![false, true]))
    );
    assert_eq!(
        inputs.get("analog_paddles"),
        Some(&Value::Floats(vec![1.0, 0.0]))
    );

    // Its axes are never pedals: nothing offers to map them.
    assert!(rim.description.procedures.is_empty());
    let target = Target::Device {
        plugin: "pidff".into(),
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
        plugin: "pidff".into(),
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
    let mut modelled: Vec<(u16, u16)> = simrig_plugin_pidff::models::MODELS
        .iter()
        .map(|m| (m.vid, m.pid))
        .collect();
    modelled.sort();
    assert_eq!(claimed, modelled);
}
