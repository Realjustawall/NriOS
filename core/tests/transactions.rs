use embedded_storage::nor_flash::{ErrorType, NorFlash, NorFlashErrorKind, ReadNorFlash};
use nrios_core::crc32;
use nrios_core::package::{ARCH_ESP32_C3, ARCH_ESP32_XTENSA, MAX_INSTALL, Package};
use nrios_core::protocol::{Decoder, MAX_RESPONSE, encode_response, encoded_capacity};
use nrios_core::store::{Error, REGION_LEN, Store};

#[path = "../../ports/rp2350/src/layout.rs"]
mod pico2_layout;

#[derive(Clone)]
struct Flash<const ERASE: usize = 4096> {
    data: Vec<u8>,
    interrupt_after: Option<usize>,
    program_page: Option<usize>,
}

impl<const ERASE: usize> Flash<ERASE> {
    fn new() -> Self {
        Self {
            data: vec![0xff; 4 * ERASE],
            interrupt_after: None,
            program_page: None,
        }
    }

    fn mutate(
        &mut self,
        offset: usize,
        length: usize,
        mut update: impl FnMut(&mut u8, usize),
    ) -> Result<(), NorFlashErrorKind> {
        for index in 0..length {
            if let Some(left) = &mut self.interrupt_after {
                if *left == 0 {
                    return Err(NorFlashErrorKind::Other);
                }
                *left -= 1;
            }
            update(&mut self.data[offset + index], index);
        }
        Ok(())
    }
}

impl<const ERASE: usize> ErrorType for Flash<ERASE> {
    type Error = NorFlashErrorKind;
}

impl<const ERASE: usize> ReadNorFlash for Flash<ERASE> {
    const READ_SIZE: usize = 4;

    fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), Self::Error> {
        assert_eq!(offset % 4, 0);
        assert_eq!(bytes.len() % 4, 0);
        let at = offset as usize;
        bytes.copy_from_slice(&self.data[at..at + bytes.len()]);
        Ok(())
    }

    fn capacity(&self) -> usize {
        self.data.len()
    }
}

impl<const ERASE: usize> NorFlash for Flash<ERASE> {
    const ERASE_SIZE: usize = ERASE;
    const WRITE_SIZE: usize = 4;

    fn erase(&mut self, from: u32, to: u32) -> Result<(), Self::Error> {
        assert_eq!(from as usize % ERASE, 0);
        assert_eq!((to - from) as usize, ERASE);
        self.mutate(from as usize, (to - from) as usize, |byte, _| *byte = 0xff)
    }

    fn write(&mut self, offset: u32, bytes: &[u8]) -> Result<(), Self::Error> {
        assert_eq!(offset % 4, 0);
        assert_eq!(bytes.len() % 4, 0);
        if let Some(page_size) = self.program_page
            && !bytes.is_empty()
        {
            let start = offset as usize / page_size * page_size;
            let end = (offset as usize + bytes.len()).next_multiple_of(page_size);
            if self.data[start..end].iter().any(|&byte| byte != 0xff) {
                return Err(NorFlashErrorKind::Other);
            }
        }
        self.mutate(offset as usize, bytes.len(), |byte, index| {
            assert_eq!(*byte & bytes[index], bytes[index]);
            *byte &= bytes[index];
        })
    }
}

fn app(id: u32, version: u32, marker: u8) -> Vec<u8> {
    app_for(ARCH_ESP32_C3, id, version, marker)
}

fn app_for(architecture: u16, id: u32, version: u32, marker: u8) -> Vec<u8> {
    let code = [marker, 2, 3, 4];
    let mut image = Vec::new();
    image.extend(b"NRA1");
    image.extend(architecture.to_le_bytes());
    image.extend(1u16.to_le_bytes());
    image.extend(id.to_le_bytes());
    image.extend(version.to_le_bytes());
    image.extend(4u16.to_le_bytes());
    image.extend(0u16.to_le_bytes());
    image.extend(64u16.to_le_bytes());
    image.extend(0u16.to_le_bytes());
    image.extend([b'X', 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    image.extend(crc32(&code).to_le_bytes());
    image.extend(crc32(&image).to_le_bytes());
    image.extend(code);
    image
}

fn opened(flash: Flash) -> Store<Flash> {
    Store::new(flash, 0, REGION_LEN).unwrap()
}

fn seeded(scratch: &mut [u8; MAX_INSTALL]) -> Flash {
    let mut store = opened(Flash::new());
    store.install(&app(1, 1, 0x11), scratch).unwrap();
    store.install(&app(2, 1, 0x21), scratch).unwrap();
    store.install(&app(1, 2, 0x12), scratch).unwrap();
    store.into_flash()
}

#[test]
fn interrupted_update_preserves_previous_or_complete_new_value() {
    let mut scratch = [0; MAX_INSTALL];
    let baseline = seeded(&mut scratch);
    let next = app(1, 3, 0x13);
    for boundary in 0..=4096 + next.len() + 20 {
        let mut flash = baseline.clone();
        flash.interrupt_after = Some(boundary);
        let mut store = opened(flash);
        let result = store.install(&next, &mut scratch);
        let mut reboot = opened(store.into_flash());
        let installed = reboot.load(1, &mut scratch).unwrap();
        let state = (installed.metadata.version, installed.code[0]);
        assert!(
            state == (2, 0x12) || state == (3, 0x13),
            "boundary {boundary}"
        );
        if result.is_ok() {
            assert_eq!(state, (3, 0x13));
        }
        assert_eq!(reboot.load(2, &mut scratch).unwrap().code[0], 0x21);
    }
}

#[test]
fn separate_program_pages_preserve_the_incumbent_on_an_interrupted_commit() {
    fn open(flash: Flash) -> Store<Flash> {
        Store::new_with_payload_offset(
            flash,
            0,
            REGION_LEN,
            |bytes| Package::parse(bytes),
            false,
            256,
        )
        .unwrap()
    }

    let mut flash = Flash::new();
    flash.program_page = Some(256);
    let mut scratch = [0; MAX_INSTALL];
    let mut store = open(flash);
    store.install(&app(1, 1, 0x11), &mut scratch).unwrap();
    store.install(&app(2, 1, 0x21), &mut scratch).unwrap();
    let baseline = store.into_flash();
    let next = app(1, 2, 0x12);
    for boundary in [
        4096,
        4096 + next.len() - 1,
        4096 + next.len(),
        4096 + next.len() + 10,
        4096 + next.len() + 20,
    ] {
        let mut flash = baseline.clone();
        flash.interrupt_after = Some(boundary);
        let mut store = open(flash);
        let committed = store.install(&next, &mut scratch).is_ok();
        let mut reboot = open(store.into_flash());
        let installed = reboot.load(1, &mut scratch).unwrap();
        assert_eq!(
            (installed.metadata.version, installed.code[0]),
            if committed { (2, 0x12) } else { (1, 0x11) },
        );
        assert_eq!(committed, boundary == 4096 + next.len() + 20);
        assert_eq!(reboot.load(2, &mut scratch).unwrap().code[0], 0x21);
    }
}

#[test]
fn pico2_riscv_journal_recovers_without_touching_arm_data() {
    use nrios_core::gpio::{Config, Mode, Pull, Registry};
    use nrios_core::package::Target;
    use pico2_layout::{FLASH_LEN, HAZARD3_SIGNED_OFFSET, JOURNAL_LEN, journal_offset};

    fn open(flash: Flash, base: u32, target: Target) -> Store<Flash> {
        let parse: for<'a> fn(&'a [u8]) -> Result<Package<'a>, nrios_core::package::Error> =
            match target {
                Target::Rp2350Arm => |bytes| Package::parse_for(bytes, Target::Rp2350Arm),
                Target::Rp2350Riscv => |bytes| Package::parse_for(bytes, Target::Rp2350Riscv),
                _ => unreachable!(),
            };
        Store::new_with_payload_offset(flash, base, REGION_LEN, parse, false, 256).unwrap()
    }

    assert_eq!(HAZARD3_SIGNED_OFFSET, 0x3f0000);
    assert_eq!(HAZARD3_SIGNED_OFFSET + REGION_LEN, journal_offset(true));
    assert_eq!(journal_offset(true), 0x3f4000);
    assert_eq!(journal_offset(false), 0x3fa000);
    assert_eq!(journal_offset(true) + JOURNAL_LEN, journal_offset(false));
    assert_eq!(journal_offset(false) + JOURNAL_LEN, FLASH_LEN);

    // The test NOR starts at the first reserved sector.
    let riscv_base = journal_offset(true) - HAZARD3_SIGNED_OFFSET;
    let arm_base = journal_offset(false) - HAZARD3_SIGNED_OFFSET;
    let riscv_gpio = riscv_base + REGION_LEN;
    let arm_gpio = arm_base + REGION_LEN;
    let mut flash = Flash::new();
    flash
        .data
        .resize((FLASH_LEN - HAZARD3_SIGNED_OFFSET) as usize, 0xff);
    flash.program_page = Some(256);
    let mut work = [0; MAX_INSTALL];
    let arm = Target::Rp2350Arm;
    let riscv = Target::Rp2350Riscv;
    let mut reserved = open(flash, 0, riscv);
    reserved
        .install(&app_for(riscv.architecture(), 1, 7, 0x51), &mut work)
        .unwrap();
    flash = reserved.into_flash();
    let signed_snapshot = flash.data[..riscv_base as usize].to_vec();
    let pinned = [
        Config {
            mode: Mode::Output,
            initial_high: true,
            pull: Pull::Floating,
        },
        Config::default(),
    ];
    let mut arm_store = open(flash, arm_base, arm);
    arm_store
        .install(&app_for(arm.architecture(), 1, 1, 0x41), &mut work)
        .unwrap();
    flash = arm_store.into_flash();
    Registry::load(&mut flash, arm_gpio)
        .unwrap()
        .save(&mut flash, arm_gpio, [Config::default(), pinned[0]])
        .unwrap();
    let arm_snapshot = flash.data[arm_base as usize..].to_vec();

    let mut rv_store = open(flash, riscv_base, riscv);
    rv_store
        .install(&app_for(riscv.architecture(), 1, 1, 0x11), &mut work)
        .unwrap();
    rv_store
        .install(&app_for(riscv.architecture(), 2, 1, 0x21), &mut work)
        .unwrap();
    flash = rv_store.into_flash();
    Registry::load(&mut flash, riscv_gpio)
        .unwrap()
        .save(&mut flash, riscv_gpio, pinned)
        .unwrap();

    let update = app_for(riscv.architecture(), 1, 2, 0x12);
    for boundary in [
        0,
        2048,
        4096,
        4096 + update.len() - 1,
        4096 + update.len() + 8,
        4096 + update.len() + 20,
    ] {
        let mut interrupted = flash.clone();
        interrupted.interrupt_after = Some(boundary);
        let mut rv_store = open(interrupted, riscv_base, riscv);
        let committed = rv_store.install(&update, &mut work).is_ok();
        assert_eq!(committed, boundary == 4096 + update.len() + 20);
        let mut reboot = open(rv_store.into_flash(), riscv_base, riscv);
        assert_eq!(
            reboot.load(1, &mut work).unwrap().code[0],
            if committed { 0x12 } else { 0x11 }
        );
        assert_eq!(reboot.load(2, &mut work).unwrap().code[0], 0x21);
        let recovered = reboot.into_flash();
        assert_eq!(recovered.data[..riscv_base as usize], signed_snapshot);
        assert_eq!(recovered.data[arm_base as usize..], arm_snapshot);
    }
    let mut gpio_interrupt = flash.clone();
    gpio_interrupt.interrupt_after = Some(4096 + 8);
    assert!(
        Registry::load(&mut gpio_interrupt, riscv_gpio)
            .unwrap()
            .save(&mut gpio_interrupt, riscv_gpio, [Config::default(); 2])
            .is_err()
    );
    assert_eq!(
        Registry::load(&mut gpio_interrupt, riscv_gpio)
            .unwrap()
            .configs(),
        &pinned
    );
    assert_eq!(gpio_interrupt.data[arm_base as usize..], arm_snapshot);
    assert_eq!(gpio_interrupt.data[..riscv_base as usize], signed_snapshot);

    let development_snapshot = gpio_interrupt.data[riscv_base as usize..].to_vec();
    gpio_interrupt.interrupt_after = None;
    let mut reserved = open(gpio_interrupt, 0, riscv);
    reserved
        .install(&app_for(riscv.architecture(), 1, 8, 0x52), &mut work)
        .unwrap();
    assert_eq!(
        reserved.into_flash().data[riscv_base as usize..],
        development_snapshot
    );
}

#[test]
fn monotonic_store_rejects_rollback_and_conflicting_reinstall_after_reopen() {
    fn open(flash: Flash) -> Store<Flash> {
        Store::new_with_payload_offset(
            flash,
            0,
            REGION_LEN,
            |bytes| Package::parse(bytes),
            true,
            256,
        )
        .unwrap()
    }

    let mut flash = Flash::new();
    flash.program_page = Some(256);
    let mut scratch = [0; MAX_INSTALL];
    let mut store = open(flash);
    let original = app(1, 1, 0x11);
    let release = app(1, 2, 0x12);
    store.install(&original, &mut scratch).unwrap();
    let installed = store.install(&release, &mut scratch).unwrap();
    let mut flash = store.into_flash();
    // An identical reinstall may not write or erase at all.
    flash.interrupt_after = Some(0);
    let mut reopened = open(flash);
    assert_eq!(
        reopened.install(&original, &mut scratch),
        Err(Error::Rollback)
    );
    assert_eq!(
        reopened.install(&app(1, 2, 0x13), &mut scratch),
        Err(Error::Rollback)
    );
    assert_eq!(reopened.install(&release, &mut scratch), Ok(installed));
    assert_eq!(reopened.load(1, &mut scratch).unwrap().code[0], 0x12);
}

#[test]
fn large_erase_geometry_keeps_two_independent_journals() {
    const BANK: usize = 128 * 1024;
    fn open(flash: Flash<BANK>) -> Store<Flash<BANK>> {
        Store::new_with_flash_geometry(
            flash,
            0,
            (4 * BANK) as u32,
            |bytes| Package::parse(bytes),
            false,
            20,
        )
        .unwrap()
    }

    let mut store = open(Flash::new());
    let mut scratch = [0; MAX_INSTALL];
    store.install(&app(1, 1, 0x11), &mut scratch).unwrap();
    store.install(&app(2, 1, 0x21), &mut scratch).unwrap();
    store.install(&app(1, 2, 0x12), &mut scratch).unwrap();
    let mut flash = store.into_flash();
    for offset in [0, BANK, 2 * BANK] {
        assert_eq!(&flash.data[offset..offset + 4], b"NRS1");
    }
    assert!(flash.data[3 * BANK..].iter().all(|&byte| byte == 0xff));
    flash.interrupt_after = Some(BANK + 8);
    let mut store = open(flash);
    assert_eq!(
        store.install(&app(1, 3, 0x13), &mut scratch),
        Err(Error::Flash)
    );
    let mut reboot = open(store.into_flash());
    assert_eq!(reboot.load(1, &mut scratch).unwrap().code[0], 0x12);
    assert_eq!(reboot.load(2, &mut scratch).unwrap().code[0], 0x21);
}

#[test]
fn interrupted_deletion_never_revives_stale_bank_or_loses_unrelated_app() {
    let mut scratch = [0; MAX_INSTALL];
    let baseline = seeded(&mut scratch);
    for boundary in 0..=4096 + 20 {
        let mut flash = baseline.clone();
        flash.interrupt_after = Some(boundary);
        let mut store = opened(flash);
        let result = store.remove(1, &mut scratch);
        let mut reboot = opened(store.into_flash());
        match reboot.load(1, &mut scratch) {
            Ok(app) => {
                assert!(result.is_err());
                assert_eq!((app.metadata.version, app.code[0]), (2, 0x12));
            }
            Err(error) => assert_eq!(error, Error::Missing),
        }
        assert_eq!(reboot.load(2, &mut scratch).unwrap().code[0], 0x21);
    }
}

#[test]
fn invalid_package_no_space_and_reuse() {
    let mut scratch = [0; MAX_INSTALL];
    let mut store = opened(seeded(&mut scratch));
    let mut invalid = app(1, 3, 0x13);
    invalid[48] ^= 0x40;
    assert!(matches!(
        store.install(&invalid, &mut scratch),
        Err(Error::InvalidPackage(_))
    ));
    assert_eq!(
        store.install(&app(3, 1, 0x31), &mut scratch),
        Err(Error::Full)
    );
    assert_eq!(store.load(1, &mut scratch).unwrap().metadata.version, 2);
    store.remove(1, &mut scratch).unwrap();
    store.install(&app(3, 1, 0x31), &mut scratch).unwrap();
    let mut reboot = opened(store.into_flash());
    assert_eq!(
        reboot
            .list(&mut scratch)
            .unwrap()
            .map(|app| app.unwrap().id),
        [3, 2]
    );
}

#[test]
fn package_target_and_entry_are_validated() {
    let mut other = app(1, 1, 3);
    other[4] = 2;
    let checksum = crc32(&other[..44]);
    other[44..48].copy_from_slice(&checksum.to_le_bytes());
    assert!(Package::parse(&other).is_err());
    let mut entry = app(1, 1, 3);
    entry[18] = 3;
    let checksum = crc32(&entry[..44]);
    entry[44..48].copy_from_slice(&checksum.to_le_bytes());
    assert!(Package::parse(&entry).is_err());

    let mut xtensa = app(1, 1, 3);
    xtensa[4..6].copy_from_slice(&ARCH_ESP32_XTENSA.to_le_bytes());
    let checksum = crc32(&xtensa[..44]);
    xtensa[44..48].copy_from_slice(&checksum.to_le_bytes());
    assert!(Package::parse_for(&xtensa, nrios_core::package::Target::Esp32Xtensa).is_ok());
    xtensa[18] = 2;
    let checksum = crc32(&xtensa[..44]);
    xtensa[44..48].copy_from_slice(&checksum.to_le_bytes());
    assert!(Package::parse_for(&xtensa, nrios_core::package::Target::Esp32Xtensa).is_err());
}

#[test]
fn decoder_checks_crc_bounds_and_recovers_after_bad_frame() {
    let mut output = [0; encoded_capacity(MAX_RESPONSE)];
    let frame = encode_response(5, 0x7d7e, b"\x7e\x7d\x00", &mut output);
    let mut corrupt = frame.to_vec();
    corrupt[1] ^= 0x40;
    let mut decoder = Decoder::new();
    for byte in corrupt.into_iter().chain([0x33; MAX_INSTALL + 20]) {
        assert!(decoder.push(byte).is_none());
    }
    let mut result = None;
    for &byte in frame {
        if let Some(decoded) = decoder.push(byte) {
            result = Some((decoded.operation, decoded.request, decoded.payload.to_vec()));
        }
    }
    assert_eq!(result, Some((0x85, 0x7d7e, b"\x7e\x7d\x00".to_vec())));
}

#[test]
fn gpio_configuration_recovers_cleanly_from_interrupted_flash_writes() {
    use nrios_core::gpio::{Config, Mode, Pull, Registry};
    let mut flash: Flash = Flash::new();
    let mut registry = Registry::load(&mut flash, 0).unwrap();
    let output = Config {
        mode: Mode::Output,
        initial_high: true,
        pull: Pull::Floating,
    };
    let input = Config {
        mode: Mode::Input,
        initial_high: false,
        pull: Pull::Up,
    };
    let a = [output, Config::default()];
    let b = [output, input];
    let c = [Config::default(), input];
    registry.save(&mut flash, 0, a).unwrap();
    registry.save(&mut flash, 0, b).unwrap();
    for boundary in 0..=4096 + 20 {
        let mut interrupted = flash.clone();
        interrupted.interrupt_after = Some(boundary);
        let mut loaded = Registry::load(&mut interrupted, 0).unwrap();
        let saved = loaded.save(&mut interrupted, 0, c);
        let rebooted = Registry::load(&mut interrupted, 0).unwrap();
        assert!(rebooted.configs() == &b || rebooted.configs() == &c);
        if saved.is_ok() {
            assert_eq!(rebooted.configs(), &c);
        }
    }
}
