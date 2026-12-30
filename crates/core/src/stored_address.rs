//! Bluetooth addresses in owner-only state files.

use pods_proto::addr::BdAddr;

const OCTETS: usize = 6;
const HEX_RADIX: u32 = 16;

pub(crate) fn render_device(address: BdAddr) -> String {
    let mut device = String::new();
    for octet in address.octets().map(u32::from) {
        device.extend(char::from_digit(octet / HEX_RADIX, HEX_RADIX));
        device.extend(char::from_digit(octet % HEX_RADIX, HEX_RADIX));
    }
    device
}

// Sample input: `0a1b2c3d4e5f`, exactly two hex digits per octet and no separators.
pub(crate) fn parse_device(text: &str) -> Option<BdAddr> {
    let (pairs, rest) = text.as_bytes().as_chunks::<2>();
    if pairs.len() != OCTETS || !rest.is_empty() {
        return None;
    }
    let mut octets = [0_u8; OCTETS];
    for (octet, &[high, low]) in octets.iter_mut().zip(pairs) {
        let high = char::from(high).to_digit(HEX_RADIX)?;
        let low = char::from(low).to_digit(HEX_RADIX)?;
        *octet = u8::try_from(high.checked_mul(HEX_RADIX)?.checked_add(low)?).ok()?;
    }
    Some(BdAddr::from(octets))
}
