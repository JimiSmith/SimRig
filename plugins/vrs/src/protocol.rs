//! The messages of the settings protocol of VRS devices (`docs/protocols/vrs.md`): a request and
//! its answer are each one HID feature report.

use crate::profile::bytes_field;

pub const REPORT_ID: u8 = 0x66;
pub const REPORT_SIZE: usize = 512;
/// The session in the answer to an unlock: no program holds the device.
pub const NO_SESSION: u32 = u32::MAX;

const HEAD_SIZE: usize = 32;
const CHECKSUM_AT: usize = REPORT_SIZE - 4;
/// The most a report carries. A profile is much shorter, so SimRig never splits a payload.
pub const MAX_PAYLOAD_BYTES: usize = CHECKSUM_AT - HEAD_SIZE;

pub type Report = [u8; REPORT_SIZE];

/// The commands SimRig sends. The base has others that move the motor, erase its settings, start a
/// firmware update or change its torque limit. They are not here, so that no code can send them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Command {
    Lock = 0x00,
    Unlock = 0x01,
    ReadHeader = 0x02,
    /// Sets how many profiles there are and which one is active.
    WriteHeader = 0x03,
    ReadProfile = 0x04,
    /// Keeps a profile. The device writes its memory when it gets the last one.
    SaveProfile = 0x05,
    /// Uses a profile until the device loses power.
    ApplyProfile = 0x06,
    ReadVersions = 0x07,
}

/// The commands that only a rim gets: the same number moves the motor of a base.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum RimCommand {
    /// Colors the LEDs until the rim loses power. The rim does not answer it.
    SetLeds = 0x0f,
}

/// Red, green and blue.
pub type Rgb = [u8; 3];

pub const LED_COUNT: usize = 60;

/// The colors of all the LEDs of an R295: 10 for the push buttons, 10 in the rev bar, 4 at the
/// sides, and 12 for each rotary, from the left one to the right one and the center one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LedFrame(pub [Rgb; LED_COUNT]);

impl LedFrame {
    /// The field `set_leds_all` of the schema. The LEDs take green first.
    pub fn to_payload(&self) -> Vec<u8> {
        const SET_LEDS_ALL: u32 = 1;
        let leds = self
            .0
            .iter()
            .flat_map(|[red, green, blue]| [*green, *red, *blue]);
        bytes_field(SET_LEDS_ALL, &leds.collect::<Vec<u8>>())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    /// The byte of a [`Command`], or of a command SimRig does not know in the message of a device.
    pub command: u8,
    /// The program that holds the device.
    pub session: u32,
    pub operation: u32,
    pub sequence: u32,
    pub payload: Vec<u8>,
}

impl Message {
    /// `None` when the payload does not fit in one report.
    pub fn to_report(&self) -> Option<Report> {
        if self.payload.len() > MAX_PAYLOAD_BYTES {
            return None;
        }
        let mut report = [0; REPORT_SIZE];
        report[0] = REPORT_ID;
        report[1] = self.command;
        report[2..6].copy_from_slice(&self.session.to_le_bytes());
        report[6..8].copy_from_slice(&(self.payload.len() as u16).to_le_bytes());
        report[10..14].copy_from_slice(&self.operation.to_le_bytes());
        report[14..18].copy_from_slice(&self.sequence.to_le_bytes());
        report[18] = 1; // The report ends with a checksum.
        report[HEAD_SIZE..][..self.payload.len()].copy_from_slice(&self.payload);
        let checksum = crc32(&report[..CHECKSUM_AT]);
        report[CHECKSUM_AT..].copy_from_slice(&checksum.to_le_bytes());
        Some(report)
    }

    /// `None` when the report is not a whole, valid message.
    pub fn from_report(report: &Report) -> Option<Self> {
        let number = |at: usize| u32::from_le_bytes([0, 1, 2, 3].map(|i| report[at + i]));
        if report[0] != REPORT_ID || number(CHECKSUM_AT) != crc32(&report[..CHECKSUM_AT]) {
            return None;
        }
        let length = usize::from(u16::from_le_bytes([report[6], report[7]]));
        Some(Self {
            command: report[1],
            session: number(2),
            operation: number(10),
            sequence: number(14),
            payload: report[HEAD_SIZE..CHECKSUM_AT].get(..length)?.to_vec(),
        })
    }
}

/// The CRC-32 of zlib.
fn crc32(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(u32::MAX, |crc, byte| {
        (0..8).fold(crc ^ u32::from(*byte), |crc, _| {
            (crc >> 1) ^ (0xedb8_8320 & (crc & 1).wrapping_neg())
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_profile_four() -> Message {
        Message {
            command: Command::ReadProfile as u8,
            session: 0x1234_5678,
            operation: 0x0a0b_0c0d,
            sequence: 3,
            payload: vec![0x08, 0x04],
        }
    }

    /// The same message as `scripts/vrs-settings-probe.py` makes, which a real base answers.
    #[test]
    fn a_request_is_what_a_real_base_takes() {
        let report = read_profile_four().to_report().unwrap();
        let mut head = vec![0x66, 0x04, 0x78, 0x56, 0x34, 0x12, 0x02, 0, 0, 0];
        head.extend([0x0d, 0x0c, 0x0b, 0x0a, 3, 0, 0, 0, 1]);
        head.resize(HEAD_SIZE, 0);
        assert_eq!(report[..HEAD_SIZE], head);
        assert_eq!(report[HEAD_SIZE..][..4], [0x08, 0x04, 0, 0]);
        assert_eq!(report[CHECKSUM_AT..], [0xad, 0x23, 0xc3, 0x81]);
        assert_eq!(Message::from_report(&report), Some(read_profile_four()));
    }

    #[test]
    fn a_damaged_report_is_not_a_message() {
        let mut report = read_profile_four().to_report().unwrap();
        report[HEAD_SIZE] ^= 1;
        assert_eq!(Message::from_report(&report), None);
        assert_eq!(Message::from_report(&[0; REPORT_SIZE]), None);
    }

    #[test]
    fn a_payload_that_does_not_fit_is_refused() {
        let mut message = read_profile_four();
        message.payload = vec![0; MAX_PAYLOAD_BYTES];
        assert!(message.to_report().is_some());
        message.payload.push(0);
        assert!(message.to_report().is_none());
    }

    #[test]
    fn checksum_of_the_standard_test_text() {
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
    }
}
