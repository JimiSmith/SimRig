//! What the payloads of the base hold: Protocol Buffers messages. A profile stays as the base sent
//! it, and a change replaces one value in it, so the fields SimRig does not know are kept.

use std::ops::Range;

/// The settings of a profile that SimRig changes, by their number in the schema of the base.
/// `torqueUpperBound` (24) is not here: it is the limit of the motor, and SimRig never sets it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Field {
    RotationDegrees = 3,
    FfbForce = 6,
    Smoothing = 7,
    Damping = 8,
    Friction = 9,
    Inertia = 10,
    Spring = 11,
    DampingOverride = 12,
    FrictionOverride = 13,
    InertiaOverride = 14,
    SpringOverride = 15,
    StaticForceReduction = 17,
    NonLinearity = 18,
    SlewRate = 19,
    EndStopMaxForce = 20,
    EndStopStiffness = 21,
    SoftEndStopDegrees = 22,
    IsSoftEndStopEnabled = 23,
    FilterMode = 30,
    MotorSlewRate = 31,
    SoftwareSlewRate = 32,
    PredictionLevel = 33,
    PredictionPeakDamp = 34,
    StepBandStartFreq = 35,
    StepBandDamping = 36,
    LowPassCutoffFreq = 37,
}

const PROFILE_HEADER: u32 = 1;
const TORQUE_UPPER_BOUND: u32 = 24;

/// One field of a message.
struct Entry {
    number: u32,
    content: Content,
}

enum Content {
    /// A whole number, and where it is in the message.
    Number(u32, Range<usize>),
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
            5 => (Content::Other, start.checked_add(4)?),
            _ => return None,
        };
        if end > message.len() {
            return None;
        }
        entries.push(Entry {
            number: u32::try_from(key >> 3).ok()?,
            content,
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

/// The number of a profile, from 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProfileNumber(u32);

impl ProfileNumber {
    /// The payload that asks for this profile.
    pub fn to_payload(self) -> Vec<u8> {
        match self.0 {
            0 => Vec::new(),
            n => [vec![1 << 3], number_bytes(n)].concat(),
        }
    }
}

/// The profiles of a base, from the answer to
/// [`ReadHeader`](crate::protocol::Command::ReadHeader).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProfileNumbers {
    pub active: ProfileNumber,
    pub last: ProfileNumber,
}

impl ProfileNumbers {
    /// `None` when the header does not say which profile is active, among the ones it counts.
    pub fn parse(header: &[u8]) -> Option<Self> {
        let (count, _) = find_number(header, 1)?;
        let active = parse_number_or_zero(header, 2)?;
        (active < count).then(|| Self {
            active: ProfileNumber(active),
            last: ProfileNumber(count - 1),
        })
    }
}

/// A settings profile, as the base sent it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    message: Vec<u8>,
    number: ProfileNumber,
}

impl Profile {
    /// `None` when the message is not whole or is not a profile.
    pub fn parse(message: Vec<u8>) -> Option<Self> {
        let header = find_bytes(&message, PROFILE_HEADER)?;
        let number = ProfileNumber(parse_number_or_zero(&message[header], 1)?);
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
        find_bytes(header, 2)
            .map(|at| String::from_utf8_lossy(&header[at]).into_owned())
            .unwrap_or_default()
    }

    /// The value of a setting, or `None` when the firmware does not have it.
    pub fn get(&self, field: Field) -> Option<u32> {
        find_number(&self.message, field as u32).map(|(value, _)| value)
    }

    /// The current limit of the motor, in newton metres.
    pub fn torque_limit_nm(&self) -> Option<u32> {
        find_number(&self.message, TORQUE_UPPER_BOUND).map(|(value, _)| value)
    }

    /// The same profile with one setting changed, or `None` when the firmware does not have it.
    pub fn with(&self, field: Field, value: u32) -> Option<Self> {
        let (_, at) = find_number(&self.message, field as u32)?;
        let mut message = self.message.clone();
        message.splice(at, number_bytes(value));
        Some(Self {
            message,
            number: self.number,
        })
    }
}

/// The versions of the base, from the answer to
/// [`ReadVersions`](crate::protocol::Command::ReadVersions).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Versions {
    pub hardware: Version,
    pub firmware: Version,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
        assert_eq!(p.get(Field::RotationDegrees), Some(900));
        assert_eq!(p.get(Field::Damping), Some(10));
        assert_eq!(p.get(Field::Smoothing), None);
        assert_eq!(p.torque_limit_nm(), Some(12));
    }

    #[test]
    fn a_change_keeps_everything_else() {
        let p = profile().with(Field::Damping, 11).unwrap();
        let mut expected = MESSAGE.to_vec();
        expected[19] = 11;
        assert_eq!(p.message(), expected);
        // A value with another length: 900 is two bytes, 100 is one.
        let p = profile().with(Field::RotationDegrees, 100).unwrap();
        assert_eq!(p.message().len(), MESSAGE.len() - 1);
        assert_eq!(p.get(Field::RotationDegrees), Some(100));
        assert_eq!(p.get(Field::Damping), Some(10));
        assert_eq!(
            p.with(Field::RotationDegrees, 900).unwrap().message(),
            MESSAGE
        );
    }

    #[test]
    fn a_setting_the_firmware_does_not_have_is_not_added() {
        assert_eq!(profile().with(Field::Smoothing, 1), None);
    }

    #[test]
    fn a_message_that_is_not_whole_is_not_a_profile() {
        for length in [0, 1, 5, MESSAGE.len() - 1] {
            assert_eq!(Profile::parse(MESSAGE[..length].to_vec()), None, "{length}");
        }
        // A length longer than the message.
        assert_eq!(Profile::parse(vec![0x0a, 0xff, 0xff, 0x7f, 1]), None);
    }

    #[test]
    fn the_active_profile() {
        // The header of a real base: 7 profiles, number 4 active.
        let header = [0x08, 7, 0x10, 4, 0x18, 100, 0x28, 3];
        let ProfileNumbers { active, last } = ProfileNumbers::parse(&header).unwrap();
        assert_eq!(last, ProfileNumber(6));
        let number = active;
        assert_eq!(number.to_payload(), [0x08, 4]);
        // Profile 0 is active: its number is left out, in the request too.
        let number = ProfileNumbers::parse(&[0x08, 7]).unwrap().active;
        assert!(number.to_payload().is_empty());
        for (header, why) in [
            (&[][..], "empty"),
            (&[0x08], "not whole"),
            (&[0x10, 4], "without a count"),
            (&[0x08, 4, 0x10, 4], "past the last profile"),
            (&[0x08, 7, 0x12, 1, 4], "the active one is not a number"),
        ] {
            assert_eq!(ProfileNumbers::parse(header), None, "{why}");
        }
    }

    #[test]
    fn versions() {
        let v = Versions::parse(&[0x0a, 2, 0x08, 4, 0x12, 4, 0x08, 1, 0x10, 27]).unwrap();
        assert_eq!(v.hardware.to_string(), "4.0");
        assert_eq!(v.firmware.to_string(), "1.27");
        assert_eq!(Versions::parse(&[0x0a, 2, 0x08, 4]), None);
    }
}
