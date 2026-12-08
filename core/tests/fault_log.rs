use embedded_storage::nor_flash::{ErrorType, NorFlash, NorFlashErrorKind, ReadNorFlash};
use nrios_core::fault_log::{Error, Fault, Journal, MAX_WRITES_PER_BOOT};

const SIZE: usize = nrios_core::fault_log::REGION_LEN as usize;

#[derive(Clone)]
struct Nor {
    data: [u8; SIZE * 3],
    limit: Option<usize>,
    writes: usize,
}

impl Default for Nor {
    fn default() -> Self {
        Self {
            data: [0xff; SIZE * 3],
            limit: None,
            writes: 0,
        }
    }
}

impl ErrorType for Nor {
    type Error = NorFlashErrorKind;
}

impl ReadNorFlash for Nor {
    const READ_SIZE: usize = 4;
    fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), Self::Error> {
        let start = offset as usize;
        bytes.copy_from_slice(&self.data[start..start + bytes.len()]);
        Ok(())
    }
    fn capacity(&self) -> usize {
        self.data.len()
    }
}

impl NorFlash for Nor {
    const WRITE_SIZE: usize = 4;
    const ERASE_SIZE: usize = SIZE;
    fn write(&mut self, offset: u32, bytes: &[u8]) -> Result<(), Self::Error> {
        assert_eq!(offset % 4, 0);
        assert!(bytes.len().is_multiple_of(4));
        for (i, &value) in bytes.iter().enumerate() {
            if self.limit == Some(self.writes) {
                return Err(NorFlashErrorKind::Other);
            }
            let at = offset as usize + i;
            assert_eq!(self.data[at], 0xff, "must never write a dirty byte");
            self.data[at] = value;
            self.writes += 1;
        }
        Ok(())
    }
    fn erase(&mut self, _from: u32, _to: u32) -> Result<(), Self::Error> {
        panic!("fault journal must never erase flash")
    }
}

const BASE: u32 = SIZE as u32;

fn fault(app_id: u32) -> Fault {
    Fault {
        app_id,
        version: 3,
        code_crc: 0xabba_1234,
        cause: 2,
        offset: Some(12),
        kind: 4,
    }
}

#[test]
fn every_torn_program_boundary_leaves_previous_records_and_allows_resume() {
    let mut pristine = Nor::default();
    let mut journal = Journal::load(&mut pristine, BASE).unwrap();
    journal.append(&mut pristine, BASE, fault(1)).unwrap();
    for cut in 0..32 {
        let mut flash = pristine.clone();
        flash.limit = Some(flash.writes + cut);
        let mut journal = Journal::load(&mut flash, BASE).unwrap();
        assert_eq!(
            journal.append(&mut flash, BASE, fault(2)),
            Err(Error::Io),
            "offset {cut}"
        );
        assert!(journal.failed());
        assert_eq!(journal.append(&mut flash, BASE, fault(9)), Err(Error::Io));
        flash.limit = None;
        let mut journal = Journal::load(&mut flash, BASE).unwrap();
        assert_eq!(
            journal.newest().map(|x| x.fault).collect::<Vec<_>>(),
            [fault(1)],
            "offset {cut}"
        );
        journal.append(&mut flash, BASE, fault(3)).unwrap();
        let recovered = Journal::load(&mut flash, BASE).unwrap();
        assert_eq!(
            recovered
                .newest()
                .map(|x| (x.sequence, x.fault))
                .collect::<Vec<_>>(),
            [(2, fault(3)), (1, fault(1))]
        );
        assert_eq!(flash.data[..SIZE], [0xff; SIZE]);
        assert_eq!(flash.data[2 * SIZE..], [0xff; SIZE]);
    }
}

#[test]
fn enforces_quota_and_stops_at_end_of_sector_without_erases() {
    let mut flash = Nor::default();
    let mut journal = Journal::load(&mut flash, BASE).unwrap();
    assert_eq!(
        journal.append(&mut flash, BASE, fault(0)),
        Err(Error::Invalid)
    );
    for i in 1..=128 {
        if i > 1 && (i - 1) % u32::from(MAX_WRITES_PER_BOOT) == 0 {
            assert_eq!(
                journal.append(&mut flash, BASE, fault(i)),
                Err(Error::Quota)
            );
            journal = Journal::load(&mut flash, BASE).unwrap();
        }
        journal.append(&mut flash, BASE, fault(i)).unwrap();
    }
    assert_eq!(
        journal.append(&mut flash, BASE, fault(129)),
        Err(Error::Full)
    );
    let recovered = Journal::load(&mut flash, BASE).unwrap();
    assert_eq!(recovered.remaining(), (0, MAX_WRITES_PER_BOOT));
    assert_eq!(
        recovered.newest().map(|x| x.sequence).collect::<Vec<_>>(),
        [128, 127]
    );
}

#[test]
fn foreign_region_and_bad_alignment_do_not_write() {
    let mut flash = Nor::default();
    assert!(matches!(
        Journal::load(&mut flash, BASE + 1),
        Err(Error::Layout)
    ));
    flash.data[SIZE..SIZE + 8].copy_from_slice(b"foreign!");
    assert!(matches!(
        Journal::load(&mut flash, BASE),
        Err(Error::Corrupt)
    ));
    assert_eq!(flash.writes, 0);
}
