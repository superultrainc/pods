//! The proximity advert the pods broadcast while no link is up: a header in the clear, then one block sealed under the payload key; the case sends the same type as one fixed header and a sealed block.

use crate::addr::BdAddr;
use crate::battery::{Charge, decrypted_charge};
use crate::ear::EarReport;
use crate::error::{ParseError, Parser};
use crate::keys::Key;
use aes::Aes128;
use aes::cipher::{BlockCipherDecrypt, BlockCipherEncrypt, KeyInit};
use zeroize::Zeroizing;

/// Apple's Bluetooth SIG company identifier, carried first in manufacturer-specific data.
pub const APPLE_COMPANY_ID: u16 = 0x004c;
/// The advertising data type for manufacturer-specific data.
pub const MANUFACTURER_DATA: u8 = 0xff;

/// The C++ `proximityPairingBytes`: a longer advert is read by its first `ADVERT_LEN` bytes, a shorter one is refused.
pub const ADVERT_LEN: usize = 27;
/// One AES block: the sealed end of the `ADVERT_LEN` bytes, and what `resolves` encrypts.
pub const SEALED_LEN: usize = 16;
/// The case's own advert: `CASE_HEADER` then one block of the same `SEALED_LEN`.
const CASE_ADVERT_LEN: usize = CASE_HEADER_LEN + SEALED_LEN;
/// The case advert's bytes ahead of its block: type, length and `06`.
pub const CASE_HEADER: [u8; CASE_HEADER_LEN] = [PROXIMITY_TYPE, 0x11, 0x06];
const CASE_HEADER_LEN: usize = 3;
/// `data[0]`, Apple's proximity pairing type.
pub const PROXIMITY_TYPE: u8 = 0x07;
/// `data[2]` of an advert in pairing mode, which the C++ skips as laid out differently.
const PAIRING_MODE: u8 = 0x00;
const STATUS_PRIMARY_LEFT: u8 = 0x20;
const STATUS_THIS_POD_IN_CASE: u8 = 0x40;
/// One docked bud may clear its own flag while both buds are in the case.
const STATUS_BOTH_IN_CASE: u8 = 0x04;
/// The primary bud's in ear bit when the pod sending is in the case, else the secondary's.
const STATUS_EAR_HIGH: u8 = 0x08;
const STATUS_EAR_LOW: u8 = 0x02;
/// `data[7]`: the case's tenths of charge in the low nibble, its charging flag in the high one.
const CASE_TENTHS: u8 = 0x0f;
const CASE_CHARGING: u8 = 0x40;
const PERCENT_PER_TENTH: u8 = 10;
const FULL: u8 = 100;
/// `data[8]`: the lid, read when the sender is docked or both buds are docked.
const LID_CLOSED: u8 = 0x08;
/// The two top bits of a resolvable private address, read first; theirs are `01`.
const ADDRESS_KIND: u8 = 0b1100_0000;
const RESOLVABLE: u8 = 0b0100_0000;

/// The fields the C++ `bleDeviceFound` reads from an advert.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Advert {
    /// The number `Modalias` prints for the product, which `model::product` takes.
    pub product: u16,
    pub primary_left: bool,
    pub this_pod_in_case: bool,
    pub ear: EarReport,
    pub case: Option<Charge>,
    pub lid: Lid,
    pub connection: ConnectionState,
    pub sealed: [u8; SEALED_LEN],
}

/// One proximity advert after Apple's company identifier, as BlueZ reported it: the pods' or the case's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdvertData {
    Pods([u8; ADVERT_LEN]),
    /// The one block the case seals; the rest of its advert is the fixed `07 11 06`.
    Case([u8; SEALED_LEN]),
}

/// What the case's opened block holds: its lid, its own charge, and the charge of each bud docked in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaseBlock {
    pub lid: Lid,
    pub case: Charge,
    pub left: Option<Charge>,
    pub right: Option<Charge>,
}

/// Numbered as the C++ `BleInfo::LidState`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lid {
    Open,
    Closed,
    Unknown,
}

/// The advertising pods' connection state, including connections to other hosts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionState {
    Disconnected,
    Idle,
    Music,
    Call,
    Ringing,
    HangingUp,
    Unknown(u8),
}

/// Sample input: `07 19 01 27 20 21 88 8F 11 00 04` then 16 sealed bytes, with `04` meaning connected and idle.
pub fn parse(data: &[u8]) -> Result<Advert, ParseError> {
    let Some((advert, _)) = data.split_first_chunk::<ADVERT_LEN>() else {
        return Err(ParseError::TooShort {
            parser: Parser::Proximity,
            need: ADVERT_LEN,
            got: data.len(),
        });
    };
    let [
        kind,
        _length,
        paired,
        product_low,
        product_high,
        status,
        _pods,
        case,
        lid,
        _color,
        connection,
        sealed @ ..,
    ] = *advert;
    let refused = |field, value| ParseError::UnknownValue {
        parser: Parser::Proximity,
        field,
        value,
    };
    if kind != PROXIMITY_TYPE {
        return Err(refused("type", kind));
    }
    if paired == PAIRING_MODE {
        return Err(refused("pairing state", paired));
    }
    let this_pod_in_case = status & STATUS_THIS_POD_IN_CASE != 0;
    let (primary_bit, secondary_bit) = if this_pod_in_case {
        (STATUS_EAR_HIGH, STATUS_EAR_LOW)
    } else {
        (STATUS_EAR_LOW, STATUS_EAR_HIGH)
    };
    let lid_current = this_pod_in_case || status & STATUS_BOTH_IN_CASE != 0;
    let lid = match (lid_current, lid & LID_CLOSED != 0) {
        (false, _) => Lid::Unknown,
        (true, false) => Lid::Open,
        (true, true) => Lid::Closed,
    };
    let connection = match connection {
        0x00 => ConnectionState::Disconnected,
        0x04 => ConnectionState::Idle,
        0x05 => ConnectionState::Music,
        0x06 => ConnectionState::Call,
        0x07 => ConnectionState::Ringing,
        0x09 => ConnectionState::HangingUp,
        other => ConnectionState::Unknown(other),
    };
    Ok(Advert {
        product: u16::from_le_bytes([product_low, product_high]),
        primary_left: status & STATUS_PRIMARY_LEFT != 0,
        this_pod_in_case,
        ear: EarReport::from_in_ear(status & primary_bit != 0, status & secondary_bit != 0),
        case: case_charge(case),
        lid,
        connection,
        sealed,
    })
}

/// Sample input: `07 11 06` then 16 sealed bytes, the case's whole advert; any other length or header is refused.
pub fn case_sealed(data: &[u8]) -> Result<[u8; SEALED_LEN], ParseError> {
    let Some((header, rest)) = data.split_first_chunk::<CASE_HEADER_LEN>() else {
        return Err(ParseError::TooShort {
            parser: Parser::Proximity,
            need: CASE_ADVERT_LEN,
            got: data.len(),
        });
    };
    let [kind, ..] = *header;
    if *header != CASE_HEADER {
        return Err(ParseError::UnknownValue {
            parser: Parser::Proximity,
            field: "case advert header",
            value: kind,
        });
    }
    let Ok(sealed) = <&[u8; SEALED_LEN]>::try_from(rest) else {
        return Err(ParseError::WrongLength {
            parser: Parser::Proximity,
            expected: CASE_ADVERT_LEN,
            got: data.len(),
        });
    };
    Ok(*sealed)
}

/// Sample input: `[0x07, 0x19, ...]` of `ADVERT_LEN` bytes or more, the pods', or `[0x12, 0x02, 0x64, 0x03, 0x07, 0x11, 0x06, ...]`, the case's `07` entry behind Apple's `12 02` one; anything else reads as none.
#[must_use]
pub fn advert_data(bytes: &[u8]) -> Option<AdvertData> {
    if bytes.first() == Some(&PROXIMITY_TYPE) {
        if let Some(pods) = bytes.first_chunk::<ADVERT_LEN>() {
            return Some(AdvertData::Pods(*pods));
        }
        return case_sealed(bytes).ok().map(AdvertData::Case);
    }
    // The case leads its manufacturer data with Apple's `12 02` entry, so a `07` entry is found by walking the chain.
    let mut rest = bytes;
    while let Some(&[kind, length]) = rest.first_chunk::<2>() {
        let (entry, after) = rest.split_at_checked(usize::from(length).saturating_add(2))?;
        if kind == PROXIMITY_TYPE {
            return advert_data(entry);
        }
        rest = after;
    }
    None
}

/// The case's block once opened: `18 20 0A 46 D4 D4 5B 02 00 00 00 00 DF DD 3F 00`, the lid shut, the case at 70 and both buds at 84 and charging.
pub fn read_case(opened: &[u8; SEALED_LEN]) -> Result<CaseBlock, ParseError> {
    let [
        _,
        _,
        lid,
        case,
        left,
        right,
        _,
        _,
        eight,
        _,
        ten,
        eleven,
        _,
        _,
        _,
        _,
    ] = *opened;
    let refused = |field, value| ParseError::UnknownValue {
        parser: Parser::Proximity,
        field,
        value,
    };
    // Only bytes 8, 10 and 11 have read zero on every firmware, so they tell our case from another one's.
    if [eight, ten, eleven] != [0; 3] {
        return Err(refused(
            "case block fixed byte",
            [eight, ten, eleven].into_iter().max().unwrap_or(0),
        ));
    }
    let case = decrypted_charge(case).ok_or_else(|| refused("case charge", case))?;
    Ok(CaseBlock {
        lid: if lid & LID_CLOSED != 0 {
            Lid::Closed
        } else {
            Lid::Open
        },
        case,
        left: decrypted_charge(left),
        right: decrypted_charge(right),
    })
}

/// Whether `identity`, as the pods hand it over, made `address`: its hash is `ah(identity, prand)` of the Bluetooth core specification.
#[must_use]
pub fn resolves(address: BdAddr, identity: &Key) -> bool {
    let [r0, r1, r2, h0, h1, h2] = address.octets();
    if r0 & ADDRESS_KIND != RESOLVABLE {
        return false;
    }
    let mut key = Zeroizing::new(*identity.expose());
    key.reverse();
    let mut block = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, r0, r1, r2].into();
    Aes128::new((&*key).into()).encrypt_block(&mut block);
    let [.., a, b, c]: [u8; SEALED_LEN] = block.into();
    // A plain compare: the pods broadcast valid pairs, and an advert gets no reply to time.
    [a, b, c] == [h0, h1, h2]
}

/// The sealed block opened as `decryptLastBytes` opens it, one zero IV block, so one AES-128 decryption.
#[must_use]
pub fn open(sealed: &[u8; SEALED_LEN], payload: &Key) -> [u8; SEALED_LEN] {
    let mut block = (*sealed).into();
    Aes128::new(payload.expose().into()).decrypt_block(&mut block);
    block.into()
}

// 0x44: charging, four tenths, so 40 percent; a nibble past ten tenths, 15 the unknown one, reads as none.
fn case_charge(byte: u8) -> Option<Charge> {
    let level = (byte & CASE_TENTHS).saturating_mul(PERCENT_PER_TENTH);
    (level <= FULL).then_some(Charge {
        level,
        charging: byte & CASE_CHARGING != 0,
    })
}

#[cfg(test)]
mod tests;
