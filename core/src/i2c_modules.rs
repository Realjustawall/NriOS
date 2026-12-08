//! Typed I²C module descriptors and a configuration-preserving TMP102 read.
use crate::{
    protocol,
    resources::{BusKey, BusLeases},
};

pub const CATALOG_SCHEMA: u8 = 1;
pub const SAVED_PREFERENCES: u8 = 1;
pub const TEMPERATURE_READ: u8 = 2;
pub const DISPLAY_DRAW: u8 = 4;
pub const ROW_LEN: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Chip {
    Bme280 = 1,
    Ssd1306 = 2,
    Tmp102 = 3,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Descriptor {
    pub chip: Chip,
    pub first: u8,
    pub last: u8,
    pub flags: u8,
}

pub const TMP102: Descriptor = Descriptor {
    chip: Chip::Tmp102,
    first: 0x48,
    last: 0x4b,
    flags: TEMPERATURE_READ,
};

pub const CATALOG: [Descriptor; 3] = [
    Descriptor {
        chip: Chip::Bme280,
        first: 0x76,
        last: 0x77,
        flags: SAVED_PREFERENCES | TEMPERATURE_READ,
    },
    Descriptor {
        chip: Chip::Ssd1306,
        first: 0x3c,
        last: 0x3d,
        flags: SAVED_PREFERENCES | DISPLAY_DRAW,
    },
    TMP102,
];

impl Descriptor {
    pub fn has_address(self, address: u8) -> bool {
        (self.first..=self.last).contains(&address)
    }

    pub const fn bytes(self) -> [u8; ROW_LEN] {
        [self.chip as u8, self.first, self.last, self.flags]
    }
}

pub fn catalog(out: &mut [u8], saved_available: bool) -> Option<usize> {
    let len = 2 + CATALOG.len() * ROW_LEN;
    if out.len() < len {
        return None;
    }
    out[..2].copy_from_slice(&[CATALOG_SCHEMA, CATALOG.len() as u8]);
    for (row, descriptor) in out[2..len].chunks_exact_mut(ROW_LEN).zip(CATALOG) {
        let mut bytes = descriptor.bytes();
        if !saved_available {
            bytes[3] &= !SAVED_PREFERENCES;
        }
        row.copy_from_slice(&bytes);
    }
    Some(len)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Temperature {
    pub sixteenths_c: i16,
    pub extended: bool,
}

impl Temperature {
    pub fn from_register(register: [u8; 2]) -> Option<Self> {
        // TMP102 temperature byte 2 D0 distinguishes the two layouts. No
        // configuration read/write is necessary to distinguish the modes.
        let extended = register[1] & 1 != 0;
        let unused = if extended { 0x06 } else { 0x0e };
        if register[1] & unused != 0 {
            return None;
        }
        let value = i16::from_be_bytes(register);
        Some(Self {
            sixteenths_c: value >> if extended { 3 } else { 4 },
            extended,
        })
    }

    pub fn from_wire([mode, lo, hi]: [u8; 3]) -> Option<Self> {
        let extended = match mode {
            0 => false,
            1 => true,
            _ => return None,
        };
        let sixteenths_c = i16::from_le_bytes([lo, hi]);
        let bound = if extended { 4096 } else { 2048 };
        (-bound..bound).contains(&sixteenths_c).then_some(Self {
            sixteenths_c,
            extended,
        })
    }

    pub fn bytes(self) -> [u8; 3] {
        let [lo, hi] = self.sixteenths_c.to_le_bytes();
        [u8::from(self.extended), lo, hi]
    }
}

/// One pointer/repeated-START/read transaction. The caller serializes bus use
/// and must not yield to application dispatch between checking and reading.
pub fn read_tmp102(
    payload: &[u8],
    signed: bool,
    leases: &BusLeases,
    mut exchange: impl FnMut(u8, &[u8], &mut [u8]) -> Result<(), u8>,
) -> Result<(u8, Temperature), u8> {
    if signed {
        return Err(13);
    }
    let &[chip, address] = payload else {
        return Err(3);
    };
    if chip != Chip::Tmp102 as u8 || !TMP102.has_address(address) {
        return Err(3);
    }
    if leases.owner(BusKey::I2c(address)).is_some() {
        return Err(protocol::BUS_LEASE_BUSY);
    }
    let mut buffer = [0; 2];
    exchange(address, &[0], &mut buffer)?;
    let temp = Temperature::from_register(buffer).ok_or(protocol::I2C_MODULE_DATA_INVALID)?;
    Ok((address, temp))
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::num::NonZeroU32;

    #[test]
    fn register_signed_values_and_unambiguous_mode() {
        for (reg, expected, extended) in [
            ([0x19, 0x00], 400, false),
            ([0xff, 0xc0], -4, false),
            ([0x4b, 0x01], 2400, true),
            ([0xff, 0xf9], -1, true),
            ([0xec, 0x01], -640, true),
            ([0, 0], 0, false),
        ] {
            let temp = Temperature::from_register(reg).unwrap();
            assert_eq!(
                temp,
                Temperature {
                    sixteenths_c: expected,
                    extended
                }
            );
            assert_eq!(Temperature::from_wire(temp.bytes()), Some(temp));
        }
        assert!(Temperature::from_register([0x19, 0x04]).is_none());
        assert!(Temperature::from_register([0xff, 0x03]).is_none());
        assert!(Temperature::from_wire([0, 0, 8]).is_none());
        assert!(Temperature::from_wire([2, 0, 0]).is_none());
    }

    #[test]
    fn transfer_looks_up_exact_address_and_refuses_configuration_or_a_lease() {
        let mut leases = BusLeases::default();
        assert!(leases.claim(BusKey::I2c(0x49), NonZeroU32::new(72).unwrap()));
        let forbidden = |_, _: &[u8], _: &mut [u8]| panic!("bus should stay untouched");
        assert_eq!(
            read_tmp102(&[3, 0x49], false, &leases, forbidden),
            Err(protocol::BUS_LEASE_BUSY)
        );
        assert_eq!(read_tmp102(&[3, 0x48], true, &leases, forbidden), Err(13));
        assert_eq!(read_tmp102(&[1, 0x48], false, &leases, forbidden), Err(3));
        assert_eq!(read_tmp102(&[3, 0x47], false, &leases, forbidden), Err(3));
        assert_eq!(
            read_tmp102(&[3, 0x4b, 0], false, &leases, forbidden),
            Err(3)
        );
        let (address, value) = read_tmp102(&[3, 0x48], false, &leases, |address, tx, rx| {
            assert_eq!(address, 0x48);
            assert_eq!(tx, [0]);
            assert_eq!(rx.len(), 2);
            rx.copy_from_slice(&[0x19, 0]);
            Ok(())
        })
        .unwrap();
        assert_eq!(address, 0x48);
        assert_eq!(value.sixteenths_c, 400);
        for error in [15, 16, 17] {
            assert_eq!(
                read_tmp102(&[3, 0x4b], false, &leases, |_, _, _| Err(error)),
                Err(error)
            );
        }
        assert_eq!(
            read_tmp102(&[3, 0x4b], false, &leases, |_, _, bytes| {
                bytes.copy_from_slice(&[0, 7]);
                Ok(())
            }),
            Err(protocol::I2C_MODULE_DATA_INVALID)
        );
    }

    #[test]
    fn descriptors_keep_old_saved_modules_separate() {
        let mut bytes = [0; 64];
        let len = catalog(&mut bytes, false).unwrap();
        assert_eq!(
            &bytes[..len],
            &[1, 3, 1, 0x76, 0x77, 2, 2, 0x3c, 0x3d, 4, 3, 0x48, 0x4b, 2]
        );
        assert_eq!(catalog(&mut bytes, true), Some(len));
        assert_eq!([bytes[5], bytes[9], bytes[13]], [3, 5, 2]);
    }
}
