//! Opt-in QEMU storage fixture. Only the separate allowlisted trial can run packages.
use esp_bootloader_esp_idf::partitions::{PARTITION_TABLE_MAX_LEN, read_partition_table};
use esp_storage::FlashStorage;
use nrios_core::package::{self, MAX_INSTALL, Metadata, Package};
use nrios_core::protocol::{self, Frame};
use nrios_core::store::{self, REGION_LEN, Store};

const BASE: u32 = 0x11_0000;
const FLASH_LEN: usize = 4 * 1024 * 1024;

pub struct Fixture {
    flash: FlashStorage<'static>,
    enabled: bool,
    scratch: [u8; MAX_INSTALL],
    #[cfg(feature = "p4-lifecycle-selftest")]
    trial: crate::p4_clic::Trial,
}

impl Fixture {
    pub fn new(
        mut flash: FlashStorage<'static>,
        #[cfg(feature = "p4-lifecycle-selftest")] trial: crate::p4_clic::Trial,
    ) -> Self {
        let enabled = exact_layout(&mut flash);
        Self {
            flash,
            enabled,
            scratch: [0; MAX_INSTALL],
            #[cfg(feature = "p4-lifecycle-selftest")]
            trial,
        }
    }

    pub fn command(&mut self, frame: &Frame<'_>, out: &mut [u8]) -> usize {
        match self.try_command(frame, &mut out[1..]) {
            Ok(length) => {
                out[0] = 0;
                length + 1
            }
            Err(status) => {
                out[0] = status;
                1
            }
        }
    }

    fn try_command(&mut self, frame: &Frame<'_>, out: &mut [u8]) -> Result<usize, u8> {
        let allowed = match frame.operation {
            protocol::LIST | protocol::INSTALL | protocol::REMOVE | protocol::EXPORT_PACKAGE => {
                true
            }
            #[cfg(feature = "p4-lifecycle-selftest")]
            protocol::RUN => true,
            _ => false,
        };
        if !allowed {
            return Err(3);
        }
        if !self.enabled {
            return Err(6);
        }
        let mut store = Store::new_with_parser(
            &mut self.flash,
            BASE,
            REGION_LEN,
            |bytes| Package::parse_esp32p4_fixture(bytes),
            true,
        )
        .map_err(status)?;
        match frame.operation {
            protocol::LIST if frame.payload.is_empty() => {
                let mut cursor = 1;
                for meta in store
                    .list(&mut self.scratch)
                    .map_err(status)?
                    .into_iter()
                    .flatten()
                {
                    write_metadata(meta, &mut out[cursor..cursor + 30]);
                    cursor += 30;
                }
                out[0] = ((cursor - 1) / 30) as u8;
                Ok(cursor)
            }
            protocol::INSTALL => {
                let meta = store
                    .install(frame.payload, &mut self.scratch)
                    .map_err(status)?;
                write_metadata(meta, &mut out[..30]);
                Ok(30)
            }
            protocol::REMOVE if frame.payload.len() == 4 => {
                let id = u32::from_le_bytes(frame.payload.try_into().map_err(|_| 3u8)?);
                store.remove(id, &mut self.scratch).map_err(status)?;
                Ok(0)
            }
            protocol::EXPORT_PACKAGE if frame.payload.len() == 6 => {
                let id = u32::from_le_bytes(frame.payload[..4].try_into().map_err(|_| 3u8)?);
                let offset = u16::from_le_bytes(frame.payload[4..].try_into().map_err(|_| 3u8)?);
                let package = store.load(id, &mut self.scratch).map_err(status)?;
                protocol::export_page(&package, offset, out)
            }
            #[cfg(feature = "p4-lifecycle-selftest")]
            protocol::RUN if frame.payload.len() == 4 => {
                let id = u32::from_le_bytes(frame.payload.try_into().map_err(|_| 3u8)?);
                let package = store.load(id, &mut self.scratch).map_err(status)?;
                let result = self.trial.run(package)?;
                out[..4].copy_from_slice(&result.to_le_bytes());
                out[4] = 0; // No application events in the fixture ABI.
                Ok(5)
            }
            _ => Err(3),
        }
    }
}

fn exact_layout(flash: &mut FlashStorage<'static>) -> bool {
    if esp_storage::flash_encryption() || flash.capacity() != FLASH_LEN {
        return false;
    }
    let mut buffer = [0; PARTITION_TABLE_MAX_LEN];
    let Ok(table) = read_partition_table(flash, &mut buffer) else {
        return false;
    };
    // These are the only two writable-fixture layout entries. No extra entry,
    // moved region, unknown flag, renamed partition or ambiguous owner allowed.
    if table.len() != 2 {
        return false;
    }
    let Ok(factory) = table.get_partition(0) else {
        return false;
    };
    let Ok(data) = table.get_partition(1) else {
        return false;
    };
    factory.offset() == 0x1_0000
        && factory.len() == BASE - 0x1_0000
        && factory.raw_type() == 0
        && factory.raw_subtype() == 0
        && factory.label() == b"factory\0\0\0\0\0\0\0\0\0"
        && factory.flags() == 0
        && data.offset() == BASE
        && data.len() == REGION_LEN
        && data.raw_type() == 0x40
        && data.raw_subtype() == 0
        && data.label() == b"nrios-p4-fixture"
        && data.flags() == 0
}

fn write_metadata(m: Metadata, out: &mut [u8]) {
    out[..4].copy_from_slice(&m.id.to_le_bytes());
    out[4..8].copy_from_slice(&m.version.to_le_bytes());
    out[8..10].copy_from_slice(&m.code_len.to_le_bytes());
    out[10..12].copy_from_slice(&m.entry.to_le_bytes());
    out[12..14].copy_from_slice(&m.stack.to_le_bytes());
    out[14..30].copy_from_slice(&m.name);
}

fn status(error: store::Error) -> u8 {
    match error {
        store::Error::Flash | store::Error::Layout | store::Error::Conflict => 6,
        store::Error::InvalidPackage(package::Error::Invalid) => 3,
        store::Error::InvalidPackage(package::Error::Incompatible) => 4,
        store::Error::InvalidPackage(package::Error::Integrity) => 5,
        store::Error::Full => 7,
        store::Error::Missing => 8,
        store::Error::GenerationExhausted => 9,
        store::Error::InvalidPackage(package::Error::Signature) => 13,
        store::Error::Rollback => 14,
    }
}
