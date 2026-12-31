//! The standard force feedback driver's hooks, run for real in a sandbox with stub system
//! commands. The sources are the bundled universal-pidff.

use std::fs;
use std::path::Path;

use simrig_driver::testing::{KERNEL, Sandbox};
use simrig_plugin_pidff::models::Kind;

const DRIVER: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/driver");
const RULES: &str = "etc/udev/rules.d/71-simrig-pidff.rules";

fn sandbox(name: &str) -> Sandbox {
    Sandbox::new(Path::new(DRIVER), "pidff", name, true)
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
    assert!(sb.read(RULES).contains("3416"));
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

/// udev gives a rim to the user and games by itself, and it needs no module.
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
fn the_rules_list_the_vrs_devices_as_joysticks() {
    let rules = fs::read_to_string(Path::new(DRIVER).join("udev/71-simrig-pidff.rules")).unwrap();
    let vrs = rules
        .lines()
        .find(|l| !l.starts_with('#') && l.contains("a355"))
        .unwrap();
    assert!(vrs.contains("a3be"), "{vrs}");
    assert!(vrs.contains(r#"ENV{ID_INPUT_JOYSTICK}="1""#), "{vrs}");
    assert!(vrs.contains(r#"ENV{ID_INPUT_ACCELEROMETER}="""#), "{vrs}");
    assert!(vrs.contains(r#"TAG+="uaccess""#), "{vrs}");
}

#[test]
fn on_older_kernels_the_bundled_module_is_built() {
    let sb = sandbox("build");
    let v = version();
    sb.plug(0x3416, 0x0301, Some("hid-generic"));
    sb.plug(0x2433, 0xf301, Some("hid-generic"));
    sb.hid_driver("hid-universal-pidff");
    sb.install();
    assert!(
        sb.dkms()
            .contains(&format!("hid-universal-pidff {v} {KERNEL} installed")),
        "{}",
        sb.dkms()
    );
    // The bases started again, as if replugged.
    assert_eq!(sb.read("sys/bus/usb/devices/1-0301/authorized"), "1\n");
    assert_eq!(sb.read("sys/bus/usb/devices/1-f301/authorized"), "1\n");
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

/// The plugin's devices are the ones the hooks look at. Its bases are in the module's table (the
/// OpenFFBoard only behind a build option: the kernel's generic driver drives it), and the ones
/// rebound after a build.
#[test]
fn bases_agree_with_the_module() {
    let root = Path::new(DRIVER).join("universal-pidff");
    let ids = fs::read_to_string(root.join("hid-ids.h")).unwrap();
    let source = fs::read_to_string(root.join("hid-universal-pidff.c")).unwrap();
    let table = source
        .split("universal_pidff_devices[] = {")
        .nth(1)
        .unwrap();
    let table = table.split("#ifdef").next().unwrap();
    let defines: Vec<(String, u16)> = ids
        .lines()
        .filter(|l| l.starts_with("#define"))
        .filter_map(|l| {
            let mut w = l.split_whitespace().skip(1);
            let name = w.next()?.to_string();
            let value = u16::from_str_radix(w.next()?.trim_start_matches("0x"), 16).ok()?;
            Some((name, value))
        })
        .collect();
    let common = fs::read_to_string(Path::new(DRIVER).join("hooks/common.sh")).unwrap();
    let bases = common.lines().find(|l| l.starts_with("BASES=")).unwrap();
    let others = common.lines().find(|l| l.starts_with("COVERED=")).unwrap();
    let all = common.lines().find(|l| l.starts_with("DEVICES=")).unwrap();
    let rules = fs::read_to_string(Path::new(DRIVER).join("udev/71-simrig-pidff.rules")).unwrap();
    for m in simrig_plugin_pidff::models::MODELS {
        let pair = format!("{:04x}:{:04x}", m.vid, m.pid);
        // udev already lists a rim as a joystick and gives it to the user.
        if matches!(m.kind, Kind::Rim { .. }) {
            assert!(all.contains(&pair), "{pair} not in DEVICES");
            continue;
        }
        assert!(
            rules.contains(&format!("{:04x}", m.pid)),
            "{pair} not in the rules"
        );
        if m.kind == Kind::Pedals || m.vid == 0x1209 {
            assert!(others.contains(&pair), "{pair} not in COVERED");
            continue;
        }
        let pid = defines
            .iter()
            .find(|(n, v)| n.starts_with("USB_DEVICE_ID") && *v == m.pid)
            .unwrap_or_else(|| panic!("{pair} not in hid-ids.h"));
        assert!(table.contains(&pid.0), "{pair} not driven");
        assert!(bases.contains(&pair), "{pair} not in BASES");
    }
}

#[test]
fn contract_version_is_the_bundled_one() {
    let contract =
        simrig_driver::DriverContract::load(&Path::new(DRIVER).join("driver.toml")).unwrap();
    assert_eq!(contract.version, version());
}
