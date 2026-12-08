use nrios_core::package::{self, Metadata, Package};

#[cfg(not(feature = "qemu-volatile"))]
use crate::flash;
#[cfg(feature = "qemu-volatile")]
use crate::parse_package;
use crate::{CODE, SIGNED};

#[cfg(not(feature = "qemu-volatile"))]
pub(crate) struct Repository(nrios_core::store::Store<flash::Flash>);

#[cfg(not(feature = "qemu-volatile"))]
impl Repository {
    pub(crate) fn new() -> Self {
        Self(crate::open_store())
    }

    pub(crate) fn list(&mut self, work: &mut Scratch) -> Result<[Option<Metadata>; 2], u8> {
        self.0.list(&mut work.0).map_err(status)
    }

    pub(crate) fn load<'a>(
        &'a mut self,
        id: u32,
        work: &'a mut Scratch,
    ) -> Result<Package<'a>, u8> {
        self.0.load(id, &mut work.0).map_err(status)
    }

    pub(crate) fn install(
        &mut self,
        bytes: &[u8],
        _: Metadata,
        work: &mut Scratch,
    ) -> Result<Metadata, u8> {
        self.0.install(bytes, &mut work.0).map_err(status)
    }

    pub(crate) fn remove(&mut self, id: u32, work: &mut Scratch) -> Result<(), u8> {
        self.0.remove(id, &mut work.0).map_err(status)
    }
}

#[cfg(not(feature = "qemu-volatile"))]
pub(crate) struct Scratch([u8; package::MAX_INSTALL]);

#[cfg(not(feature = "qemu-volatile"))]
fn status(error: nrios_core::store::Error) -> u8 {
    use nrios_core::store::Error::*;
    match error {
        InvalidPackage(error) => invalid(error),
        Full => 7,
        Missing => 8,
        GenerationExhausted => 9,
        Rollback => 14,
        _ => 6,
    }
}

#[cfg(feature = "qemu-volatile")]
pub(crate) struct Scratch;

pub(crate) const INSTALL_LIMIT: usize =
    CODE + package::HEADER_LEN + if SIGNED { package::SIGNED_HEADER } else { 0 };

#[cfg(feature = "qemu-volatile")]
#[derive(Clone, Copy)]
struct Slot {
    bytes: [u8; INSTALL_LIMIT],
    len: usize,
    metadata: Option<Metadata>,
}

#[cfg(feature = "qemu-volatile")]
pub(crate) struct Repository([Slot; 2]);

#[cfg(feature = "qemu-volatile")]
pub(crate) static mut VOLATILE_STORAGE: Repository = Repository(
    [Slot {
        bytes: [0; INSTALL_LIMIT],
        len: 0,
        metadata: None,
    }; 2],
);

#[cfg(feature = "qemu-volatile")]
impl Repository {
    pub(crate) fn list(&mut self, _: &mut Scratch) -> Result<[Option<Metadata>; 2], u8> {
        Ok(self.0.each_ref().map(|slot| slot.metadata))
    }

    pub(crate) fn load<'a>(&'a mut self, id: u32, _: &'a mut Scratch) -> Result<Package<'a>, u8> {
        let slot = self
            .0
            .iter()
            .find(|slot| slot.metadata.is_some_and(|app| app.id == id))
            .ok_or(8u8)?;
        parse_package(&slot.bytes[..slot.len]).map_err(invalid)
    }

    pub(crate) fn install(
        &mut self,
        bytes: &[u8],
        metadata: Metadata,
        _: &mut Scratch,
    ) -> Result<Metadata, u8> {
        let index = self
            .0
            .iter()
            .position(|slot| slot.metadata.is_some_and(|app| app.id == metadata.id))
            .or_else(|| self.0.iter().position(|slot| slot.metadata.is_none()))
            .ok_or(7u8)?;
        let slot = &mut self.0[index];
        if SIGNED && let Some(previous) = slot.metadata {
            if metadata.version < previous.version {
                return Err(14);
            }
            if metadata.version == previous.version {
                return if bytes == &slot.bytes[..slot.len] {
                    Ok(previous)
                } else {
                    Err(14)
                };
            }
        }
        slot.bytes[..bytes.len()].copy_from_slice(bytes);
        slot.len = bytes.len();
        slot.metadata = Some(metadata);
        Ok(metadata)
    }

    pub(crate) fn remove(&mut self, id: u32, _: &mut Scratch) -> Result<(), u8> {
        let slot = self
            .0
            .iter_mut()
            .find(|slot| slot.metadata.is_some_and(|app| app.id == id))
            .ok_or(8u8)?;
        slot.metadata = None;
        slot.len = 0;
        Ok(())
    }
}

pub(crate) fn invalid(error: package::Error) -> u8 {
    match error {
        package::Error::Invalid => 3,
        package::Error::Incompatible => 4,
        package::Error::Integrity => 5,
        package::Error::Signature => 13,
    }
}

impl Scratch {
    pub(crate) const fn new() -> Self {
        #[cfg(feature = "qemu-volatile")]
        {
            Self
        }
        #[cfg(not(feature = "qemu-volatile"))]
        {
            Self([0; package::MAX_INSTALL])
        }
    }
}
