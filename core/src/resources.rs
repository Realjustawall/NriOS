//! Exclusive native application leases for an allowlisted pin set.
use core::num::NonZeroU32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClaimError {
    Unsupported,
    Busy,
}

pub struct PinLeases<const N: usize> {
    pins: [u8; N],
    owners: [Option<NonZeroU32>; N],
}

impl<const N: usize> PinLeases<N> {
    pub const fn new(pins: [u8; N]) -> Self {
        Self {
            pins,
            owners: [None; N],
        }
    }

    fn index(&self, pin: u8) -> Option<usize> {
        self.pins.iter().position(|&entry| entry == pin)
    }

    pub fn owner(&self, pin: u8) -> Option<NonZeroU32> {
        self.index(pin).and_then(|index| self.owners[index])
    }

    pub fn claim(&mut self, pin: u8, app: NonZeroU32, occupied: bool) -> Result<bool, ClaimError> {
        let index = self.index(pin).ok_or(ClaimError::Unsupported)?;
        if occupied {
            return Err(ClaimError::Busy);
        }
        match self.owners[index] {
            Some(owner) if owner == app => Ok(false),
            Some(_) => Err(ClaimError::Busy),
            None => {
                self.owners[index] = Some(app);
                Ok(true)
            }
        }
    }

    pub fn release(&mut self, pin: u8, app: NonZeroU32) -> bool {
        let Some(index) = self.index(pin) else {
            return false;
        };
        if self.owners[index] != Some(app) {
            return false;
        }
        self.owners[index] = None;
        true
    }

    pub fn release_all(&mut self, app: NonZeroU32) -> [Option<u8>; N] {
        core::array::from_fn(|index| {
            if self.owners[index] == Some(app) {
                self.owners[index] = None;
                Some(self.pins[index])
            } else {
                None
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_owner_cannot_be_displaced_by_peer_or_host_occupied_pin() {
        let (a, b) = (NonZeroU32::new(1).unwrap(), NonZeroU32::new(2).unwrap());
        let mut leases = PinLeases::new([3, 10]);
        assert_eq!(leases.claim(4, a, false), Err(ClaimError::Unsupported));
        assert_eq!(leases.claim(10, a, true), Err(ClaimError::Busy));
        assert_eq!(leases.claim(10, a, false), Ok(true));
        assert_eq!(leases.claim(10, a, false), Ok(false));
        assert_eq!(leases.claim(10, b, false), Err(ClaimError::Busy));
        assert!(!leases.release(10, b));
        assert_eq!(leases.claim(3, b, false), Ok(true));
        assert_eq!(leases.release_all(a), [None, Some(10)]);
        assert_eq!(leases.owner(3), Some(b));
        assert_eq!(leases.claim(10, b, false), Ok(true));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BusKey {
    I2c(u8),
    Spi,
}

impl BusKey {
    pub fn from_wire(bus: u32, endpoint: u32) -> Option<Self> {
        match (bus, endpoint) {
            (1, 0x08..=0x77) => Some(Self::I2c(endpoint as u8)),
            (2, 0) => Some(Self::Spi),
            _ => None,
        }
    }

    pub const fn bytes(self) -> [u8; 2] {
        match self {
            Self::I2c(address) => [1, address],
            Self::Spi => [2, 0],
        }
    }
}

#[derive(Default)]
pub struct BusLeases {
    slots: [Option<(BusKey, NonZeroU32)>; 4],
}

impl BusLeases {
    pub const CAPACITY: u8 = 4;
    pub const MAX_PER_TASK: usize = 2;

    pub fn iter(&self) -> impl Iterator<Item = (BusKey, NonZeroU32)> + '_ {
        self.slots.iter().flatten().copied()
    }

    pub fn owner(&self, key: BusKey) -> Option<NonZeroU32> {
        self.iter()
            .find_map(|(bus, app)| (bus == key).then_some(app))
    }

    pub fn claim(&mut self, key: BusKey, app: NonZeroU32) -> bool {
        let [bus, endpoint] = key.bytes();
        if BusKey::from_wire(u32::from(bus), u32::from(endpoint)).is_none() {
            return false;
        }
        if let Some(owner) = self.owner(key) {
            return owner == app;
        }
        if self.iter().filter(|(_, owner)| *owner == app).count() >= Self::MAX_PER_TASK {
            return false;
        }
        if let Some(slot) = self.slots.iter_mut().find(|slot| slot.is_none()) {
            *slot = Some((key, app));
            return true;
        }
        false
    }

    pub fn release(&mut self, key: BusKey, app: NonZeroU32) -> bool {
        if let Some(slot) = self
            .slots
            .iter_mut()
            .find(|slot| **slot == Some((key, app)))
        {
            *slot = None;
            return true;
        }
        false
    }

    pub fn release_all(&mut self, app: NonZeroU32) {
        for slot in &mut self.slots {
            if slot.is_some_and(|(_, owner)| owner == app) {
                *slot = None;
            }
        }
    }
}

#[cfg(test)]
mod bus_tests {
    use super::*;
    #[test]
    fn address_sharing_quota_and_spi_exclusivity() {
        let [a, b, c] = [1, 2, 3].map(|id| NonZeroU32::new(id).unwrap());
        let mut leases = BusLeases::default();
        assert_eq!(BusKey::from_wire(1, 7), None);
        assert_eq!(BusKey::from_wire(2, 1), None);
        assert!(leases.claim(BusKey::I2c(0x50), a));
        assert!(leases.claim(BusKey::I2c(0x50), a));
        assert!(!leases.claim(BusKey::I2c(0x50), b));
        assert!(leases.claim(BusKey::I2c(0x51), b));
        assert!(leases.claim(BusKey::Spi, a));
        assert!(!leases.claim(BusKey::Spi, b));
        assert!(!leases.claim(BusKey::I2c(0x52), a));
        assert!(leases.claim(BusKey::I2c(0x52), b));
        assert!(!leases.claim(BusKey::I2c(0x53), c));
        assert!(!leases.release(BusKey::Spi, b));
        leases.release_all(a);
        assert!(leases.claim(BusKey::Spi, c));
        assert_eq!(leases.owner(BusKey::I2c(0x51)), Some(b));
    }
}
