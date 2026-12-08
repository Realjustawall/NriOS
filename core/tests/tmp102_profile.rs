use embedded_storage::nor_flash::{ErrorType, NorFlash, NorFlashErrorKind, ReadNorFlash};
use nrios_core::tmp102_profile::{CAPACITY, Error, Journal, Profile};

const SIZE: usize = nrios_core::tmp102_profile::REGION_LEN as usize;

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
        panic!("profile journal must never erase flash")
    }
}

const BASE: u32 = SIZE as u32;

fn settings(address: u8, enabled: bool) -> Profile {
    Profile { address, enabled }
}

#[test]
fn every_interrupted_byte_preserves_the_last_committed_profile() {
    let mut pristine = Nor::default();
    let mut journal = Journal::load(&mut pristine, BASE).unwrap();
    let initial = settings(0x49, true);
    let next = settings(0x4a, false);
    journal.save(&mut pristine, BASE, initial).unwrap();
    for cut in 0..16 {
        let mut flash = pristine.clone();
        flash.limit = Some(flash.writes + cut);
        let mut journal = Journal::load(&mut flash, BASE).unwrap();
        assert_eq!(journal.save(&mut flash, BASE, next), Err(Error::Io));
        assert_eq!(journal.profile(), Err(Error::Io));
        flash.limit = None;
        let mut journal = Journal::load(&mut flash, BASE).unwrap();
        assert_eq!(journal.profile(), Ok(initial), "cut {cut}");
        journal.save(&mut flash, BASE, next).unwrap();
        assert_eq!(Journal::load(&mut flash, BASE).unwrap().profile(), Ok(next));
    }
}

#[test]
fn bounds_and_unchanged_saves_dont_touch_unrelated_storage() {
    let mut flash = Nor::default();
    let mut journal = Journal::load(&mut flash, BASE).unwrap();
    assert_eq!(journal.profile(), Ok(Profile::default()));
    journal.save(&mut flash, BASE, Profile::default()).unwrap();
    assert_eq!(flash.writes, 0);
    for turn in 0..CAPACITY {
        journal
            .save(&mut flash, BASE, settings(0x49, turn % 2 == 0))
            .unwrap();
    }
    let final_profile = journal.profile().unwrap();
    assert_eq!(journal.report().unwrap()[4..], [0, 0]);
    journal.save(&mut flash, BASE, final_profile).unwrap();
    assert_eq!(
        journal.save(&mut flash, BASE, settings(0x4a, true)),
        Err(Error::Full)
    );
    assert_eq!(flash.writes, CAPACITY as usize * 16);
    assert_eq!(&flash.data[..SIZE], &[0xff; SIZE]);
    assert_eq!(&flash.data[SIZE * 2..], &[0xff; SIZE]);
    assert_eq!(
        Journal::load(&mut flash, BASE).unwrap().profile(),
        Ok(final_profile)
    );
}

#[test]
fn improper_geometry_foreign_bytes_and_committed_damage_fail_closed() {
    let mut flash = Nor::default();
    assert!(matches!(Journal::load(&mut flash, 4), Err(Error::Layout)));
    assert!(matches!(
        Journal::load(&mut flash, SIZE as u32 * 3),
        Err(Error::Layout)
    ));
    flash.data[SIZE] = 0;
    assert!(matches!(
        Journal::load(&mut flash, BASE),
        Err(Error::Corrupt)
    ));
    flash = Nor::default();
    let mut journal = Journal::load(&mut flash, BASE).unwrap();
    assert_eq!(
        journal.save(&mut flash, BASE, settings(0x77, true)),
        Err(Error::Invalid)
    );
    journal
        .save(&mut flash, BASE, settings(0x49, true))
        .unwrap();
    flash.data[SIZE + 8] ^= 1;
    assert!(matches!(
        Journal::load(&mut flash, BASE),
        Err(Error::Corrupt)
    ));
}
