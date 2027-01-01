//! The settings of a VRS device, over its HID feature report, and the fake device of tests.

use std::collections::BTreeMap;
use std::ffi::CString;
use std::fs::{self, OpenOptions};
use std::hash::{BuildHasher, Hasher, RandomState};
use std::io::{self, ErrorKind};
use std::iter;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::thread;
use std::time::{Duration, Instant};

use hidapi::HidApi;

use crate::models::VENDOR;
use crate::profile::{Header, MAX_NAME_BYTES, Profile, ProfileNumber, Versions};
use crate::protocol::{
    Command, LedFrame, MAX_PAYLOAD_BYTES, Message, NO_SESSION, REPORT_ID, REPORT_SIZE, Report,
    RimCommand,
};
use crate::rim;
use crate::settings::Schema;

/// The fake device of tests: a file in a USB device directory outside `/sys`. Each line is a name
/// and bytes in hex: `header`, `profile-4` or `leds`, with `saved-` in front for what its memory
/// has. `saves` counts the writes to it. A line can also be a [`fault`].
pub const FAKE_DEVICE: &str = "simrig-fake-vrs";

/// What a fake device can do wrong.
pub mod fault {
    /// Another program holds it.
    pub const HELD: &str = "held";
    /// It ignores a profile to use.
    pub const REFUSES: &str = "refuses";
    /// It ignores a header.
    pub const REFUSES_HEADER: &str = "refuses-header";
    /// It takes one header and ignores the next ones.
    pub const REFUSES_UNDO: &str = "refuses-undo";
    /// It ignores a profile to use, and does not answer.
    pub const MUTE: &str = "mute";
    /// It does not answer when it gets the active profile to save.
    pub const DEAF: &str = "deaf";
    /// It does not answer when it writes its memory.
    pub const SILENT: &str = "silent";
    /// It takes a header and does not answer to that, or to anything after it: see [`STOPPED`].
    pub const STOPS: &str = "stops";
    /// It answers nothing.
    pub const STOPPED: &str = "stopped";
}

/// How long the device takes to have an answer, usually, and how long SimRig waits for it. A write
/// to the memory of the device can take longer.
const ANSWER_DELAY: Duration = Duration::from_millis(5);
const ANSWER_TIME: Duration = Duration::from_millis(200);
const SAVE_ANSWER_TIME: Duration = Duration::from_secs(3);
const UNLOCK_ATTEMPTS: usize = 3;
/// After this time the device is gone: more attempts would only keep the app waiting.
const UNLOCK_TIME: Duration = Duration::from_secs(1);
/// VRS One holds the device for one operation at a time.
const HELD_DELAY: Duration = Duration::from_millis(30);
const HELD_ATTEMPTS: usize = 10;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ControlError {
    /// The device has no node that takes its settings.
    NoNode,
    /// The firmware has no settings that SimRig can read.
    FirmwareTooOld,
    Denied(PathBuf),
    /// Another program holds the device.
    Held,
    /// The answer is missing or makes no sense.
    NoAnswer(Command),
    /// The device has something else than it got.
    Refused(Command),
    /// The device uses a profile that is not SimRig's.
    OtherProfile,
    /// The profile to copy is not what it was when the user chose it.
    SourceChanged,
    /// The device counts a profile that it never got: a change of profile stopped after the header.
    UnwrittenProfile,
    /// The device has no room for another profile.
    Full,
    /// The device stopped after a part of a change of profile, before it wrote its memory.
    HalfChanged,
    NotInFirmware,
    Io(String),
}

impl ControlError {
    /// What the user reads about a device with this schema.
    pub fn describe(&self, schema: &Schema) -> String {
        let Schema { noun, restart, .. } = schema;
        match self {
            Self::NoNode => format!("The {noun} has no settings interface: plug it in again."),
            Self::FirmwareTooOld => format!(
                "The firmware of the {noun} is too old for its settings: update it with VRS One, \
                 then plug it in again."
            ),
            Self::Denied(path) => format!("No permission to open {}.", path.display()),
            Self::Held => format!("Another program is changing the {noun}, such as VRS One."),
            Self::NoAnswer(command) => format!("The {noun} did not answer ({command:?})."),
            Self::Refused(command) => format!("The {noun} did not take the value ({command:?})."),
            Self::OtherProfile => {
                format!("The {noun} uses another profile now, and SimRig only changes its own.")
            }
            Self::SourceChanged => {
                format!("The profiles of the {noun} are not the same any more: start again.")
            }
            Self::UnwrittenProfile => format!(
                "The {noun} has a profile that was never written: a change that stopped can leave \
                 one. {restart}, or remove the profile in VRS One."
            ),
            Self::Full => {
                format!("The {noun} has no room for another profile: remove one in VRS One.")
            }
            Self::HalfChanged => format!(
                "The {noun} stopped in the middle of a change of profile. {restart}: its memory \
                 still has its profiles as they were."
            ),
            Self::NotInFirmware => {
                format!("The firmware of the {noun} does not have this setting.")
            }
            Self::Io(why) => format!("The {noun} cannot be reached: {why}."),
        }
    }
}

type Result<T> = std::result::Result<T, ControlError>;

/// Why the device does not use and keep the profile of SimRig. Only [`Self::NotTried`] can be tried
/// again by itself: the memory of the device wears.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ActivationError {
    /// Nothing was written.
    NotTried(ControlError),
    /// The device has the profile active that it had before.
    Undone(ControlError),
    /// Nobody knows which profile the device has active. Its memory was not written.
    Unfinished(ControlError),
    /// The device uses the profile, and can forget it without power.
    NotSaved(ControlError),
}

impl From<ControlError> for ActivationError {
    fn from(error: ControlError) -> Self {
        Self::NotTried(error)
    }
}

impl ActivationError {
    /// What the user reads about a device with this schema.
    pub fn describe(&self, schema: &Schema) -> String {
        let noun = schema.noun;
        match self {
            Self::NotTried(e) => e.describe(schema),
            Self::Undone(e) => format!(
                "The {noun} did not confirm the SimRig profile, and has the one active that it had \
                 before. It can use other settings until its power is off. {}",
                e.describe(schema)
            ),
            Self::Unfinished(e) => format!(
                "{} {}",
                ControlError::HalfChanged.describe(schema),
                e.describe(schema)
            ),
            Self::NotSaved(e) => format!(
                "The {noun} uses the SimRig profile, but can forget it without power. {}",
                e.describe(schema)
            ),
        }
    }
}

/// Carries the reports to and from a device.
trait Link {
    fn send(&mut self, report: &Report) -> io::Result<()>;
    /// The answer to the last report sent. The device gives it once.
    fn receive(&mut self) -> io::Result<Report>;
}

/// The profile of SimRig, the only one it changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SimrigProfile {
    Active,
    /// The device has it and uses another one.
    Inactive,
    Missing,
}

/// What the device says about itself.
#[derive(Clone, Debug, PartialEq)]
pub struct DeviceState {
    pub versions: Versions,
    /// The active profile, as the device uses it now, saved or not.
    pub profile: Profile,
    pub simrig_profile: SimrigProfile,
}

pub struct Control {
    link: Box<dyn Link>,
    schema: &'static Schema,
    /// The SimRig profile of the device with this header, if it has one. To find out takes a
    /// question per profile.
    last_search: Option<(Header, Option<ProfileNumber>)>,
}

impl Control {
    /// Opens the settings of a USB device. One without the settings report gets nothing.
    pub fn open(usb: &Path, schema: &'static Schema) -> Result<Self> {
        Ok(Self::new(open_link(usb, schema)?, schema))
    }

    fn new(link: Box<dyn Link>, schema: &'static Schema) -> Self {
        Self {
            link,
            schema,
            last_search: None,
        }
    }

    pub fn get_state(&mut self) -> Result<DeviceState> {
        let mut session = Session::start(self.link.as_mut())?;
        let versions = session.ask(Command::ReadVersions, &[])?;
        let versions =
            Versions::parse(&versions).ok_or(ControlError::NoAnswer(Command::ReadVersions))?;
        if Some(versions.firmware) < self.schema.oldest_firmware {
            return Err(ControlError::FirmwareTooOld);
        }
        let header = session.get_header()?;
        let profile = session.get_profile(header.active())?;
        let simrig_profile = if profile.is_simrig_profile() {
            SimrigProfile::Active
        } else {
            let last_search = self.last_search.take().filter(|(h, _)| *h == header);
            let found = match last_search {
                Some((_, number)) => number,
                None => session.find_simrig_profile(&header)?.map(|p| p.number()),
            };
            self.last_search = Some((header, found));
            match found {
                Some(_) => SimrigProfile::Inactive,
                None => SimrigProfile::Missing,
            }
        };
        Ok(DeviceState {
            versions,
            profile,
            simrig_profile,
        })
    }

    pub fn list_profiles(&mut self) -> Result<Vec<Profile>> {
        let mut session = Session::start(self.link.as_mut())?;
        let header = session.get_header()?;
        let numbers = header.numbers();
        numbers.map(|number| session.get_profile(number)).collect()
    }

    /// Makes the device use the profile of SimRig, also after it was without power. Nothing changes
    /// if it does already, or has none.
    pub fn activate_simrig_profile(&mut self) -> std::result::Result<(), ActivationError> {
        let mut session = Session::start(self.link.as_mut())?;
        let header = session.get_header()?;
        let last_search = self.last_search.as_ref().filter(|(h, _)| *h == header);
        let number = last_search.and_then(|(_, number)| *number);
        let known = number
            .map(|number| session.get_profile(number))
            .transpose()?;
        let found = match known.filter(Profile::is_simrig_profile) {
            Some(profile) => Some(profile),
            None => session.find_simrig_profile(&header)?,
        };
        self.last_search = Some((header.clone(), found.as_ref().map(Profile::number)));
        let Some(profile) = found else {
            return Ok(());
        };
        if profile.number() == header.active() {
            return Ok(());
        }
        let chosen = header
            .with_active(profile.number())
            .ok_or(ControlError::NoAnswer(Command::ReadHeader))?;
        session.activate(&header, &chosen, &self.schema.limit.apply(&profile))
    }

    /// Copies the settings of a profile, as the device uses them now, to the profile of SimRig, and
    /// activates that one. A device without it gets it, after its other profiles.
    pub fn copy_to_simrig_profile(
        &mut self,
        source: &Profile,
    ) -> std::result::Result<(), ActivationError> {
        let mut session = Session::start(self.link.as_mut())?;
        let header = session.get_header()?;
        if source.number() > header.last() {
            return Err(ControlError::SourceChanged.into());
        }
        let current = session.get_profile(source.number())?;
        if current.name() != source.name() {
            return Err(ControlError::SourceChanged.into());
        }
        let chosen = match session.find_simrig_profile(&header)? {
            Some(profile) => header.with_active(profile.number()),
            None => header.with_new_profile(),
        };
        let chosen = chosen.ok_or(ControlError::Full)?;
        let copy = current
            .to_simrig_profile(chosen.active())
            .ok_or(ControlError::NoAnswer(Command::ReadProfile))?;
        session.activate(&header, &chosen, &self.schema.limit.apply(&copy))
    }

    /// Changes the active profile, if it is SimRig's, and returns it. `change` gets the profile as
    /// the device has it now, and gives `None` for a setting that the firmware does not have.
    /// Without [`Control::save_active_profile`] the device forgets the change when it has no power.
    pub fn change_active_profile(
        &mut self,
        change: impl FnOnce(&Profile) -> Option<Profile>,
    ) -> Result<Profile> {
        let mut session = Session::start(self.link.as_mut())?;
        let header = session.get_header()?;
        let current = session.get_active_simrig_profile(&header)?;
        let changed = change(&current).ok_or(ControlError::NotInFirmware)?;
        if changed == current {
            return Ok(current);
        }
        session.apply_profile(&changed)?;
        Ok(changed)
    }

    /// Writes the active profile, if it is SimRig's, to the memory of the device, as the device
    /// uses it now. Returns it.
    pub fn save_active_profile(&mut self) -> Result<Profile> {
        let mut session = Session::start(self.link.as_mut())?;
        let header = session.get_header()?;
        let active = session.get_active_simrig_profile(&header)?;
        let last = session.get_last_profile(&header, &active)?;
        session.save_profile(&active, &last)?;
        Ok(active)
    }
}

/// Opens the node of the product of the schema, and no other.
fn open_link(usb: &Path, schema: &'static Schema) -> Result<Box<dyn Link>> {
    let fake = usb.join(FAKE_DEVICE);
    Ok(if !usb.starts_with("/sys") && fake.is_file() {
        Box::new(FakeDevice::new(fake, schema))
    } else {
        Box::new(Hidraw::open(
            &find_node(usb, schema.product)?,
            schema.product,
        )?)
    })
}

/// An open R295, and never another device: a session with it takes a [`RimCommand`] too.
struct RimLink(Box<dyn Link>);

impl RimLink {
    fn open(usb: &Path) -> Result<Self> {
        open_link(usb, &rim::SCHEMA).map(Self)
    }
}

impl Link for RimLink {
    fn send(&mut self, report: &Report) -> io::Result<()> {
        self.0.send(report)
    }

    fn receive(&mut self) -> io::Result<Report> {
        self.0.receive()
    }
}

/// Colors the LEDs of an R295, until it loses power.
pub fn set_rim_leds(usb: &Path, leds: &LedFrame) -> Result<()> {
    let mut link = RimLink::open(usb)?;
    let mut session = Session::start(&mut link)?;
    session
        .channel
        .send_rim_command(RimCommand::SetLeds, &leds.to_payload())
}

/// Asks the device and takes its answers.
struct Channel<'a, L: Link + ?Sized> {
    link: &'a mut L,
    session: u32,
    operation: u32,
    sequence: u32,
}

impl Channel<'_, RimLink> {
    /// The rim does not answer these commands.
    fn send_rim_command(&mut self, command: RimCommand, payload: &[u8]) -> Result<()> {
        self.send_request(command as u8, payload).map(|_| ())
    }
}

impl<L: Link + ?Sized> Channel<'_, L> {
    fn ask(&mut self, command: Command, payload: &[u8]) -> Result<Vec<u8>> {
        self.ask_until(command, payload, Instant::now() + ANSWER_TIME)
    }

    /// Returns the message, as the answer repeats most of it. Any number goes: use it only through
    /// a method that takes the type of a command.
    fn send_request(&mut self, command: u8, payload: &[u8]) -> Result<Message> {
        let request = Message {
            command,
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
        Ok(request)
    }

    fn ask_until(
        &mut self,
        command: Command,
        payload: &[u8],
        deadline: Instant,
    ) -> Result<Vec<u8>> {
        let request = self.send_request(command as u8, payload)?;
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
            // The session is that of the program that holds the device, also in an answer to it.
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

    /// Sends it again when there is no answer, but not once another program holds the device: it
    /// must keep its lock.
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

/// The device, held: no other program can change it. Dropping the session lets the device go, after
/// an error too, or it would refuse every program.
struct Session<'a, L: Link + ?Sized> {
    channel: Channel<'a, L>,
    /// Another program has the device now: an unlock would take it from that program.
    is_lost: bool,
}

impl<'a, L: Link + ?Sized> Session<'a, L> {
    fn start(link: &'a mut L) -> Result<Self> {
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
                    // The device can be locked, with only the answer lost.
                    channel.unlock();
                    return Err(e);
                }
            }
        }
        Err(ControlError::Held)
    }

    fn ask(&mut self, command: Command, payload: &[u8]) -> Result<Vec<u8>> {
        self.ask_until(command, payload, Instant::now() + ANSWER_TIME)
    }

    fn ask_until(
        &mut self,
        command: Command,
        payload: &[u8],
        deadline: Instant,
    ) -> Result<Vec<u8>> {
        let answer = self.channel.ask_until(command, payload, deadline);
        self.is_lost |= matches!(answer, Err(ControlError::Held));
        answer
    }

    fn get_header(&mut self) -> Result<Header> {
        let header = self.ask(Command::ReadHeader, &[])?;
        Header::parse(header).ok_or(ControlError::NoAnswer(Command::ReadHeader))
    }

    fn get_profile(&mut self, number: ProfileNumber) -> Result<Profile> {
        let message = self.ask(Command::ReadProfile, &number.to_payload())?;
        let profile = Profile::parse(message)
            // A full report has more to come, and a part of a profile must never be written back.
            .filter(|p| p.message().len() < MAX_PAYLOAD_BYTES)
            .ok_or(ControlError::NoAnswer(Command::ReadProfile))?;
        Some(profile)
            .filter(|p| p.number() == number)
            .ok_or(ControlError::UnwrittenProfile)
    }

    fn get_active_simrig_profile(&mut self, header: &Header) -> Result<Profile> {
        Some(self.get_profile(header.active())?)
            .filter(Profile::is_simrig_profile)
            .ok_or(ControlError::OtherProfile)
    }

    /// The last profile, which can be the one at hand.
    fn get_last_profile(&mut self, header: &Header, at_hand: &Profile) -> Result<Profile> {
        if header.last() == at_hand.number() {
            return Ok(at_hand.clone());
        }
        self.get_profile(header.last())
    }

    /// The active one if there are more. A new one is the last, so the search goes from there.
    fn find_simrig_profile(&mut self, header: &Header) -> Result<Option<Profile>> {
        let active = header.active();
        let others = header.numbers().rev().filter(|number| *number != active);
        for number in iter::once(active).chain(others) {
            let profile = self.get_profile(number)?;
            if profile.is_simrig_profile() {
                return Ok(Some(profile));
            }
        }
        Ok(None)
    }

    /// The device uses the profile at once, if it is the active one, and forgets it without power.
    fn apply_profile(&mut self, profile: &Profile) -> Result<()> {
        self.ask(Command::ApplyProfile, profile.message())?;
        match self.get_profile(profile.number()) {
            Ok(kept) if kept == *profile => Ok(()),
            Ok(_) | Err(ControlError::UnwrittenProfile) => {
                Err(ControlError::Refused(Command::ApplyProfile))
            }
            Err(e) => Err(e),
        }
    }

    /// Writes a profile to the memory of the device, and the header with it. The device only writes
    /// when it gets the last profile, so that one follows, as it is.
    fn save_profile(&mut self, profile: &Profile, last: &Profile) -> Result<()> {
        let deadline = Instant::now() + SAVE_ANSWER_TIME;
        if profile != last {
            self.ask_until(Command::SaveProfile, profile.message(), deadline)?;
        }
        self.ask_until(Command::SaveProfile, last.message(), deadline)?;
        Ok(())
    }

    /// Makes `profile`, with these settings, the active one, as `chosen` says, and saves both. If
    /// the device does not take them, it gets back the choice it had `before`.
    fn activate(
        &mut self,
        before: &Header,
        chosen: &Header,
        profile: &Profile,
    ) -> std::result::Result<(), ActivationError> {
        let last = self.get_last_profile(chosen, profile)?;
        let outcome = self
            .write_header(chosen)
            .and_then(|()| self.apply_profile(profile));
        if let Err(e) = outcome {
            return Err(match self.undo_choice(before) {
                Ok(()) => ActivationError::Undone(e),
                Err(_) => ActivationError::Unfinished(e),
            });
        }
        self.save_profile(profile, &last)
            .map_err(ActivationError::NotSaved)
    }

    fn undo_choice(&mut self, before: &Header) -> Result<()> {
        // The device is another program's now.
        if self.is_lost {
            return Err(ControlError::Held);
        }
        let header = self.get_header();
        if header.is_ok_and(|header| header.is_same_choice(before)) {
            return Ok(());
        }
        self.write_header(before)
    }

    fn write_header(&mut self, header: &Header) -> Result<()> {
        self.ask(Command::WriteHeader, header.message())?;
        if !self.get_header()?.is_same_choice(header) {
            return Err(ControlError::Refused(Command::WriteHeader));
        }
        Ok(())
    }
}

impl<L: Link + ?Sized> Drop for Session<'_, L> {
    fn drop(&mut self) {
        if !self.is_lost {
            self.channel.unlock();
        }
    }
}

/// The same for the life of the adapter: if an unlock is lost, the device is still held by this
/// session, and the next operation can go on and unlock it.
static SESSION_ID: LazyLock<u32> = LazyLock::new(create_random_number);

/// Never [`NO_SESSION`]: it has 31 bits, like the numbers of VRS One.
fn create_random_number() -> u32 {
    (RandomState::new().build_hasher().finish() >> 33) as u32
}

/// The hidraw node of a USB device that takes the settings report. The pedals have the same report,
/// and can be on the port of the device a moment later: only a node of the device counts.
fn find_node(usb: &Path, product: u16) -> Result<PathBuf> {
    let list = |directory: &Path| -> Vec<PathBuf> {
        let entries = fs::read_dir(directory).into_iter().flatten().flatten();
        entries.map(|entry| entry.path()).collect()
    };
    let base = format!("0003:{VENDOR:04X}:{product:04X}.");
    let is_device = |hid: &PathBuf| {
        let name = hid.file_name().unwrap_or_default();
        name.to_string_lossy().starts_with(&base)
    };
    let mut without_report = false;
    let hids = list(usb).into_iter().flat_map(|interface| list(&interface));
    for hid in hids.filter(is_device) {
        let Some(node) = list(&hid.join("hidraw")).into_iter().next() else {
            continue;
        };
        // It can go away meanwhile, and then it does not tell what the device can do.
        let Ok(descriptor) = fs::read(hid.join("report_descriptor")) else {
            continue;
        };
        // The item "Report ID (0x66)".
        if descriptor.windows(2).any(|item| item == [0x85, REPORT_ID]) {
            return Ok(Path::new("/dev").join(node.file_name().unwrap_or_default()));
        }
        without_report = true;
    }
    Err(if without_report {
        ControlError::FirmwareTooOld
    } else {
        ControlError::NoNode
    })
}

struct Hidraw {
    device: hidapi::HidDevice,
}

impl Hidraw {
    /// The node can belong to another device by now: only one of this product counts.
    fn open(path: &Path, product: u16) -> Result<Self> {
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
        let opened = device
            .get_device_info()
            .map_err(|e| ControlError::Io(e.to_string()))?;
        if (opened.vendor_id(), opened.product_id()) != (VENDOR, product) {
            return Err(ControlError::NoNode);
        }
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

/// Answers like a device, from and to the file.
struct FakeDevice {
    file: PathBuf,
    schema: &'static Schema,
    session: Option<u32>,
    answer: Option<Message>,
    /// The profiles that the next write of the memory takes.
    to_save: Vec<ProfileNumber>,
}

/// What the real ones answer for a number past the last profile: the default values, the name
/// "Default" and no number.
const UNWRITTEN_PROFILE: &[u8] = b"\x0a\x09\x12\x07Default\x40\x00";

impl FakeDevice {
    fn new(file: PathBuf, schema: &'static Schema) -> Self {
        Self {
            file,
            schema,
            session: None,
            answer: None,
            to_save: Vec::new(),
        }
    }

    /// The payload of the answer, or `None` when the device stays silent.
    fn answer(&mut self, request: &Message) -> io::Result<Option<Vec<u8>>> {
        let text = fs::read_to_string(&self.file)?;
        let mut lines: BTreeMap<String, String> = text
            .lines()
            .map(|line| line.split_once(' ').unwrap_or((line, "")))
            .map(|(name, content)| (name.into(), content.trim().into()))
            .collect();
        let get = |name: &str| lines.get(name).map(|content| parse_hex(content));
        let header = Header::parse(get("header").unwrap_or_default());
        let count = header.as_ref().map_or(0, |h| h.numbers().count());
        let get_profile = |payload: &[u8]| {
            Profile::parse(payload.to_vec())
                .filter(|p| header.as_ref().is_some_and(|h| p.number() <= h.last()))
                .and_then(|p| {
                    let name = p.name().into_bytes();
                    p.with_header(p.number(), &name[..name.len().min(MAX_NAME_BYTES)])
                })
                .ok_or_else(|| io::Error::other("not a profile of the device"))
        };
        const READ_VERSIONS: u8 = Command::ReadVersions as u8;
        const READ_HEADER: u8 = Command::ReadHeader as u8;
        const WRITE_HEADER: u8 = Command::WriteHeader as u8;
        const READ_PROFILE: u8 = Command::ReadProfile as u8;
        const APPLY_PROFILE: u8 = Command::ApplyProfile as u8;
        const SAVE_PROFILE: u8 = Command::SaveProfile as u8;
        const SET_LEDS: u8 = RimCommand::SetLeds as u8;
        let mut is_answered = true;
        // Like the real one, it keeps the limited setting inside its range. It cuts long names:
        // what the real one does with them is not known.
        match request.command {
            READ_VERSIONS => return Ok(Some(get("versions").unwrap_or_default())),
            READ_HEADER => return Ok(Some(get("header").unwrap_or_default())),
            READ_PROFILE => {
                let number = ProfileNumber::parse(&request.payload)
                    .ok_or_else(|| io::Error::other("not a number of a profile"))?;
                let profile = get(&format!("profile-{number}"));
                return Ok(Some(profile.unwrap_or_else(|| UNWRITTEN_PROFILE.to_vec())));
            }
            WRITE_HEADER if lines.contains_key(fault::REFUSES_HEADER) => {
                return Ok(Some(Vec::new()));
            }
            WRITE_HEADER => {
                let header = Header::parse(request.payload.clone())
                    .ok_or_else(|| io::Error::other("not a header"))?;
                for number in count.min(header.numbers().count())..count {
                    lines.remove(&format!("profile-{number}"));
                }
                lines.insert("header".into(), format_hex(header.message()));
                if lines.contains_key(fault::REFUSES_UNDO) {
                    lines.insert(fault::REFUSES_HEADER.into(), String::new());
                }
                if lines.contains_key(fault::STOPS) {
                    lines.insert(fault::STOPPED.into(), String::new());
                    is_answered = false;
                }
            }
            APPLY_PROFILE if lines.contains_key(fault::REFUSES) => return Ok(Some(Vec::new())),
            APPLY_PROFILE if lines.contains_key(fault::MUTE) => return Ok(None),
            APPLY_PROFILE => {
                let profile = self.schema.limit.apply(&get_profile(&request.payload)?);
                let name = format!("profile-{}", profile.number());
                lines.insert(name, format_hex(profile.message()));
            }
            SAVE_PROFILE => {
                let profile = get_profile(&request.payload)?;
                let number = profile.number();
                let is = |of: fn(&Header) -> ProfileNumber| header.as_ref().map(of) == Some(number);
                let (is_active, is_last) = (is(Header::active), is(Header::last));
                lines.insert(format!("profile-{number}"), format_hex(profile.message()));
                self.to_save.push(number);
                if is_active && lines.contains_key(fault::DEAF) {
                    is_answered = false;
                } else if is_last {
                    let saves = lines.get("saves").and_then(|n| n.parse().ok()).unwrap_or(0);
                    lines.insert("saves".into(), (saves + 1).to_string());
                    let written = self.to_save.drain(..).map(|n| format!("profile-{n}"));
                    for name in written.chain(iter::once("header".into())) {
                        let content = lines.get(&name).cloned().unwrap_or_default();
                        lines.insert(format!("saved-{name}"), content);
                    }
                    is_answered = !lines.contains_key(fault::SILENT);
                }
            }
            SET_LEDS if self.schema.product == rim::PRODUCT => {
                let leds = request.payload.strip_prefix(&[0x0a, 180, 1]);
                let leds = leds.filter(|leds| leds.len() == 180);
                let leds = leds.ok_or_else(|| io::Error::other("not the colors of 60 LEDs"))?;
                lines.insert("leds".into(), format_hex(leds));
                is_answered = false;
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

impl Link for FakeDevice {
    fn send(&mut self, report: &Report) -> io::Result<()> {
        const LOCK: u8 = Command::Lock as u8;
        const UNLOCK: u8 = Command::Unlock as u8;
        let request =
            Message::from_report(report).ok_or_else(|| io::Error::other("a damaged report"))?;
        let text = fs::read_to_string(&self.file)?;
        let has = |fault: &str| text.lines().any(|line| line.trim_end() == fault);
        if has(fault::STOPPED) {
            self.answer = None;
            return Ok(());
        }
        let is_held = has(fault::HELD);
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
    use crate::base::{self, DAMPING};
    use crate::profile::{Field, SIMRIG_PROFILE};
    use crate::protocol::LED_COUNT;

    const VERSIONS: &str = "versions 0a 02 08 04 12 04 08 01 10 1b\n";
    /// 7 profiles, number 4 active, 100 at most.
    const HEADER: &str = "header 08 07 10 04 18 64\n";

    /// A line of the fake base: a profile with these settings, damping first.
    fn profile_line(number: u8, name: &str, settings: &str) -> String {
        let mut header = if number == 0 { vec![] } else { vec![8, number] };
        header.extend([0x12, name.len() as u8]);
        header.extend(name.as_bytes());
        let header = [&[0x0a, header.len() as u8], &header[..]].concat();
        format!("profile-{number} {} 40 {settings}\n", format_hex(&header))
    }

    /// Profile 4 is SimRig's, with damping 10.
    fn simrig_line() -> String {
        profile_line(4, SIMRIG_PROFILE, "0a")
    }

    /// Profile 6 with damping 20.
    fn last_line() -> String {
        profile_line(6, "Last", "14")
    }

    /// A base with SimRig's profile active.
    fn ready(name: &str, more: &str) -> Base {
        let lines = [VERSIONS, HEADER, &simrig_line(), &last_line(), more];
        Base::new(name, &lines)
    }

    /// A fake base in a directory of its own.
    struct Base {
        usb: PathBuf,
    }

    impl Base {
        fn fake(&self) -> FakeDevice {
            FakeDevice::new(self.usb.join(FAKE_DEVICE), &base::SCHEMA)
        }

        fn new(name: &str, lines: &[&str]) -> Self {
            let usb =
                std::env::temp_dir().join(format!("simrig-vrs-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&usb);
            fs::create_dir_all(&usb).unwrap();
            let mut text = lines.concat();
            for number in 0..7 {
                if !text.contains(&format!("profile-{number} ")) {
                    text += &profile_line(number, &format!("Profile {number}"), "00");
                }
            }
            fs::write(usb.join(FAKE_DEVICE), text).unwrap();
            Self { usb }
        }

        fn text(&self) -> String {
            fs::read_to_string(self.usb.join(FAKE_DEVICE)).unwrap()
        }

        fn set_text(&self, text: &str) {
            fs::write(self.usb.join(FAKE_DEVICE), text).unwrap();
        }

        fn has_line(&self, line: &str) -> bool {
            self.text().lines().any(|l| l == line.trim_end())
        }

        /// Off and on: what is not in the memory is gone.
        fn cycle_power(&self) {
            let text = self.text();
            let is_saved = |name: &str| text.contains(&format!("saved-{name}"));
            let kept = text.lines().filter_map(|line| {
                let name = line.split(' ').next().unwrap();
                match line.strip_prefix("saved-") {
                    Some(saved) => Some(saved),
                    None => (!is_saved(name)).then_some(line),
                }
            });
            self.set_text(&kept.map(|line| format!("{line}\n")).collect::<String>());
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
        let base = ready("apply", "");
        let mut control = Control::open(&base.usb, &base::SCHEMA).unwrap();
        let state = control.get_state().unwrap();
        assert_eq!(state.versions.firmware.to_string(), "1.27");
        assert_eq!(state.simrig_profile, SimrigProfile::Active);
        assert_eq!(state.profile.get(DAMPING), Some(10));

        let profile = control.set(DAMPING, 11).unwrap();
        assert_eq!(profile.get(DAMPING), Some(11));
        let changed = profile_line(4, SIMRIG_PROFILE, "0b");
        assert!(base.has_line(&changed));
        assert!(!base.text().contains("saved"));

        assert_eq!(control.save_active_profile().unwrap(), profile);
        assert!(base.has_line(&format!("saved-{changed}")));
    }

    /// The change goes on top of what the base has now, not of what SimRig read before.
    #[test]
    fn a_change_keeps_what_another_program_changed() {
        let line = |settings| profile_line(4, SIMRIG_PROFILE, settings);
        let base = Base::new("merge", &[VERSIONS, HEADER, &line("0a 48 01")]);
        let mut control = Control::open(&base.usb, &base::SCHEMA).unwrap();
        control.get_state().unwrap();
        base.set_text(&[HEADER, &line("0a 48 05")].concat());
        control.set(DAMPING, 11).unwrap();
        assert!(base.has_line(&line("0b 48 05")));
    }

    #[test]
    fn a_base_another_program_holds_is_left_alone() {
        let base = ready("held", "held\n");
        let mut control = Control::open(&base.usb, &base::SCHEMA).unwrap();
        let before = base.text();
        let error = control.set(DAMPING, 11).unwrap_err();
        assert!(matches!(error, ControlError::Held), "{error:?}");
        assert_eq!(base.text(), before);
        // It works again once the other program is done.
        base.set_text(&before.replace("held\n", ""));
        control.set(DAMPING, 11).unwrap();
    }

    #[test]
    fn a_value_the_base_ignores_is_an_error() {
        let base = ready("refuses", "refuses\n");
        let mut control = Control::open(&base.usb, &base::SCHEMA).unwrap();
        let error = control.set(DAMPING, 11).unwrap_err();
        assert!(matches!(error, ControlError::Refused(_)), "{error:?}");
    }

    #[test]
    fn a_profile_with_the_number_of_another_one_is_not_written() {
        let wrong = profile_line(5, SIMRIG_PROFILE, "0a").replace("profile-5", "profile-4");
        let base = Base::new("other", &[VERSIONS, HEADER, &wrong]);
        let mut control = Control::open(&base.usb, &base::SCHEMA).unwrap();
        let before = base.text();
        assert!(control.set(DAMPING, 11).is_err());
        assert_eq!(base.text(), before);
    }

    /// The profiles of the user are read and copied, never written.
    #[test]
    fn the_active_profile_of_the_user_is_not_written() {
        for (more, expected) in [
            (last_line(), SimrigProfile::Missing),
            (
                profile_line(6, SIMRIG_PROFILE, "14"),
                SimrigProfile::Inactive,
            ),
        ] {
            let mine = profile_line(4, "Mine", "0a");
            let base = Base::new("mine", &[VERSIONS, HEADER, &mine, &more]);
            let (mut control, commands) = record(&base, 0);
            let before = base.text();
            assert_eq!(control.get_state().unwrap().simrig_profile, expected);
            commands.borrow_mut().clear();
            let change = control.set(DAMPING, 11);
            assert_eq!(change, Err(ControlError::OtherProfile));
            let save = control.save_active_profile();
            assert_eq!(save, Err(ControlError::OtherProfile));
            assert_eq!(*commands.borrow(), [0, 2, 4, 1, 0, 2, 4, 1]);
            assert_eq!(base.text(), before);
        }
    }

    /// The names are read again only when the header changed.
    #[test]
    fn the_simrig_profile_is_looked_up_once() {
        let mine = profile_line(4, "Mine", "0a");
        let base = Base::new("lookup", &[VERSIONS, HEADER, &mine]);
        let (mut control, commands) = record(&base, 0);
        let count_questions = |control: &mut Control| {
            commands.borrow_mut().clear();
            control.get_state().unwrap();
            let questions = commands.borrow();
            questions.iter().filter(|c| **c == 0x04).count()
        };
        // The active one is read twice: for its settings and for its name.
        assert_eq!(count_questions(&mut control), 1 + 7);
        assert_eq!(count_questions(&mut control), 1);
        base.set_text(&base.text().replace("08 07", "08 06"));
        assert_eq!(count_questions(&mut control), 1 + 6);
        // To look for it at the start is enough too.
        base.set_text(&base.text().replace("08 06", "08 05"));
        control.activate_simrig_profile().unwrap();
        assert_eq!(count_questions(&mut control), 1);
    }

    #[test]
    fn the_simrig_profile_is_activated_and_stays_active_without_power() {
        let mine = profile_line(4, "Mine", "0a");
        let own = profile_line(5, SIMRIG_PROFILE, "1e");
        let base = Base::new("activate", &[VERSIONS, HEADER, &mine, &own, &last_line()]);
        let (mut control, commands) = record(&base, 0);
        control.activate_simrig_profile().unwrap();
        let header = HEADER.replace("10 04", "10 05");
        for _ in 0..2 {
            for line in [&header, &mine, &own, &last_line()] {
                assert!(base.has_line(line), "{line}: {}", base.text());
            }
            let state = control.get_state().unwrap();
            assert_eq!(state.simrig_profile, SimrigProfile::Active);
            assert_eq!(state.profile.get(DAMPING), Some(30));
            base.cycle_power();
        }
        // Nothing to do: nothing is written.
        commands.borrow_mut().clear();
        control.activate_simrig_profile().unwrap();
        assert_eq!(*commands.borrow(), [0x00, 0x02, 0x04, 0x01]);
    }

    #[test]
    fn a_base_without_a_simrig_profile_keeps_its_own() {
        let mine = profile_line(4, "Mine", "0a");
        let base = Base::new("none", &[VERSIONS, HEADER, &mine]);
        let before = base.text();
        let mut control = Control::open(&base.usb, &base::SCHEMA).unwrap();
        control.activate_simrig_profile().unwrap();
        assert_eq!(base.text(), before);
    }

    #[test]
    fn a_copy_is_a_new_profile_after_the_others() {
        let mine = profile_line(4, "Mine", "0a 48 05");
        let base = Base::new("copy", &[VERSIONS, HEADER, &mine, &last_line()]);
        let (mut control, commands) = record(&base, 0);
        let profiles = control.list_profiles().unwrap();
        assert_eq!(profiles.len(), 7);
        commands.borrow_mut().clear();
        control.copy_to_simrig_profile(&profiles[4]).unwrap();
        // The memory is written once, with the last profile: the new one.
        assert_eq!(list_writes(&commands), [3, 6, 5]);
        for _ in 0..2 {
            let new = profile_line(7, SIMRIG_PROFILE, "0a 48 05");
            for line in ["header 08 08 10 07 18 64", &mine, &last_line(), &new] {
                assert!(base.has_line(line), "{line}: {}", base.text());
            }
            base.cycle_power();
        }
    }

    #[test]
    fn a_second_copy_replaces_the_first() {
        let own = profile_line(5, SIMRIG_PROFILE, "1e");
        let lines = [VERSIONS, HEADER, &own, &last_line()];
        let base = Base::new("again", &lines);
        let mut control = Control::open(&base.usb, &base::SCHEMA).unwrap();
        let profiles = control.list_profiles().unwrap();
        // The settings of the moment count, not those of the list.
        let last = profile_line(6, "Last", "15");
        base.set_text(&base.text().replace(&last_line(), &last));
        control.copy_to_simrig_profile(&profiles[6]).unwrap();
        base.cycle_power();
        let own = profile_line(5, SIMRIG_PROFILE, "15");
        for line in ["header 08 07 10 05 18 64", &own, &last] {
            assert!(base.has_line(line), "{line}: {}", base.text());
        }
    }

    #[test]
    fn a_copy_that_cannot_be_made_changes_nothing() {
        let mine = profile_line(4, "Mine", "0a");
        let full = HEADER.replace("18 64", "18 07");
        let base = Base::new("full", &[VERSIONS, &full, &mine, &last_line()]);
        let mut control = Control::open(&base.usb, &base::SCHEMA).unwrap();
        let profiles = control.list_profiles().unwrap();
        let before = base.text();
        let error = control.copy_to_simrig_profile(&profiles[4]);
        assert_eq!(error, Err(ActivationError::NotTried(ControlError::Full)));
        assert_eq!(base.text(), before);

        // The profiles moved up: another program removed one after the user chose.
        for changed in [
            before.replace(&full, "header 08 04\n"),
            before.replace(&mine, &profile_line(4, "Other", "0a")),
        ] {
            base.set_text(&changed);
            let error = control.copy_to_simrig_profile(&profiles[4]);
            let expected = ActivationError::NotTried(ControlError::SourceChanged);
            assert_eq!(error, Err(expected));
            assert_eq!(base.text(), changed);
        }
    }

    /// Whatever fails, the base goes on with the profile it had. Its memory is not written, and no
    /// profile of the user is sent to it.
    #[test]
    fn a_failed_activation_is_undone() {
        for (fault, expected, writes) in [
            (
                fault::REFUSES_HEADER,
                ControlError::Refused(Command::WriteHeader),
                &[3][..],
            ),
            (
                fault::REFUSES,
                ControlError::Refused(Command::ApplyProfile),
                &[3, 6, 3],
            ),
            (
                fault::MUTE,
                ControlError::NoAnswer(Command::ApplyProfile),
                &[3, 6, 3],
            ),
        ] {
            let mine = profile_line(4, "Mine", "0a");
            let lines = [VERSIONS, HEADER, &mine, &last_line(), fault, "\n"];
            let base = Base::new("fault", &lines);
            let (mut control, commands) = record(&base, 0);
            let profiles = control.list_profiles().unwrap();
            commands.borrow_mut().clear();
            let error = control.copy_to_simrig_profile(&profiles[4]);
            assert_eq!(error, Err(ActivationError::Undone(expected)), "{fault}");
            for line in [HEADER, &mine, &last_line()] {
                assert!(base.has_line(line), "{fault}: {}", base.text());
            }
            assert!(!base.text().contains("saved"), "{fault}");
            assert_eq!(list_writes(&commands), writes, "{fault}");
            assert_eq!(commands.borrow().last(), Some(&0x01), "{fault}");
        }
    }

    #[test]
    fn a_base_that_stops_in_an_activation_is_given_up_soon() {
        let mine = profile_line(4, "Mine", "0a");
        let lines = [VERSIONS, HEADER, &mine, fault::STOPS, "\n"];
        let base = Base::new("stops", &lines);
        let (mut control, commands) = record(&base, 0);
        let profiles = control.list_profiles().unwrap();
        let started_at = Instant::now();
        let error = control.copy_to_simrig_profile(&profiles[4]);
        let cause = ControlError::NoAnswer(Command::WriteHeader);
        assert_eq!(error, Err(ActivationError::Unfinished(cause)));
        assert!(started_at.elapsed() < Duration::from_secs(2));
        assert_eq!(list_writes(&commands), [3, 3]);
        assert!(!base.text().contains("saved"));
    }

    /// The base answers to the undo and ignores it: only its header tells.
    #[test]
    fn an_undo_is_checked() {
        let mine = profile_line(4, "Mine", "0a");
        let faults = [fault::MUTE, "\n", fault::REFUSES_UNDO, "\n"].concat();
        let base = Base::new("undo", &[VERSIONS, HEADER, &mine, &faults]);
        let (mut control, commands) = record(&base, 0);
        let profiles = control.list_profiles().unwrap();
        let error = control.copy_to_simrig_profile(&profiles[4]);
        let cause = ControlError::NoAnswer(Command::ApplyProfile);
        assert_eq!(error, Err(ActivationError::Unfinished(cause)));
        assert_eq!(list_writes(&commands), [3, 6, 3]);
    }

    /// The new profile can be used, and it is not certain that the base keeps it.
    #[test]
    fn an_activation_without_an_answer_to_the_save_is_kept() {
        let mine = profile_line(4, "Mine", "0a");
        let lines = [VERSIONS, HEADER, &mine, fault::SILENT, "\n"];
        let base = Base::new("unsaved", &lines);
        let (mut control, commands) = record(&base, 0);
        let profiles = control.list_profiles().unwrap();
        let error = control.copy_to_simrig_profile(&profiles[4]);
        let cause = ControlError::NoAnswer(Command::SaveProfile);
        assert_eq!(error, Err(ActivationError::NotSaved(cause)));
        assert_eq!(list_writes(&commands), [3, 6, 5]);
        let state = control.get_state().unwrap();
        assert_eq!(state.simrig_profile, SimrigProfile::Active);
    }

    /// The base would narrow the end stop by itself, and then not have what it was sent.
    #[test]
    fn a_copy_has_its_end_stop_inside_the_rotation() {
        let settings = |end_stop| format!("0a 18 9c 04 b0 01 {end_stop}");
        let mine = profile_line(4, "Mine", &settings("84 07"));
        let base = Base::new("narrow", &[VERSIONS, HEADER, &mine]);
        let mut control = Control::open(&base.usb, &base::SCHEMA).unwrap();
        let profiles = control.list_profiles().unwrap();
        control.copy_to_simrig_profile(&profiles[4]).unwrap();
        let own = profile_line(7, SIMRIG_PROFILE, &settings("9c 04"));
        for line in [&mine, &own] {
            assert!(base.has_line(line), "{line}: {}", base.text());
        }
    }

    /// The same for a profile of SimRig that another program changed.
    #[test]
    fn a_chosen_profile_has_its_end_stop_inside_the_rotation() {
        let settings = |end_stop| format!("0a 18 9c 04 b0 01 {end_stop}");
        let own = profile_line(5, SIMRIG_PROFILE, &settings("84 07"));
        let base = Base::new("narrow-own", &[VERSIONS, HEADER, &own, &last_line()]);
        let mut control = Control::open(&base.usb, &base::SCHEMA).unwrap();
        control.activate_simrig_profile().unwrap();
        let own = profile_line(5, SIMRIG_PROFILE, &settings("9c 04"));
        for line in ["header 08 07 10 05 18 64", &own] {
            assert!(base.has_line(line), "{line}: {}", base.text());
        }
    }

    /// A device can have 100 profiles, and the app waits for the start.
    #[test]
    fn the_profiles_are_searched_once() {
        let own = profile_line(1, SIMRIG_PROFILE, "0a");
        let base = Base::new("search", &[VERSIONS, HEADER, &own, &last_line()]);
        let (mut control, commands) = record(&base, 0);
        let state = control.get_state().unwrap();
        assert_eq!(state.simrig_profile, SimrigProfile::Inactive);
        commands.borrow_mut().clear();
        control.activate_simrig_profile().unwrap();
        // SimRig's, the last one, and SimRig's again after the change.
        let reads = commands.borrow();
        let reads = reads.iter().filter(|c| **c == Command::ReadProfile as u8);
        assert_eq!(reads.count(), 3);
        assert!(base.has_line("header 08 07 10 01 18 64"));
    }

    /// Another program renames or removes the profile between the look and the choice.
    #[test]
    fn a_profile_that_is_not_simrigs_any_more_is_not_chosen() {
        let own = profile_line(5, SIMRIG_PROFILE, "0a");
        for changed in ["Mine", "__SimRig__Gen2"] {
            let base = Base::new("renamed", &[VERSIONS, HEADER, &own, &last_line()]);
            let mut control = Control::open(&base.usb, &base::SCHEMA).unwrap();
            let state = control.get_state().unwrap();
            assert_eq!(state.simrig_profile, SimrigProfile::Inactive);
            let text = base.text().replace(&own, &profile_line(5, changed, "0a"));
            base.set_text(&text);
            control.activate_simrig_profile().unwrap();
            assert_eq!(base.text(), text);
        }
    }

    /// One more profile than the base got, as after a change that stopped.
    #[test]
    fn a_profile_that_was_never_written_is_not_used() {
        for header in ["header 08 08 10 04 18 64\n", "header 08 08 10 07 18 64\n"] {
            let base = Base::new("unwritten", &[VERSIONS, header, &last_line()]);
            let mut control = Control::open(&base.usb, &base::SCHEMA).unwrap();
            assert_eq!(control.get_state(), Err(ControlError::UnwrittenProfile));
            assert_eq!(control.list_profiles(), Err(ControlError::UnwrittenProfile));
        }
    }

    /// The commands that change something.
    fn list_writes(commands: &RefCell<Vec<u8>>) -> Vec<u8> {
        let commands = commands.borrow();
        let writes = commands.iter().filter(|c| [3, 5, 6].contains(*c));
        writes.copied().collect()
    }

    /// A fake base that keeps the commands it got, and can lose the unlocks.
    struct Recorder {
        fake: FakeDevice,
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
        (Control::new(Box::new(link), &base::SCHEMA), commands)
    }

    #[test]
    fn the_base_is_unlocked_after_an_error() {
        let base = Base::new("unlock", &[VERSIONS, &simrig_line()]);
        let (mut control, commands) = record(&base, 0);
        // Without a header nobody knows the active profile: no profile is asked for or written.
        let error = control.set(DAMPING, 11).unwrap_err();
        assert_eq!(error, ControlError::NoAnswer(Command::ReadHeader));
        assert_eq!(*commands.borrow(), [0x00, 0x02, 0x01]);
    }

    /// The base writes its memory when it gets the last profile, which must not change.
    #[test]
    fn a_save_ends_with_the_last_profile() {
        let base = ready("save", "");
        let (mut control, commands) = record(&base, 0);
        control.set(DAMPING, 11).unwrap();
        commands.borrow_mut().clear();
        let saved = control.save_active_profile().unwrap();
        assert_eq!(saved.get(DAMPING), Some(11));
        let expected = [0x00, 0x02, 0x04, 0x04, 0x05, 0x05, 0x01];
        assert_eq!(*commands.borrow(), expected);
        let changed = profile_line(4, SIMRIG_PROFILE, "0b");
        for line in [&last_line(), &format!("saved-{changed}"), "saves 1"] {
            assert!(base.has_line(line), "{line}: {}", base.text());
        }
    }

    #[test]
    fn the_active_profile_can_be_the_last_one() {
        let base = Base::new("only", &[VERSIONS, "header 08 05 10 04\n", &simrig_line()]);
        let (mut control, commands) = record(&base, 0);
        control.save_active_profile().unwrap();
        assert_eq!(*commands.borrow(), [0x00, 0x02, 0x04, 0x05, 0x01]);
        assert!(base.has_line(&format!("saved-{}", simrig_line())));
    }

    /// Without an answer to the active profile nobody knows if the base has it: the last one, which
    /// writes the memory, does not follow.
    #[test]
    fn a_save_stops_when_the_active_profile_is_not_answered() {
        let base = ready("deaf", "deaf\n");
        let (mut control, commands) = record(&base, 0);
        let error = control.save_active_profile().unwrap_err();
        assert_eq!(error, ControlError::NoAnswer(Command::SaveProfile));
        assert_eq!(*commands.borrow(), [0x00, 0x02, 0x04, 0x04, 0x05, 0x01]);
        assert!(!base.text().contains("saves"));
    }

    /// A fake base that gives the lock to another program after a command.
    struct Losing {
        fake: FakeDevice,
        commands: Rc<RefCell<Vec<u8>>>,
        after: Command,
    }

    impl Link for Losing {
        fn send(&mut self, report: &Report) -> io::Result<()> {
            self.commands.borrow_mut().push(report[1]);
            self.fake.send(report)?;
            if report[1] == self.after as u8 {
                self.fake.session = Some(1 << 31);
            }
            Ok(())
        }

        fn receive(&mut self) -> io::Result<Report> {
            self.fake.receive()
        }
    }

    fn lose_lock(base: &Base, after: Command) -> (Control, Rc<RefCell<Vec<u8>>>) {
        let commands = Rc::<RefCell<Vec<u8>>>::default();
        let link = Losing {
            fake: base.fake(),
            commands: Rc::clone(&commands),
            after,
        };
        (Control::new(Box::new(link), &base::SCHEMA), commands)
    }

    #[test]
    fn a_lost_lock_is_not_unlocked() {
        let base = ready("losing", "");
        let (mut control, commands) = lose_lock(&base, Command::Lock);
        assert_eq!(control.get_state().unwrap_err(), ControlError::Held);
        assert_eq!(*commands.borrow(), [0x00, 0x07]);
    }

    /// The other program has the base: SimRig sends it nothing more, not even to undo.
    #[test]
    fn an_activation_that_loses_the_lock_is_not_undone() {
        let mine = profile_line(4, "Mine", "0a");
        let own = profile_line(6, SIMRIG_PROFILE, "14");
        let base = Base::new("taken", &[VERSIONS, HEADER, &mine, &own]);
        let (mut control, commands) = lose_lock(&base, Command::WriteHeader);
        let error = control.activate_simrig_profile();
        assert_eq!(error, Err(ActivationError::Unfinished(ControlError::Held)));
        let commands = commands.borrow();
        assert_eq!(commands[commands.len() - 2..], [0x03, 0x02]);
    }

    #[test]
    fn a_lost_unlock_is_sent_again() {
        let base = ready("lost", "");
        let (mut control, commands) = record(&base, 1);
        control.get_state().unwrap();
        let expected = [0x00, 0x07, 0x02, 0x04, 0x01, 0x01];
        assert_eq!(*commands.borrow(), expected);
    }

    /// Every unlock was lost: the base is still held by this adapter, which can go on.
    #[test]
    fn the_adapter_can_use_a_base_it_could_not_unlock() {
        let base = ready("stuck", "");
        let (mut control, _) = record(&base, UNLOCK_ATTEMPTS);
        control.get_state().unwrap();
        control.get_state().unwrap();
    }

    /// A base that another program holds, from the start or right after SimRig's first unlock. The
    /// other program asks something each time before SimRig takes its answer.
    struct Shared {
        fake: FakeDevice,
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
        let base = ready("shared", "");
        for is_held in [false, true] {
            let unlocks_while_held = Rc::<Cell<usize>>::default();
            let link = Box::new(Shared {
                fake: base.fake(),
                is_held,
                unlocks_while_held: Rc::clone(&unlocks_while_held),
            });
            let outcome = Control::new(link, &base::SCHEMA).get_state().map(|_| ());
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
        let error = Control::new(link, &base::SCHEMA).get_state().unwrap_err();
        assert_eq!(error, ControlError::NoAnswer(Command::Lock));
        assert!(started_at.elapsed() < Duration::from_secs(3));
    }

    /// It is gone in the middle of the look: that says nothing about its firmware.
    #[test]
    fn a_base_unplugged_meanwhile_is_not_too_old() {
        let base = plug_hidraw("gone", &[]);
        fs::remove_file(
            base.usb
                .join("1-2:1.0/0003:0483:A355.0001/report_descriptor"),
        )
        .unwrap();
        let found = find_node(&base.usb, base::PRODUCT);
        assert_eq!(found, Err(ControlError::NoNode));
    }

    fn plug_hidraw(name: &str, descriptor: &[u8]) -> Base {
        let base = Base::new(name, &[]);
        fs::remove_file(base.usb.join(FAKE_DEVICE)).unwrap();
        let hid = base.usb.join("1-2:1.0/0003:0483:A355.0001");
        fs::create_dir_all(hid.join("hidraw/hidraw7")).unwrap();
        fs::write(hid.join("report_descriptor"), descriptor).unwrap();
        base
    }

    /// The command that colors the LEDs moves the motor of a base.
    #[test]
    fn a_base_gets_no_led_colors() {
        let base = plug_hidraw("leds", &[0x85, REPORT_ID]);
        assert!(find_node(&base.usb, base::PRODUCT).is_ok());
        let outcome = set_rim_leds(&base.usb, &LedFrame([[255; 3]; LED_COUNT]));
        assert_eq!(outcome, Err(ControlError::NoNode));
    }

    #[test]
    fn the_node_is_the_one_with_the_settings_report() {
        let base = plug_hidraw("node", &[0x05, 0x01, 0x85, 0x01, 0x85, 0x66]);
        assert_eq!(
            find_node(&base.usb, base::PRODUCT).unwrap(),
            Path::new("/dev/hidraw7")
        );
        let base = plug_hidraw("old", &[0x05, 0x01, 0x85, 0x01]);
        let error = find_node(&base.usb, base::PRODUCT).unwrap_err();
        assert!(matches!(error, ControlError::FirmwareTooOld), "{error:?}");
        // The pedals have the same report.
        let hids = base.usb.join("1-2:1.0");
        fs::rename(
            hids.join("0003:0483:A355.0001"),
            hids.join("0003:0483:A3BE.0002"),
        )
        .unwrap();
        let error = find_node(&base.usb, base::PRODUCT).unwrap_err();
        assert!(matches!(error, ControlError::NoNode), "{error:?}");
    }
}
