//! What the payloads of a device hold: Protocol Buffers messages. A profile stays as the device
//! sent it, and a change replaces one value in it, so the fields SimRig does not know are kept.

use std::ops::Range;

/// A setting of a profile, by its number in the schema of the device.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Field(u32);

impl Field {
    pub const fn new(number: u32) -> Self {
        Self(number)
    }
}

/// The profile that SimRig makes in the device and changes. Those the user made are only read.
pub const SIMRIG_PROFILE: &str = "__SimRig__Gen";

/// The longest name that VRS One gives a profile. A device does not take a longer one as it is.
pub const MAX_NAME_BYTES: usize = 15;
const _: () = assert!(SIMRIG_PROFILE.len() <= MAX_NAME_BYTES);

const PROFILE_HEADER: u32 = 1;
const PROFILE_NUMBER: u32 = 1;
const PROFILE_NAME: u32 = 2;

const PROFILE_COUNT: u32 = 1;
const ACTIVE_PROFILE: u32 = 2;
const MAX_PROFILE_COUNT: u32 = 3;

/// One field of a message.
struct Entry {
    number: u32,
    content: Content,
    /// Where all of it is in the message, with its number.
    whole: Range<usize>,
}

enum Content {
    /// A whole number, and where it is in the message.
    Number(u32, Range<usize>),
    /// A number with decimals, and where it is in the message.
    Decimal(f32, Range<usize>),
    Bytes(Range<usize>),
    /// A type of value that no setting has.
    Other,
}

/// The number at `at`, and where the next byte is.
fn parse_number(message: &[u8], mut at: usize) -> Option<(u64, usize)> {
    let mut number = 0;
    for shift in (0..64).step_by(7) {
        let byte = *message.get(at)?;
        at += 1;
        number |= u64::from(byte & 0x7f) << shift;
        if byte < 0x80 {
            return Some((number, at));
        }
    }
    None
}

fn number_bytes(mut number: u32) -> Vec<u8> {
    let mut bytes = Vec::new();
    while number >= 0x80 {
        bytes.push(number as u8 | 0x80);
        number >>= 7;
    }
    bytes.push(number as u8);
    bytes
}

/// The fields of a message, or `None` when it is not whole.
fn parse_entries(message: &[u8]) -> Option<Vec<Entry>> {
    let mut entries = Vec::new();
    let mut at = 0;
    while at < message.len() {
        let (key, start) = parse_number(message, at)?;
        let (content, end) = match key & 7 {
            0 => {
                let (number, end) = parse_number(message, start)?;
                // The settings are all small and positive.
                let content = u32::try_from(number).map(|n| Content::Number(n, start..end));
                (content.unwrap_or(Content::Other), end)
            }
            1 => (Content::Other, start.checked_add(8)?),
            2 => {
                let (length, start) = parse_number(message, start)?;
                let end = start.checked_add(usize::try_from(length).ok()?)?;
                (Content::Bytes(start..end), end)
            }
            5 => {
                let end = start.checked_add(4)?;
                let bytes = message.get(start..end)?.try_into().ok()?;
                (Content::Decimal(f32::from_le_bytes(bytes), start..end), end)
            }
            _ => return None,
        };
        if end > message.len() {
            return None;
        }
        entries.push(Entry {
            number: u32::try_from(key >> 3).ok()?,
            content,
            whole: at..end,
        });
        at = end;
    }
    Some(entries)
}

/// A whole number of a message. The last one counts, as Protocol Buffers says.
fn find_number(message: &[u8], number: u32) -> Option<(u32, Range<usize>)> {
    let entries = parse_entries(message)?;
    entries.into_iter().rev().find_map(|e| match e.content {
        Content::Number(value, at) if e.number == number => Some((value, at)),
        _ => None,
    })
}

/// A number that Protocol Buffers leaves out when it is 0. `None` when it is there and is not a
/// number SimRig can read: it must not pass for 0.
fn parse_number_or_zero(message: &[u8], number: u32) -> Option<u32> {
    let entries = parse_entries(message)?;
    match entries.into_iter().rfind(|e| e.number == number) {
        None => Some(0),
        Some(Entry {
            content: Content::Number(value, _),
            ..
        }) => Some(value),
        Some(_) => None,
    }
}

fn find_bytes(message: &[u8], number: u32) -> Option<Range<usize>> {
    let entries = parse_entries(message)?;
    entries.into_iter().rev().find_map(|e| match e.content {
        Content::Bytes(at) if e.number == number => Some(at),
        _ => None,
    })
}

/// The same message with another content for a field, in the place that the number of the field
/// gives it. `field` is the whole field, or empty to leave it out.
fn replace_field(message: &[u8], number: u32, field: &[u8]) -> Option<Vec<u8>> {
    let entries = parse_entries(message)?;
    let kept = |is_kept: fn(u32, u32) -> bool| {
        let kept = entries.iter().filter(move |e| is_kept(e.number, number));
        kept.flat_map(|e| &message[e.whole.clone()]).copied()
    };
    let before = kept(|n, number| n < number);
    let after = kept(|n, number| n > number);
    Some(before.chain(field.iter().copied()).chain(after).collect())
}

/// A whole number as a field. Protocol Buffers leaves out a 0.
fn number_field(number: u32, value: u32) -> Vec<u8> {
    match value {
        0 => Vec::new(),
        value => [number_bytes(number << 3), number_bytes(value)].concat(),
    }
}

pub(crate) fn bytes_field(number: u32, bytes: &[u8]) -> Vec<u8> {
    let length = number_bytes(bytes.len() as u32);
    [&number_bytes(number << 3 | 2), &length, bytes].concat()
}

/// The number of a profile, from 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ProfileNumber(u32);

impl ProfileNumber {
    /// From the header of a profile, or a payload that asks for one.
    pub fn parse(message: &[u8]) -> Option<Self> {
        parse_number_or_zero(message, PROFILE_NUMBER).map(Self)
    }

    /// The payload that asks for this profile.
    pub fn to_payload(self) -> Vec<u8> {
        number_field(PROFILE_NUMBER, self.0)
    }
}

impl std::fmt::Display for ProfileNumber {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// Which profiles a device has and which one it uses, as the device sent it in the answer to
/// [`ReadHeader`](crate::protocol::Command::ReadHeader).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Header {
    message: Vec<u8>,
    /// Never 0.
    count: u32,
    active: ProfileNumber,
}

impl Header {
    /// `None` when the header does not say which profile is active, among the ones it counts.
    pub fn parse(message: Vec<u8>) -> Option<Self> {
        let (count, _) = find_number(&message, PROFILE_COUNT)?;
        let active = parse_number_or_zero(&message, ACTIVE_PROFILE)?;
        (active < count).then_some(Self {
            message,
            count,
            active: ProfileNumber(active),
        })
    }

    pub fn message(&self) -> &[u8] {
        &self.message
    }

    pub fn active(&self) -> ProfileNumber {
        self.active
    }

    pub fn last(&self) -> ProfileNumber {
        ProfileNumber(self.count - 1)
    }

    pub fn numbers(&self) -> impl DoubleEndedIterator<Item = ProfileNumber> + use<> {
        (0..self.count).map(ProfileNumber)
    }

    /// The same number of profiles, and the same one active.
    pub fn is_same_choice(&self, other: &Self) -> bool {
        (self.count, self.active) == (other.count, other.active)
    }

    /// The same profiles with another one active, or `None` when the device does not have it.
    pub fn with_active(&self, number: ProfileNumber) -> Option<Self> {
        let field = number_field(ACTIVE_PROFILE, number.0);
        Self::parse(replace_field(&self.message, ACTIVE_PROFILE, &field)?)
    }

    /// One more profile, active, or `None` when the device is full.
    pub fn with_new_profile(&self) -> Option<Self> {
        let max = parse_number_or_zero(&self.message, MAX_PROFILE_COUNT)?;
        if self.count >= max {
            return None;
        }
        let field = number_field(PROFILE_COUNT, self.count + 1);
        let header = Self::parse(replace_field(&self.message, PROFILE_COUNT, &field)?)?;
        header.with_active(header.last())
    }
}

/// A settings profile, as the device sent it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    message: Vec<u8>,
    number: ProfileNumber,
}

impl Profile {
    /// `None` when the message is not whole or is not a profile.
    pub fn parse(message: Vec<u8>) -> Option<Self> {
        let header = find_bytes(&message, PROFILE_HEADER)?;
        let number = ProfileNumber::parse(&message[header])?;
        Some(Self { message, number })
    }

    pub fn message(&self) -> &[u8] {
        &self.message
    }

    fn header(&self) -> &[u8] {
        find_bytes(&self.message, PROFILE_HEADER)
            .map(|at| &self.message[at])
            .unwrap_or_default()
    }

    pub fn number(&self) -> ProfileNumber {
        self.number
    }

    pub fn name(&self) -> String {
        let header = self.header();
        find_bytes(header, PROFILE_NAME)
            .map(|at| String::from_utf8_lossy(&header[at]).into_owned())
            .unwrap_or_default()
    }

    pub fn is_simrig_profile(&self) -> bool {
        self.name() == SIMRIG_PROFILE
    }

    /// The same settings as the profile of SimRig, with this number.
    pub fn to_simrig_profile(&self, number: ProfileNumber) -> Option<Self> {
        self.with_header(number, SIMRIG_PROFILE.as_bytes())
    }

    /// The same settings with another number and name.
    pub(crate) fn with_header(&self, number: ProfileNumber, name: &[u8]) -> Option<Self> {
        let field = number_field(PROFILE_NUMBER, number.0);
        let header = replace_field(self.header(), PROFILE_NUMBER, &field)?;
        let header = replace_field(&header, PROFILE_NAME, &bytes_field(PROFILE_NAME, name))?;
        let header = bytes_field(PROFILE_HEADER, &header);
        Self::parse(replace_field(&self.message, PROFILE_HEADER, &header)?)
    }

    fn find_setting(&self, field: Field) -> Option<Content> {
        let entries = parse_entries(&self.message)?.into_iter().rev();
        let mut contents = entries.filter(|e| e.number == field.0).map(|e| e.content);
        contents.find(|c| matches!(c, Content::Number(..) | Content::Decimal(..)))
    }

    /// The value of a setting, rounded to a whole number, or `None` when the firmware does not have
    /// it.
    pub fn get(&self, field: Field) -> Option<u32> {
        match self.find_setting(field)? {
            Content::Number(value, _) => Some(value),
            Content::Decimal(value, _) => Some(value.round() as u32),
            _ => None,
        }
    }

    /// The same profile with one setting changed, or `None` when the firmware does not have it.
    pub fn with(&self, field: Field, value: u32) -> Option<Self> {
        let (at, bytes) = match self.find_setting(field)? {
            Content::Number(_, at) => (at, number_bytes(value)),
            Content::Decimal(_, at) => (at, (value as f32).to_le_bytes().to_vec()),
            _ => return None,
        };
        let mut message = self.message.clone();
        message.splice(at, bytes);
        Some(Self {
            message,
            number: self.number,
        })
    }
}

/// The versions of the device, from the answer to
/// [`ReadVersions`](crate::protocol::Command::ReadVersions).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Versions {
    pub hardware: Version,
    pub firmware: Version,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    pub major: u32,
    pub minor: u32,
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}

impl Versions {
    pub fn parse(message: &[u8]) -> Option<Self> {
        let version = |number| {
            let part = &message[find_bytes(message, number)?];
            parse_entries(part)?;
            let read = |n| find_number(part, n).map_or(0, |(value, _)| value);
            Some(Version {
                major: read(1),
                minor: read(2),
            })
        };
        Some(Self {
            hardware: version(1)?,
            firmware: version(2)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROTATION: Field = Field::new(3);
    const SMOOTHING: Field = Field::new(7);
    const DAMPING: Field = Field::new(8);

    /// Profile 4, "Test": 900° (two bytes), an unknown text, damping 10, torque limit 12, an
    /// unknown number of type float.
    const MESSAGE: &[u8] = &[
        0x0a, 8, 0x08, 4, 0x12, 4, b'T', b'e', b's', b't', // the header
        0x18, 0x84, 0x07, // rotationDegrees
        0xaa, 0x06, 2, b'h', b'i', // field 101
        0x40, 10, // damping
        0xc0, 0x01, 12, // torqueUpperBound
        0xb5, 0x06, 0, 0, 0x80, 0x3f, // field 102
    ];

    fn profile() -> Profile {
        Profile::parse(MESSAGE.to_vec()).unwrap()
    }

    #[test]
    fn a_profile_is_read() {
        let p = profile();
        assert_eq!(p.number(), ProfileNumber(4));
        assert_eq!(p.name(), "Test");
        assert_eq!(p.get(ROTATION), Some(900));
        assert_eq!(p.get(DAMPING), Some(10));
        assert_eq!(p.get(SMOOTHING), None);
    }

    #[test]
    fn a_change_keeps_everything_else() {
        let p = profile().with(DAMPING, 11).unwrap();
        let mut expected = MESSAGE.to_vec();
        expected[19] = 11;
        assert_eq!(p.message(), expected);
        // A value with another length: 900 is two bytes, 100 is one.
        let p = profile().with(ROTATION, 100).unwrap();
        assert_eq!(p.message().len(), MESSAGE.len() - 1);
        assert_eq!(p.get(ROTATION), Some(100));
        assert_eq!(p.get(DAMPING), Some(10));
        assert_eq!(p.with(ROTATION, 900).unwrap().message(), MESSAGE);
    }

    /// The last setting of the message is 1.0.
    #[test]
    fn a_setting_with_decimals() {
        const DECIMAL: Field = Field::new(102);
        let p = profile();
        assert_eq!(p.get(DECIMAL), Some(1));
        let p = p.with(DECIMAL, 33).unwrap();
        assert_eq!(p.get(DECIMAL), Some(33));
        assert_eq!(p.message().len(), MESSAGE.len());
        assert!(p.message().ends_with(&33f32.to_le_bytes()));
        assert_eq!(p.get(DAMPING), Some(10));

        // It is shown rounded, and a change leaves no decimals.
        let message = [&MESSAGE[..MESSAGE.len() - 4], &33.6f32.to_le_bytes()].concat();
        let p = Profile::parse(message).unwrap();
        assert_eq!(p.get(DECIMAL), Some(34));
        let p = p.with(DECIMAL, 34).unwrap();
        assert!(p.message().ends_with(&34f32.to_le_bytes()));
    }

    /// Protocol Buffers says that the last one counts.
    #[test]
    fn a_setting_that_is_there_twice() {
        let message = [MESSAGE, &[0x40, 20]].concat();
        let p = Profile::parse(message).unwrap();
        assert_eq!(p.get(DAMPING), Some(20));
        let expected = [MESSAGE, &[0x40, 21]].concat();
        assert_eq!(p.with(DAMPING, 21).unwrap().message(), expected);
    }

    #[test]
    fn a_setting_the_firmware_does_not_have_is_not_added() {
        assert_eq!(profile().with(SMOOTHING, 1), None);
    }

    #[test]
    fn a_message_that_is_not_whole_is_not_a_profile() {
        for length in [0, 1, 5, MESSAGE.len() - 1] {
            assert_eq!(Profile::parse(MESSAGE[..length].to_vec()), None, "{length}");
        }
        // A length longer than the message.
        assert_eq!(Profile::parse(vec![0x0a, 0xff, 0xff, 0x7f, 1]), None);
    }

    /// The header of a real base: 7 profiles, number 4 active, 100 at most.
    const HEADER: &[u8] = &[0x08, 7, 0x10, 4, 0x18, 100, 0x28, 3];

    fn header(message: &[u8]) -> Header {
        Header::parse(message.to_vec()).unwrap()
    }

    #[test]
    fn the_active_profile() {
        let seven = header(HEADER);
        assert_eq!(seven.last(), ProfileNumber(6));
        assert_eq!(seven.active().to_payload(), [0x08, 4]);
        assert_eq!(seven.numbers().count(), 7);
        // Profile 0 is active: its number is left out, in the request too.
        assert!(header(&[0x08, 7]).active().to_payload().is_empty());
        for (message, why) in [
            (&[][..], "empty"),
            (&[0x08], "not whole"),
            (&[0x10, 4], "without a count"),
            (&[0x08, 4, 0x10, 4], "past the last profile"),
            (&[0x08, 7, 0x12, 1, 4], "the active one is not a number"),
        ] {
            assert_eq!(Header::parse(message.to_vec()), None, "{why}");
        }
    }

    #[test]
    fn another_active_profile_keeps_the_rest_of_the_header() {
        let six = header(HEADER).with_active(ProfileNumber(6)).unwrap();
        assert_eq!(six.message(), [0x08, 7, 0x10, 6, 0x18, 100, 0x28, 3]);
        let zero = six.with_active(ProfileNumber(0)).unwrap();
        assert_eq!(zero.message(), [0x08, 7, 0x18, 100, 0x28, 3]);
        let four = zero.with_active(ProfileNumber(4)).unwrap();
        assert_eq!(four.message(), HEADER);
        assert_eq!(four.with_active(ProfileNumber(7)), None);
    }

    #[test]
    fn a_new_profile_is_the_last_and_active() {
        let eight = header(HEADER).with_new_profile().unwrap();
        assert_eq!(eight.message(), [0x08, 8, 0x10, 7, 0x18, 100, 0x28, 3]);
        assert!(!eight.is_same_choice(&header(HEADER)));
        assert_eq!(header(&[0x08, 7, 0x18, 7]).with_new_profile(), None);
        assert_eq!(header(&[0x08, 7]).with_new_profile(), None);
    }

    #[test]
    fn a_copy_has_the_settings_and_another_name() {
        let copy = profile().to_simrig_profile(ProfileNumber(7)).unwrap();
        assert_eq!(copy.number(), ProfileNumber(7));
        assert_eq!(copy.name(), SIMRIG_PROFILE);
        assert!(copy.is_simrig_profile() && !profile().is_simrig_profile());
        let longer = format!("{SIMRIG_PROFILE}er");
        let longer = copy.with_header(copy.number(), longer.as_bytes()).unwrap();
        assert!(!longer.is_simrig_profile());
        let settings = &MESSAGE[10..];
        assert!(copy.message().ends_with(settings));
        assert_eq!(
            copy.message().len(),
            6 + SIMRIG_PROFILE.len() + settings.len()
        );

        // The number 0 is left out, and what the header has more is kept.
        let message = [&[0x0a, 7, 0x08, 4, 0x12, 1, b'T', 0x18, 9], settings].concat();
        let first = Profile::parse(message).unwrap();
        let first = first.to_simrig_profile(ProfileNumber(0)).unwrap();
        assert_eq!(first.number(), ProfileNumber(0));
        assert_eq!(first.message()[..3], [0x0a, 17, 0x12]);
        assert!(first.message()[..19].ends_with(&[b'n', 0x18, 9]));
        assert!(first.message().ends_with(settings));
    }

    #[test]
    fn versions() {
        let v = Versions::parse(&[0x0a, 2, 0x08, 4, 0x12, 4, 0x08, 1, 0x10, 27]).unwrap();
        assert_eq!(v.hardware.to_string(), "4.0");
        assert_eq!(v.firmware.to_string(), "1.27");
        assert_eq!(Versions::parse(&[0x0a, 2, 0x08, 4]), None);
    }
}
