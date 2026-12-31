//! The settings of a VRS base, over its HID feature report, and the fake base of tests.

use std::collections::BTreeMap;
use std::ffi::CString;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::hash::{BuildHasher, Hasher, RandomState};
use std::io::{self, ErrorKind};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::thread;
use std::time::{Duration, Instant};

use hidapi::HidApi;

use crate::models::{BASE, VENDOR};
use crate::profile::{Field, Profile, ProfileNumber, ProfileNumbers, Versions};
use crate::protocol::{
    Command, MAX_PAYLOAD_BYTES, Message, NO_SESSION, REPORT_ID, REPORT_SIZE, Report,
};

/// The fake base of tests: a file in a USB device directory outside `/sys`. Each line is a name and
/// a message in hex: `versions`, `header`, `profile` (the active one), `last` (the last one) and
/// `saved` (the active one in the memory, written only when the last one is saved). `held` means
/// another program holds the base, `refuses` that it ignores new values, `silent` that it does not
/// answer the save of the last profile, `deaf` that of the active one, and `saves` counts the
/// writes to its memory. Like the real one, it never has a software end stop wider than the
/// rotation.
pub const FAKE_BASE: &str = "simrig-fake-vrs";

/// How long the base takes to have an answer, usually, and how long SimRig waits for it. A write to
/// the memory of the base can take longer.
const ANSWER_DELAY: Duration = Duration::from_millis(5);
const ANSWER_TIME: Duration = Duration::from_millis(200);
const SAVE_ANSWER_TIME: Duration = Duration::from_secs(3);
const UNLOCK_ATTEMPTS: usize = 3;
/// After this time the base is gone: more attempts would only keep the app waiting.
const UNLOCK_TIME: Duration = Duration::from_secs(1);
/// VRS One holds the base for one operation at a time.
const HELD_DELAY: Duration = Duration::from_millis(30);
const HELD_ATTEMPTS: usize = 10;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ControlError {
    /// The base has no node that takes its settings.
    NoNode,
    /// The firmware does not have the settings report.
    NoSettingsReport,
    Denied(PathBuf),
    /// Another program holds the base.
    Held,
    /// The answer is missing or makes no sense.
    NoAnswer(Command),
    /// The base kept another value.
    Refused,
    /// Another program chose another profile since SimRig read the settings.
    ProfileChanged,
    NotInFirmware,
    Io(String),
}

impl fmt::Display for ControlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoNode => f.write_str("The base has no settings interface: plug it in again."),
            Self::NoSettingsReport => f.write_str(
                "The firmware of the base is too old for its settings: update it with VRS One.",
            ),
            Self::Denied(path) => write!(f, "No permission to open {}.", path.display()),
            Self::Held => f.write_str("Another program is changing the base, such as VRS One."),
            Self::NoAnswer(command) => write!(f, "The base did not answer ({command:?})."),
            Self::Refused => f.write_str("The base did not take the value."),
            Self::ProfileChanged => {
                f.write_str("Another profile is active in the base now: nothing was saved.")
            }
            Self::NotInFirmware => {
                f.write_str("The firmware of the base does not have this setting.")
            }
            Self::Io(why) => write!(f, "The base cannot be reached: {why}."),
        }
    }
}

impl std::error::Error for ControlError {}

type Result<T> = std::result::Result<T, ControlError>;

/// Carries the reports to and from a base.
trait Link {
    fn send(&mut self, report: &Report) -> io::Result<()>;
    /// The answer to the last report sent. The base gives it once.
    fn receive(&mut self) -> io::Result<Report>;
}

/// What the base says about itself.
#[derive(Clone, Debug, PartialEq)]
pub struct BaseState {
    pub versions: Versions,
    /// The active profile, as the base uses it now, saved or not.
    pub profile: Profile,
}

pub struct Control {
    link: Box<dyn Link>,
}

impl Control {
    /// Opens the settings of a USB device. A base without the settings report gets nothing.
    pub fn open(usb: &Path) -> Result<Self> {
        let fake = usb.join(FAKE_BASE);
        let link: Box<dyn Link> = if !usb.starts_with("/sys") && fake.is_file() {
            Box::new(FakeBase {
                file: fake,
                session: None,
                answer: None,
            })
        } else {
            Box::new(Hidraw::open(&find_node(usb)?)?)
        };
        Ok(Self { link })
    }

    pub fn get_state(&mut self) -> Result<BaseState> {
        let mut session = Session::start(self.link.as_mut())?;
        let versions = session.ask(Command::ReadVersions, &[])?;
        Ok(BaseState {
            versions: Versions::parse(&versions)
                .ok_or(ControlError::NoAnswer(Command::ReadVersions))?,
            profile: session.get_active_profile()?,
        })
    }

    /// Changes the active profile and returns it. `change` gets the profile as the base has it now,
    /// and gives `None` for a setting that the firmware does not have. The base uses the change
    /// immediately and forgets it without power, unless [`Control::save_active_profile`] follows.
    pub fn change_active_profile(
        &mut self,
        change: impl FnOnce(&Profile) -> Option<Profile>,
    ) -> Result<Profile> {
        let mut session = Session::start(self.link.as_mut())?;
        let current = session.get_active_profile()?;
        let changed = change(&current).ok_or(ControlError::NotInFirmware)?;
        if changed == current {
            return Ok(current);
        }
        session.ask(Command::ApplyProfile, changed.message())?;
        let applied = session.get_profile(changed.number())?;
        if applied != changed {
            return Err(ControlError::Refused);
        }
        Ok(applied)
    }

    /// Writes the active profile, as the base uses it now, to the memory of the base. Returns it.
    /// The base only writes when it gets the last profile, so that one follows, as it is.
    /// `expected` is the profile the user sees: another one is not saved in its place.
    pub fn save_active_profile(&mut self, expected: ProfileNumber) -> Result<Profile> {
        let mut session = Session::start(self.link.as_mut())?;
        let numbers = session.get_profile_numbers()?;
        if numbers.active != expected {
            return Err(ControlError::ProfileChanged);
        }
        let active = session.get_profile(numbers.active)?;
        let last = session.get_profile(numbers.last)?;
        let deadline = Instant::now() + SAVE_ANSWER_TIME;
        if active != last {
            session.save_profile(&active, deadline)?;
        }
        session.save_profile(&last, deadline)?;
        Ok(active)
    }
}

/// Asks the base and takes its answers.
struct Channel<'a> {
    link: &'a mut dyn Link,
    session: u32,
    operation: u32,
    sequence: u32,
}

impl Channel<'_> {
    fn ask(&mut self, command: Command, payload: &[u8]) -> Result<Vec<u8>> {
        self.ask_until(command, payload, Instant::now() + ANSWER_TIME)
    }

    fn ask_until(
        &mut self,
        command: Command,
        payload: &[u8],
        deadline: Instant,
    ) -> Result<Vec<u8>> {
        let request = Message {
            command: command as u8,
            session: self.session,
            operation: self.operation,
            sequence: self.sequence,
            payload: payload.to_vec(),
        };
        self.sequence += 1;
        let report = request
            .to_report()
            .ok_or_else(|| ControlError::Io("the message is too long".into()))?;
        self.link
            .send(&report)
            .map_err(|e| ControlError::Io(e.to_string()))?;
        while Instant::now() < deadline {
            thread::sleep(ANSWER_DELAY);
            // Too early, or damaged: the next try tells.
            let Some(answer) = self
                .link
                .receive()
                .ok()
                .and_then(|report| Message::from_report(&report))
            else {
                continue;
            };
            // The session is that of the program that holds the base, also in an answer to it.
            if ![self.session, NO_SESSION].contains(&answer.session) {
                return Err(ControlError::Held);
            }
            if answer.command != request.command {
                continue;
            }
            // Only the answer to an unlock has no session.
            if command != Command::Unlock && answer.session == NO_SESSION {
                return Err(ControlError::Held);
            }
            if (answer.operation, answer.sequence) == (request.operation, request.sequence) {
                return Ok(answer.payload);
            }
        }
        Err(ControlError::NoAnswer(command))
    }

    /// Sends it again when there is no answer, but not once another program holds the base: it must
    /// keep its lock.
    fn unlock(&mut self) {
        let started_at = Instant::now();
        for _ in 0..UNLOCK_ATTEMPTS {
            let outcome = self.ask(Command::Unlock, &[]);
            let is_done = matches!(outcome, Ok(_) | Err(ControlError::Held));
            if is_done || started_at.elapsed() > UNLOCK_TIME {
                return;
            }
            thread::sleep(ANSWER_DELAY);
        }
    }
}

/// The base, held: no other program can change it. Dropping the session lets the base go, after an
/// error too, or it would refuse every program.
struct Session<'a> {
    channel: Channel<'a>,
    /// Another program has the base now: an unlock would take it from that program.
    is_lost: bool,
}

impl<'a> Session<'a> {
    fn start(link: &'a mut dyn Link) -> Result<Self> {
        let mut channel = Channel {
            link,
            session: *SESSION_ID,
            operation: create_random_number(),
            sequence: 0,
        };
        for _ in 0..HELD_ATTEMPTS {
            match channel.ask(Command::Lock, &[]) {
                Ok(_) => {
                    return Ok(Self {
                        channel,
                        is_lost: false,
                    });
                }
                Err(ControlError::Held) => thread::sleep(HELD_DELAY),
                Err(e) => {
                    // The base can be locked, with only the answer lost.
                    channel.unlock();
                    return Err(e);
                }
            }
        }
        Err(ControlError::Held)
    }

    fn ask(&mut self, command: Command, payload: &[u8]) -> Result<Vec<u8>> {
        let answer = self.channel.ask(command, payload);
        self.note_loss(answer)
    }

    fn save_profile(&mut self, profile: &Profile, deadline: Instant) -> Result<()> {
        let answer = self
            .channel
            .ask_until(Command::SaveProfile, profile.message(), deadline);
        self.note_loss(answer).map(|_| ())
    }

    fn note_loss(&mut self, answer: Result<Vec<u8>>) -> Result<Vec<u8>> {
        self.is_lost |= matches!(answer, Err(ControlError::Held));
        answer
    }

    fn get_active_profile(&mut self) -> Result<Profile> {
        let numbers = self.get_profile_numbers()?;
        self.get_profile(numbers.active)
    }

    fn get_profile_numbers(&mut self) -> Result<ProfileNumbers> {
        let header = self.ask(Command::ReadHeader, &[])?;
        ProfileNumbers::parse(&header).ok_or(ControlError::NoAnswer(Command::ReadHeader))
    }

    fn get_profile(&mut self, number: ProfileNumber) -> Result<Profile> {
        let message = self.ask(Command::ReadProfile, &number.to_payload())?;
        Profile::parse(message)
            // A full report has more to come, and a part of a profile must never be written back.
            .filter(|p| p.message().len() < MAX_PAYLOAD_BYTES && p.number() == number)
            .ok_or(ControlError::NoAnswer(Command::ReadProfile))
    }
}

impl Drop for Session<'_> {
    fn drop(&mut self) {
        if !self.is_lost {
            self.channel.unlock();
        }
    }
}

/// The same for the life of the adapter: if an unlock is lost, the base is still held by this
/// session, and the next operation can go on and unlock it.
static SESSION_ID: LazyLock<u32> = LazyLock::new(create_random_number);

/// Never [`NO_SESSION`]: it has 31 bits, like the numbers of VRS One.
fn create_random_number() -> u32 {
    (RandomState::new().build_hasher().finish() >> 33) as u32
}

/// The hidraw node of a USB device that takes the settings report. The pedals have the same report,
/// and can be on the port of the base a moment later: only a node of the base counts.
fn find_node(usb: &Path) -> Result<PathBuf> {
    let list = |directory: &Path| -> Vec<PathBuf> {
        let entries = fs::read_dir(directory).into_iter().flatten().flatten();
        entries.map(|entry| entry.path()).collect()
    };
    let base = format!("0003:{VENDOR:04X}:{BASE:04X}.");
    let is_base = |hid: &PathBuf| {
        let name = hid.file_name().unwrap_or_default();
        name.to_string_lossy().starts_with(&base)
    };
    let mut without_report = false;
    let hids = list(usb).into_iter().flat_map(|interface| list(&interface));
    for hid in hids.filter(is_base) {
        let Some(node) = list(&hid.join("hidraw")).into_iter().next() else {
            continue;
        };
        let descriptor = fs::read(hid.join("report_descriptor")).unwrap_or_default();
        // The item "Report ID (0x66)".
        if descriptor.windows(2).any(|item| item == [0x85, REPORT_ID]) {
            return Ok(Path::new("/dev").join(node.file_name().unwrap_or_default()));
        }
        without_report = true;
    }
    Err(if without_report {
        ControlError::NoSettingsReport
    } else {
        ControlError::NoNode
    })
}

struct Hidraw {
    device: hidapi::HidDevice,
}

impl Hidraw {
    fn open(path: &Path) -> Result<Self> {
        // hidapi gives errors as text only, and a missing permission has its own answer here.
        if let Err(e) = OpenOptions::new().read(true).write(true).open(path) {
            return Err(match e.kind() {
                ErrorKind::PermissionDenied => ControlError::Denied(path.to_path_buf()),
                _ => ControlError::Io(e.to_string()),
            });
        }
        // The node is known already: hidapi does not have to look for devices.
        HidApi::disable_device_discovery();
        let path = CString::new(path.as_os_str().as_bytes())
            .map_err(|e| ControlError::Io(e.to_string()))?;
        let device = HidApi::new()
            .and_then(|api| api.open_path(&path))
            .map_err(|e| ControlError::Io(e.to_string()))?;
        Ok(Self { device })
    }
}

impl Link for Hidraw {
    fn send(&mut self, report: &Report) -> io::Result<()> {
        self.device
            .send_feature_report(report)
            .map_err(io::Error::other)
    }

    fn receive(&mut self) -> io::Result<Report> {
        let mut report = [0; REPORT_SIZE];
        report[0] = REPORT_ID;
        self.device
            .get_feature_report(&mut report)
            .map_err(io::Error::other)?;
        Ok(report)
    }
}

/// Answers like a base, from and to the file.
struct FakeBase {
    file: PathBuf,
    session: Option<u32>,
    answer: Option<Message>,
}

impl FakeBase {
    /// The payload of the answer, or `None` when the base stays silent.
    fn answer(&mut self, request: &Message) -> io::Result<Option<Vec<u8>>> {
        let text = fs::read_to_string(&self.file)?;
        let mut lines: BTreeMap<&str, String> = text
            .lines()
            .map(|line| line.split_once(' ').unwrap_or((line, "")))
            .map(|(name, content)| (name, content.trim().to_string()))
            .collect();
        let get = |name: &str| parse_hex(lines.get(name).map_or("", String::as_str));
        let mut is_answered = true;
        const READ_VERSIONS: u8 = Command::ReadVersions as u8;
        const READ_HEADER: u8 = Command::ReadHeader as u8;
        const READ_PROFILE: u8 = Command::ReadProfile as u8;
        const APPLY_PROFILE: u8 = Command::ApplyProfile as u8;
        const SAVE_PROFILE: u8 = Command::SaveProfile as u8;
        match request.command {
            READ_VERSIONS => return Ok(Some(get("versions"))),
            READ_HEADER => return Ok(Some(get("header"))),
            READ_PROFILE => {
                let is_last = ProfileNumbers::parse(&get("header"))
                    .is_some_and(|n| n.active != n.last && request.payload == n.last.to_payload());
                return Ok(Some(get(if is_last { "last" } else { "profile" })));
            }
            APPLY_PROFILE if lines.contains_key("refuses") => return Ok(Some(Vec::new())),
            APPLY_PROFILE => {
                let profile = Profile::parse(request.payload.clone())
                    .ok_or_else(|| io::Error::other("not a profile"))?;
                let rotation = profile.get(Field::RotationDegrees).unwrap_or(u32::MAX);
                let profile = match profile.get(Field::SoftEndStopDegrees) {
                    Some(end_stop) if end_stop > rotation => profile
                        .with(Field::SoftEndStopDegrees, rotation)
                        .unwrap_or(profile),
                    _ => profile,
                };
                lines.insert("profile", format_hex(profile.message()));
            }
            SAVE_PROFILE => {
                let (Some(numbers), Some(profile)) = (
                    ProfileNumbers::parse(&get("header")),
                    Profile::parse(request.payload.clone()),
                ) else {
                    return Err(io::Error::other("not a profile"));
                };
                let is_active = profile.number() == numbers.active;
                let name = if is_active { "profile" } else { "last" };
                lines.insert(name, format_hex(&request.payload));
                if is_active && lines.contains_key("deaf") {
                    is_answered = false;
                } else if profile.number() == numbers.last {
                    let saves = lines.get("saves").and_then(|n| n.parse().ok()).unwrap_or(0);
                    lines.insert("saves", (saves + 1).to_string());
                    let active = lines.get("profile").cloned().unwrap_or_default();
                    lines.insert("saved", active);
                    is_answered = !lines.contains_key("silent");
                }
            }
            command => {
                return Err(io::Error::other(format!("unknown command {command:#04x}")));
            }
        }
        let text: String = lines.iter().map(|(n, c)| format!("{n} {c}\n")).collect();
        fs::write(&self.file, text)?;
        Ok(is_answered.then(Vec::new))
    }
}

impl Link for FakeBase {
    fn send(&mut self, report: &Report) -> io::Result<()> {
        const LOCK: u8 = Command::Lock as u8;
        const UNLOCK: u8 = Command::Unlock as u8;
        let request =
            Message::from_report(report).ok_or_else(|| io::Error::other("a damaged report"))?;
        let is_held = fs::read_to_string(&self.file)?
            .lines()
            .any(|line| line == "held");
        let mut answer = request.clone();
        answer.payload.clear();
        match request.command {
            LOCK if is_held => answer.session = 1 << 31,
            LOCK => match self.session {
                Some(holder) => answer.session = holder,
                None => self.session = Some(request.session),
            },
            UNLOCK => {
                self.session = None;
                answer.session = NO_SESSION;
            }
            _ if self.session != Some(request.session) => answer.session = NO_SESSION,
            _ => match self.answer(&request)? {
                Some(payload) => answer.payload = payload,
                None => {
                    self.answer = None;
                    return Ok(());
                }
            },
        }
        self.answer = Some(answer);
        Ok(())
    }

    fn receive(&mut self) -> io::Result<Report> {
        self.answer
            .take()
            .and_then(|answer| answer.to_report())
            .ok_or_else(|| io::Error::other("no answer waits"))
    }
}

fn parse_hex(text: &str) -> Vec<u8> {
    text.split_whitespace()
        .filter_map(|byte| u8::from_str_radix(byte, 16).ok())
        .collect()
}

fn format_hex(bytes: &[u8]) -> String {
    let bytes: Vec<String> = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    bytes.join(" ")
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use super::*;

    const VERSIONS: &str = "versions 0a 02 08 04 12 04 08 01 10 1b\n";
    const HEADER: &str = "header 08 07 10 04\n";
    /// Profile 4 with damping 10.
    const PROFILE: &str = "profile 0a 02 08 04 40 0a\n";
    /// Profile 6 with damping 20.
    const LAST: &str = "last 0a 02 08 06 40 14\n";

    /// A fake base in a directory of its own.
    struct Base {
        usb: PathBuf,
    }

    impl Base {
        fn fake(&self) -> FakeBase {
            FakeBase {
                file: self.usb.join(FAKE_BASE),
                session: None,
                answer: None,
            }
        }

        fn new(name: &str, lines: &[&str]) -> Self {
            let usb =
                std::env::temp_dir().join(format!("simrig-vrs-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&usb);
            fs::create_dir_all(&usb).unwrap();
            fs::write(usb.join(FAKE_BASE), lines.concat()).unwrap();
            Self { usb }
        }

        fn text(&self) -> String {
            fs::read_to_string(self.usb.join(FAKE_BASE)).unwrap()
        }

        fn set_text(&self, text: &str) {
            fs::write(self.usb.join(FAKE_BASE), text).unwrap();
        }
    }

    impl Drop for Base {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.usb);
        }
    }

    impl Control {
        fn set(&mut self, field: Field, value: u32) -> Result<Profile> {
            self.change_active_profile(|profile| profile.with(field, value))
        }
    }

    #[test]
    fn a_change_is_used_and_not_saved() {
        let base = Base::new("apply", &[VERSIONS, HEADER, PROFILE, LAST]);
        let mut control = Control::open(&base.usb).unwrap();
        let state = control.get_state().unwrap();
        assert_eq!(state.versions.firmware.to_string(), "1.27");
        assert_eq!(state.profile.get(Field::Damping), Some(10));

        let profile = control.set(Field::Damping, 11).unwrap();
        assert_eq!(profile.get(Field::Damping), Some(11));
        assert!(base.text().contains("profile 0a 02 08 04 40 0b"));
        assert!(!base.text().contains("saved"));

        assert_eq!(
            control.save_active_profile(profile.number()).unwrap(),
            profile
        );
        assert!(base.text().contains("saved 0a 02 08 04 40 0b"));
    }

    /// The change goes on top of what the base has now, not of what SimRig read before.
    #[test]
    fn a_change_keeps_what_another_program_changed() {
        let base = Base::new(
            "merge",
            &[VERSIONS, HEADER, "profile 0a 02 08 04 40 0a 48 01\n"],
        );
        let mut control = Control::open(&base.usb).unwrap();
        control.get_state().unwrap();
        base.set_text(&[HEADER, "profile 0a 02 08 04 40 0a 48 05\n"].concat());
        control.set(Field::Damping, 11).unwrap();
        assert!(base.text().contains("profile 0a 02 08 04 40 0b 48 05"));
    }

    #[test]
    fn a_base_another_program_holds_is_left_alone() {
        let base = Base::new("held", &[VERSIONS, HEADER, PROFILE, "held\n"]);
        let mut control = Control::open(&base.usb).unwrap();
        let before = base.text();
        let error = control.set(Field::Damping, 11).unwrap_err();
        assert!(matches!(error, ControlError::Held), "{error:?}");
        assert_eq!(base.text(), before);
        // It works again once the other program is done.
        base.set_text(&[VERSIONS, HEADER, PROFILE].concat());
        control.set(Field::Damping, 11).unwrap();
    }

    #[test]
    fn a_value_the_base_ignores_is_an_error() {
        let base = Base::new("refuses", &[VERSIONS, HEADER, PROFILE, "refuses\n"]);
        let mut control = Control::open(&base.usb).unwrap();
        let error = control.set(Field::Damping, 11).unwrap_err();
        assert!(matches!(error, ControlError::Refused), "{error:?}");
    }

    #[test]
    fn a_profile_that_is_not_the_active_one_is_not_written() {
        let base = Base::new("other", &[VERSIONS, HEADER, "profile 0a 02 08 05 40 0a\n"]);
        let mut control = Control::open(&base.usb).unwrap();
        let before = base.text();
        assert!(control.set(Field::Damping, 11).is_err());
        assert_eq!(base.text(), before);
    }

    /// A fake base that keeps the commands it got, and can lose the unlocks.
    struct Recorder {
        fake: FakeBase,
        commands: Rc<RefCell<Vec<u8>>>,
        lost_unlocks: usize,
    }

    impl Link for Recorder {
        fn send(&mut self, report: &Report) -> io::Result<()> {
            self.commands.borrow_mut().push(report[1]);
            if report[1] == Command::Unlock as u8 && self.lost_unlocks > 0 {
                self.lost_unlocks -= 1;
                return Err(io::Error::other("lost"));
            }
            self.fake.send(report)
        }

        fn receive(&mut self) -> io::Result<Report> {
            self.fake.receive()
        }
    }

    fn record(base: &Base, lost_unlocks: usize) -> (Control, Rc<RefCell<Vec<u8>>>) {
        let commands = Rc::<RefCell<Vec<u8>>>::default();
        let link = Recorder {
            fake: base.fake(),
            commands: Rc::clone(&commands),
            lost_unlocks,
        };
        let link = Box::new(link);
        (Control { link }, commands)
    }

    #[test]
    fn the_base_is_unlocked_after_an_error() {
        let base = Base::new("unlock", &[VERSIONS, PROFILE]);
        let (mut control, commands) = record(&base, 0);
        // Without a header nobody knows the active profile: no profile is asked for or written.
        let error = control.set(Field::Damping, 11).unwrap_err();
        assert_eq!(error, ControlError::NoAnswer(Command::ReadHeader));
        assert_eq!(*commands.borrow(), [0x00, 0x02, 0x01]);
    }

    /// The base writes its memory when it gets the last profile, which must not change.
    #[test]
    fn a_save_ends_with_the_last_profile() {
        let base = Base::new("save", &[VERSIONS, HEADER, PROFILE, LAST]);
        let (mut control, commands) = record(&base, 0);
        let active = control.set(Field::Damping, 11).unwrap().number();
        commands.borrow_mut().clear();
        let saved = control.save_active_profile(active).unwrap();
        assert_eq!(saved.get(Field::Damping), Some(11));
        let expected = [0x00, 0x02, 0x04, 0x04, 0x05, 0x05, 0x01];
        assert_eq!(*commands.borrow(), expected);
        for line in [LAST, "saved 0a 02 08 04 40 0b\n", "saves 1\n"] {
            assert!(base.text().contains(line), "{line}: {}", base.text());
        }
    }

    #[test]
    fn the_active_profile_can_be_the_last_one() {
        let base = Base::new("only", &[VERSIONS, "header 08 05 10 04\n", PROFILE]);
        let (mut control, commands) = record(&base, 0);
        let active = control.get_state().unwrap().profile.number();
        commands.borrow_mut().clear();
        control.save_active_profile(active).unwrap();
        let expected = [0x00, 0x02, 0x04, 0x04, 0x05, 0x01];
        assert_eq!(*commands.borrow(), expected);
    }

    /// Without an answer to the active profile nobody knows if the base has it: the last one, which
    /// writes the memory, does not follow.
    #[test]
    fn a_save_stops_when_the_active_profile_is_not_answered() {
        let base = Base::new("deaf", &[VERSIONS, HEADER, PROFILE, LAST, "deaf\n"]);
        let (mut control, commands) = record(&base, 0);
        let active = control.get_state().unwrap().profile.number();
        commands.borrow_mut().clear();
        let error = control.save_active_profile(active).unwrap_err();
        assert_eq!(error, ControlError::NoAnswer(Command::SaveProfile));
        assert_eq!(*commands.borrow(), [0x00, 0x02, 0x04, 0x04, 0x05, 0x01]);
        assert!(!base.text().contains("saves"));
    }

    #[test]
    fn another_profile_is_not_saved_in_place_of_the_one_shown() {
        let base = Base::new("switched", &[VERSIONS, HEADER, PROFILE, LAST]);
        let (mut control, commands) = record(&base, 0);
        let shown = control.get_state().unwrap().profile.number();
        base.set_text(&[VERSIONS, "header 08 07 10 05\n", PROFILE, LAST].concat());
        commands.borrow_mut().clear();
        let error = control.save_active_profile(shown).unwrap_err();
        assert_eq!(error, ControlError::ProfileChanged);
        assert_eq!(*commands.borrow(), [0x00, 0x02, 0x01]);
    }

    /// The base gives the lock to another program in the middle of an operation.
    #[test]
    fn a_lost_lock_is_not_unlocked() {
        struct Losing {
            fake: FakeBase,
            commands: Rc<RefCell<Vec<u8>>>,
        }
        impl Link for Losing {
            fn send(&mut self, report: &Report) -> io::Result<()> {
                self.commands.borrow_mut().push(report[1]);
                self.fake.send(report)?;
                if report[1] == Command::Lock as u8 {
                    self.fake.session = Some(1 << 31);
                }
                Ok(())
            }
            fn receive(&mut self) -> io::Result<Report> {
                self.fake.receive()
            }
        }
        let base = Base::new("losing", &[VERSIONS, HEADER, PROFILE]);
        let commands = Rc::<RefCell<Vec<u8>>>::default();
        let link = Box::new(Losing {
            fake: base.fake(),
            commands: Rc::clone(&commands),
        });
        let error = Control { link }.get_state().unwrap_err();
        assert_eq!(error, ControlError::Held);
        assert_eq!(*commands.borrow(), [0x00, 0x07]);
    }

    #[test]
    fn a_lost_unlock_is_sent_again() {
        let base = Base::new("lost", &[VERSIONS, HEADER, PROFILE]);
        let (mut control, commands) = record(&base, 1);
        control.get_state().unwrap();
        let expected = [0x00, 0x07, 0x02, 0x04, 0x01, 0x01];
        assert_eq!(*commands.borrow(), expected);
    }

    /// Every unlock was lost: the base is still held by this adapter, which can go on.
    #[test]
    fn the_adapter_can_use_a_base_it_could_not_unlock() {
        let base = Base::new("stuck", &[VERSIONS, HEADER, PROFILE]);
        let (mut control, _) = record(&base, UNLOCK_ATTEMPTS);
        control.get_state().unwrap();
        control.get_state().unwrap();
    }

    /// A base that another program holds, from the start or right after SimRig's first unlock. The
    /// other program asks something each time before SimRig takes its answer.
    struct Shared {
        fake: FakeBase,
        is_held: bool,
        unlocks_while_held: Rc<Cell<usize>>,
    }

    impl Link for Shared {
        fn send(&mut self, report: &Report) -> io::Result<()> {
            let is_unlock = report[1] == Command::Unlock as u8;
            if self.is_held {
                let count = self.unlocks_while_held.get() + usize::from(is_unlock);
                self.unlocks_while_held.set(count);
                return Ok(());
            }
            self.is_held = is_unlock;
            self.fake.send(report)
        }

        fn receive(&mut self) -> io::Result<Report> {
            if !self.is_held {
                return self.fake.receive();
            }
            let answer = Message {
                command: Command::ReadProfile as u8,
                session: 1 << 31,
                operation: 7,
                sequence: 7,
                payload: Vec::new(),
            };
            Ok(answer.to_report().unwrap())
        }
    }

    #[test]
    fn another_program_keeps_its_lock() {
        let base = Base::new("shared", &[VERSIONS, HEADER, PROFILE]);
        for is_held in [false, true] {
            let unlocks_while_held = Rc::<Cell<usize>>::default();
            let link = Box::new(Shared {
                fake: base.fake(),
                is_held,
                unlocks_while_held: Rc::clone(&unlocks_while_held),
            });
            let outcome = Control { link }.get_state().map(|_| ());
            let expected = if is_held {
                Err(ControlError::Held)
            } else {
                Ok(())
            };
            assert_eq!(outcome, expected);
            assert_eq!(
                unlocks_while_held.get(),
                0,
                "held from the start: {is_held}"
            );
        }
    }

    /// The kernel waits for a base that hangs: SimRig counts the time, not the attempts.
    #[test]
    fn a_base_that_hangs_is_given_up_soon() {
        struct Hanging;
        impl Link for Hanging {
            fn send(&mut self, _: &Report) -> io::Result<()> {
                Ok(())
            }
            fn receive(&mut self) -> io::Result<Report> {
                thread::sleep(Duration::from_millis(100));
                Err(io::Error::other("no answer"))
            }
        }
        let link = Box::new(Hanging);
        let started_at = Instant::now();
        let error = Control { link }.get_state().unwrap_err();
        assert_eq!(error, ControlError::NoAnswer(Command::Lock));
        assert!(started_at.elapsed() < Duration::from_secs(3));
    }

    fn plug_hidraw(name: &str, descriptor: &[u8]) -> Base {
        let base = Base::new(name, &[]);
        fs::remove_file(base.usb.join(FAKE_BASE)).unwrap();
        let hid = base.usb.join("1-2:1.0/0003:0483:A355.0001");
        fs::create_dir_all(hid.join("hidraw/hidraw7")).unwrap();
        fs::write(hid.join("report_descriptor"), descriptor).unwrap();
        base
    }

    #[test]
    fn the_node_is_the_one_with_the_settings_report() {
        let base = plug_hidraw("node", &[0x05, 0x01, 0x85, 0x01, 0x85, 0x66]);
        assert_eq!(find_node(&base.usb).unwrap(), Path::new("/dev/hidraw7"));
        let base = plug_hidraw("old", &[0x05, 0x01, 0x85, 0x01]);
        let error = find_node(&base.usb).unwrap_err();
        assert!(matches!(error, ControlError::NoSettingsReport), "{error:?}");
        // The pedals have the same report.
        let hids = base.usb.join("1-2:1.0");
        fs::rename(
            hids.join("0003:0483:A355.0001"),
            hids.join("0003:0483:A3BE.0002"),
        )
        .unwrap();
        let error = find_node(&base.usb).unwrap_err();
        assert!(matches!(error, ControlError::NoNode), "{error:?}");
    }
}
