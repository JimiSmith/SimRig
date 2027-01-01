//! The VRS driver's hooks, run for real in a sandbox with stub system commands. The sources are the
//! bundled universal-pidff.

use std::fs;
use std::path::Path;

use simrig_driver::testing::{KERNEL, Sandbox};
use simrig_plugin_vrs::models::{Kind, MODELS, VENDOR};

const DRIVER: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/driver");
const RULES: &str = "etc/udev/rules.d/71-simrig-vrs.rules";

fn sandbox(name: &str) -> Sandbox {
    Sandbox::new(Path::new(DRIVER), "vrs", name, true)
}

fn version() -> String {
    fs::read_to_string(Path::new(DRIVER).join("universal-pidff.version"))
        .unwrap()
        .trim()
        .to_string()
}

#[test]
fn with_the_kernels_module_only_rules_are_added() {
    let sb = sandbox("kernel");
    sb.module("hid-universal-pidff", "", true);
    sb.install();
    assert!(!sb.log().contains("dkms add"), "{}", sb.log());
    assert!(sb.read(RULES).contains("a355"));
    // The devices already plugged in get the rules: inputs and settings.
    for subsystem in ["hidraw", "input"] {
        let trigger = format!("--subsystem-match={subsystem}");
        assert!(sb.log().contains(&trigger), "{}", sb.log());
    }
    assert!(sb.status().installed);
}

/// Whether udev lists an input node as a joystick, as games need.
#[derive(Clone, Copy)]
enum Listed {
    Joystick,
    No,
}

/// Gives a device plugged in with [`Sandbox::plug`] an input node the user can open.
fn add_input_node(sb: &Sandbox, pid: u16, event: u32, listed: Listed) {
    let node = format!("1-{pid:04x}:1.0/0003:0483:{pid:04X}.0001/input/input{event}/event{event}");
    sb.write(
        &format!("sys/bus/usb/devices/1-{pid:04x}/{node}/dev"),
        &format!("13:{}\n", 64 + event),
    );
    sb.write(&format!("dev/input/event{event}"), "");
    let props = match listed {
        Listed::Joystick => "E:ID_INPUT=1\nE:ID_INPUT_JOYSTICK=1\n",
        Listed::No => "E:ID_INPUT=1\n",
    };
    sb.write(&format!("run/udev/data/c13:{}", 64 + event), props);
}

fn kernel_sandbox(name: &str) -> Sandbox {
    let sb = sandbox(name);
    sb.module("hid-universal-pidff", "", true);
    sb
}

#[test]
fn devices_that_work_already_need_no_install() {
    let sb = kernel_sandbox("ready");
    sb.plug(0x0483, 0xa355, Some("hid-universal-pidff"));
    add_input_node(&sb, 0xa355, 23, Listed::Joystick);
    let status = sb.status();
    assert!(status.installed && status.provided_by_system, "{status:?}");
    assert_eq!(status.user_access, Some(true));
    assert!(!status.needs_only_access());
}

#[test]
fn a_module_installed_by_other_means_needs_no_install_either() {
    let sb = sandbox("ready-foreign");
    sb.module("hid-universal-pidff", "0.3.0", false);
    sb.plug(0x0483, 0xa355, Some("hid-universal-pidff"));
    add_input_node(&sb, 0xa355, 23, Listed::Joystick);
    let status = sb.status();
    assert!(status.provided_by_system, "{status:?}");
    assert_eq!(status.version.as_deref(), Some("0.3.0"));
}

#[test]
fn a_device_the_user_cannot_open_needs_only_access() {
    let sb = kernel_sandbox("denied");
    sb.plug(0x0483, 0xa355, Some("hid-universal-pidff"));
    add_input_node(&sb, 0xa355, 23, Listed::Joystick);
    // The pedals have a node in sysfs that does not open.
    sb.plug(0x0483, 0xa3be, Some("hid-generic"));
    add_input_node(&sb, 0xa3be, 2, Listed::Joystick);
    fs::remove_file(sb.file("dev/input/event2")).unwrap();
    let status = sb.status();
    assert!(!status.installed && !status.provided_by_system);
    assert_eq!(status.user_access, Some(false));
    assert!(status.needs_only_access(), "{status:?}");
}

#[test]
fn a_device_games_do_not_list_needs_only_access() {
    let sb = kernel_sandbox("unlisted");
    sb.plug(0x0483, 0xa355, Some("hid-universal-pidff"));
    add_input_node(&sb, 0xa355, 23, Listed::No);
    let status = sb.status();
    assert!(!status.provided_by_system);
    assert_eq!(status.user_access, Some(true));
    assert!(status.needs_only_access(), "{status:?}");
}

/// Gives a device plugged in a hidraw node, where its settings are. Returns the node.
fn add_settings_node(sb: &Sandbox, pid: u16) -> std::path::PathBuf {
    let hid = format!("1-{pid:04x}/1-{pid:04x}:1.0/0003:0483:{pid:04X}.0001/hidraw/hidraw7");
    fs::create_dir_all(sb.file(&format!("sys/bus/usb/devices/{hid}"))).unwrap();
    sb.write("dev/hidraw7", "");
    sb.file("dev/hidraw7")
}

#[test]
fn a_device_whose_settings_do_not_open_needs_only_access() {
    for (name, pid, driver) in [
        ("settings", 0xa355, "hid-universal-pidff"),
        ("rim-settings", 0xa44c, "hid-generic"),
    ] {
        let sb = kernel_sandbox(name);
        sb.plug(0x0483, pid, Some(driver));
        add_input_node(&sb, pid, 23, Listed::Joystick);
        let node = add_settings_node(&sb, pid);
        assert!(sb.status().provided_by_system, "{name}");

        fs::remove_file(node).unwrap();
        let status = sb.status();
        assert!(!status.provided_by_system, "{name}: {status:?}");
        assert_eq!(status.user_access, Some(false), "{name}");
        assert!(status.needs_only_access(), "{name}: {status:?}");
    }
}

/// udev gives the inputs of a rim to the user and games by itself, and it needs no module.
#[test]
fn a_rim_alone_needs_nothing() {
    for (name, module) in [("rim", true), ("rim-old-kernel", false)] {
        let sb = sandbox(name);
        if module {
            sb.module("hid-universal-pidff", "", true);
        }
        sb.plug(0x0483, 0xa44c, Some("hid-generic"));
        add_input_node(&sb, 0xa44c, 25, Listed::Joystick);
        let status = sb.status();
        assert!(status.provided_by_system, "{name}: {status:?}");
        assert_eq!(status.user_access, Some(true));
        assert!(!status.needs_only_access());
    }
}

#[test]
fn a_rim_does_not_hide_what_a_base_needs() {
    let sb = sandbox("rim-and-base");
    sb.plug(0x0483, 0xa44c, Some("hid-generic"));
    add_input_node(&sb, 0xa44c, 25, Listed::Joystick);
    sb.plug(0x0483, 0xa355, Some("hid-generic"));
    add_input_node(&sb, 0xa355, 23, Listed::No);
    let status = sb.status();
    assert!(
        !status.installed && !status.provided_by_system,
        "{status:?}"
    );
}

#[test]
fn without_devices_access_is_not_known() {
    let sb = kernel_sandbox("absent");
    let status = sb.status();
    assert!(!status.installed && !status.provided_by_system);
    assert_eq!(status.user_access, None);
    // The kernel has the module, loaded or not.
    assert!(status.needs_only_access(), "{status:?}");
}

#[test]
fn the_rules_give_the_settings_and_list_the_devices_as_joysticks() {
    let rules = fs::read_to_string(Path::new(DRIVER).join("udev/71-simrig-vrs.rules")).unwrap();
    let rule = |subsystem: &str| {
        let start = format!("SUBSYSTEM==\"{subsystem}\"");
        let mut rules = rules.lines().filter(|line| line.starts_with(&start));
        let rule = rules.next().unwrap();
        assert!(rules.next().is_none());
        assert!(rule.contains(r#"ATTRS{idVendor}=="0483""#), "{rule}");
        assert!(rule.ends_with(r#"TAG+="uaccess""#), "{rule}");
        rule
    };
    assert!(rule("hidraw").contains(r#"ATTRS{idProduct}=="a355|a44c""#));
    let input = rule("input");
    assert!(
        input.contains(r#"ATTRS{idProduct}=="a355|a3be""#),
        "{input}"
    );
    assert!(input.contains(r#"ENV{ID_INPUT_JOYSTICK}="1""#), "{input}");
    assert!(
        input.contains(r#"ENV{ID_INPUT_ACCELEROMETER}="""#),
        "{input}"
    );
}

#[test]
fn on_older_kernels_the_bundled_module_is_built() {
    let sb = sandbox("build");
    let v = version();
    sb.plug(0x0483, 0xa355, Some("hid-generic"));
    // The pedals need no module: they stay as they are.
    sb.plug(0x0483, 0xa3be, Some("hid-generic"));
    sb.hid_driver("hid-universal-pidff");
    sb.install();
    assert!(
        sb.dkms()
            .contains(&format!("hid-universal-pidff {v} {KERNEL} installed")),
        "{}",
        sb.dkms()
    );
    // The base started again, as if replugged.
    assert_eq!(sb.read("sys/bus/usb/devices/1-a355/authorized"), "1\n");
    assert_eq!(sb.read("sys/bus/usb/devices/1-a3be/authorized"), "");
    assert!(sb.status().installed);
    let (ok, _, err) = sb.hook("uninstall");
    assert!(ok, "{err}");
    assert!(!sb.dkms().contains("installed"), "{}", sb.dkms());
}

#[test]
fn a_module_built_by_another_driver_is_shared() {
    let sb = sandbox("shared");
    // SimRig's Moza or PXN driver built it: for this driver, someone else's.
    fs::write(
        sb.file("dkms-state"),
        format!("hid-universal-pidff {} {KERNEL} installed\n", version()),
    )
    .unwrap();
    let out = sb.install();
    assert!(out.contains("not by SimRig"), "{out}");
    assert!(!sb.log().contains("dkms add"));
    let (ok, _, _) = sb.hook("uninstall");
    assert!(ok);
    assert!(sb.dkms().contains("hid-universal-pidff"), "{}", sb.dkms());
}

/// The hooks look at the plugin's devices, and the module drives the base.
#[test]
fn devices_agree_with_the_module() {
    let source = Path::new(DRIVER).join("universal-pidff");
    let ids = fs::read_to_string(source.join("hid-ids.h")).unwrap();
    let module = fs::read_to_string(source.join("hid-universal-pidff.c")).unwrap();
    let table = module
        .split("universal_pidff_devices[] = {")
        .nth(1)
        .unwrap();
    let common = fs::read_to_string(Path::new(DRIVER).join("hooks/common.sh")).unwrap();
    let list = |name: &str| common.lines().find(|line| line.starts_with(name)).unwrap();
    for model in MODELS {
        let product = format!("{:04x}", model.pid);
        let pair = format!("{VENDOR:04x}:{product}");
        match model.kind {
            Kind::Base => {
                assert_eq!(list("BASE="), format!("BASE={pair}"));
                let define = ids
                    .lines()
                    .find(|line| line.starts_with("#define") && line.ends_with(&product))
                    .unwrap_or_else(|| panic!("{pair} not in hid-ids.h"));
                let name = define.split_whitespace().nth(1).unwrap();
                assert!(table.contains(name), "{pair} not driven");
            }
            Kind::Pedals => assert!(list("COVERED=").contains(&pair), "{pair}"),
            Kind::Rim { .. } => assert_eq!(list("RIM="), format!("RIM={pair}")),
        }
    }
}

#[test]
fn contract_version_is_the_bundled_one() {
    let contract =
        simrig_driver::DriverContract::load(&Path::new(DRIVER).join("driver.toml")).unwrap();
    assert_eq!(contract.version, version());
}
