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

#[test]
fn boot_selection_ignores_every_interrupted_second_commit() {
    use nrios_core::autostart::{Registry, Rule};
    use nrios_core::store::Identity;
    let a = Identity {
        app_id: 1,
        generation: 1,
        tag: 123,
    };
    let b = Identity {
        app_id: 2,
        generation: 1,
        tag: 321,
    };
    let ra = Rule { identity: a, retries: 1 };
    let rb = Rule { identity: b, retries: 3 };
    let mut flash = Flash::<4096>::new();
    let mut registry = Registry::load(&mut flash, 0).unwrap();
    assert_eq!(registry.selected([Some(a), Some(b)]), [None, None]);
    registry.save(&mut flash, 0, [Some(ra), None]).unwrap();
    for at in 0..4096 + 44 {
        let mut torn = flash.clone();
        let mut registry = Registry::load(&mut torn, 0).unwrap();
        torn.interrupt_after = Some(at);
        assert!(registry.save(&mut torn, 0, [None, Some(rb)]).is_err());
        let registry = Registry::load(&mut torn, 0).unwrap();
        let selection = registry.selected([Some(a), Some(b)]);
        assert!(
            selection == [Some(ra), None] || selection == [None, Some(rb)],
            "cutoff {at}: {selection:?}"
        );
    }
}

#[test]
fn autostart_identity_cannot_follow_update_or_reinstall() {
    let mut scratch = [0; MAX_INSTALL];
    let mut journal = Store::new(Flash::<4096>::new(), 0, REGION_LEN).unwrap();
    let a = app(1, 1, 123);
    journal.install(&a, &mut scratch).unwrap();
    let first = journal.identities(&mut scratch).unwrap();
    assert_eq!(first[0].unwrap().app_id, 1);
    let mut flash = Flash::<4096>::new();
    let mut registry = nrios_core::autostart::Registry::load(&mut flash, 0).unwrap();
    registry.save(&mut flash, 0, first.map(|identity| identity.map(|identity| nrios_core::autostart::Rule { identity, retries: 2 }))).unwrap();
    journal.install(&app(1, 2, 1), &mut scratch).unwrap();
    assert_eq!(
        registry.selected(journal.identities(&mut scratch).unwrap()),
        [None, None]
    );
    journal.remove(1, &mut scratch).unwrap();
    journal.install(&a, &mut scratch).unwrap();
    let current = journal.identities(&mut scratch).unwrap();
    assert_ne!(first, current);
    assert_eq!(registry.selected(current), [None, None]);
}

#[test]
fn legacy_boot_selection_upgrades_without_granting_retries() {
    use nrios_core::autostart::{Registry, Rule};
    use nrios_core::store::Identity;
    let id = Identity { app_id: 7, generation: 1, tag: 123 };
    let mut flash = Flash::<4096>::new();
    let mut legacy = [0; 36];
    legacy[..4].copy_from_slice(b"NRB1");
    legacy[4..8].copy_from_slice(&5u32.to_le_bytes());
    legacy[8..12].copy_from_slice(&id.app_id.to_le_bytes());
    legacy[12..16].copy_from_slice(&id.generation.to_le_bytes());
    legacy[16..20].copy_from_slice(&id.tag.to_le_bytes());
    let crc = nrios_core::crc32(&legacy[..32]);
    legacy[32..36].copy_from_slice(&crc.to_le_bytes());
    flash.write(0, &legacy).unwrap();
    let mut registry = Registry::load(&mut flash, 0).unwrap();
    assert_eq!(registry.selected([Some(id), None]), [Some(Rule { identity: id, retries: 0 }), None]);
    assert!(registry.save(&mut flash, 0, [Some(Rule { identity: id, retries: 4 }), None]).is_err());
    let rule = Rule { identity: id, retries: 3 };
    registry.save(&mut flash, 0, [Some(rule), None]).unwrap();
    let registry = Registry::load(&mut flash, 0).unwrap();
    assert_eq!(registry.selected([Some(id), None]), [Some(rule), None]);
}

#[test]
fn managed_module_preferences_survive_every_interrupted_second_commit() {
    use nrios_core::module_settings::{Registry, Settings};
    let mut flash = Flash::<4096>::new();
    let mut registry = Registry::load(&mut flash, 0).unwrap();
    let before = Settings::decode([1, 0x77, 0x3c]).unwrap();
    let after = Settings::decode([2, 0x76, 0x3d]).unwrap();
    assert_eq!(registry.settings.bytes(), [3, 0x76, 0x3c]);
    assert!(Settings::decode([4, 0x77, 0x3c]).is_none());
    assert!(Settings::decode([0, 0x75, 0x3c]).is_none());
    registry.save(&mut flash, 0, before).unwrap();
    registry.save(&mut flash, 0, before).unwrap();
    assert_eq!(registry.generation, 1);
    for cut in 0..4096 + 16 {
        let mut torn = flash.clone();
        let mut registry = Registry::load(&mut torn, 0).unwrap();
        torn.interrupt_after = Some(cut);
        assert!(registry.save(&mut torn, 0, after).is_err());
        let registry = Registry::load(&mut torn, 0).unwrap();
        assert!(
            registry.settings == before || registry.settings == after,
            "cut {cut}"
        );
    }
}

#[test]
fn relabel_is_revision_checked_and_interrupted_writes_preserve_peer() {
    let a = app(1, 1, 123);
    let b = app(2, 1, 222);
    let mut store = opened(Flash::<4096>::new());
    let mut scratch = [0; MAX_INSTALL];
    let mut replacement = [0; MAX_INSTALL];
    store.install(&a, &mut scratch).unwrap();
    store.install(&b, &mut scratch).unwrap();
    let (token, metadata) = store.revision(1, &mut scratch).unwrap();
    let invalid = store.rename_unsigned(token, b"    ", &mut scratch, &mut replacement);
    assert_eq!(invalid, Err(Error::InvalidPackage(nrios_core::package::Error::Invalid)));
    let same = &metadata.name[..metadata.name.iter().position(|byte| *byte == 0).unwrap_or(16)];
    assert_eq!(store.rename_unsigned(token, same, &mut scratch, &mut replacement).unwrap(), Some(metadata));
    assert_eq!(store.revision(1, &mut scratch).unwrap().0, token);
    let baseline = store.into_flash();
    for cut in 0..=4096 + a.len() + 20 {
        let mut flash = baseline.clone();
        flash.interrupt_after = Some(cut);
        let mut store = opened(flash);
        let write = store.rename_unsigned(token, b"New label", &mut scratch, &mut replacement);
        let mut reboot = opened(store.into_flash());
        let installed = reboot.load(1, &mut scratch).unwrap();
        let name = &installed.metadata.name;
        assert!(name == &metadata.name || &name[..9] == b"New label", "cutoff {cut}");
        if write.is_ok() {
            assert_eq!(&name[..9], b"New label");
            assert!(reboot.rename_unsigned(token, b"Stale", &mut scratch, &mut replacement).unwrap().is_none());
        }
        let installed = reboot.load(1, &mut scratch).unwrap();
        assert_eq!(installed.code, &a[48..]);
        assert_eq!(installed.metadata.version, metadata.version);
        assert_eq!(reboot.load(2, &mut scratch).unwrap().as_bytes(), b);
    }
}

#[test]
fn application_words_are_revision_scoped_and_write_attempts_are_bounded() {
    use nrios_core::app_data::{Error, Registry, WRITES_PER_SLOT_PER_BOOT};
    use nrios_core::store::Identity;
    let a = Identity { app_id: 1, generation: 1, tag: 3 };
    let b = Identity { app_id: 2, generation: 1, tag: 8 };
    let replaced = Identity { generation: 2, ..a };
    let mut flash = Flash::<4096>::new();
    let mut data = Registry::load(&mut flash, 0).unwrap();
    data.write(&mut flash, 0, 0, a, 0, Some(0)).unwrap();
    assert_eq!(data.read(0, a, 0), Ok(Some(0)));
    assert_eq!(data.read(0, replaced, 0), Ok(None));
    assert_eq!(data.read(1, a, 0), Ok(None));
    assert_eq!(data.read(0, b, 0), Ok(None));
    assert_eq!(data.read(0, a, 4), Err(Error::Invalid));
    data.write(&mut flash, 0, 1, b, 0, Some(22)).unwrap();
    let after_write = flash.data.clone();
    for _ in 0..10 {
        data.write(&mut flash, 0, 0, a, 0, Some(0)).unwrap();
        data.write(&mut flash, 0, 0, a, 1, None).unwrap();
    }
    assert_eq!(flash.data, after_write);
    for value in 1..WRITES_PER_SLOT_PER_BOOT {
        data.write(&mut flash, 0, 0, a, 0, Some(value.into())).unwrap();
    }
    assert_eq!(data.write(&mut flash, 0, 0, a, 0, Some(99)), Err(Error::Quota));
    assert_eq!(data.write(&mut flash, 0, 0, replaced, 0, Some(99)), Err(Error::Quota));
    data.write(&mut flash, 0, 1, b, 0, Some(23)).unwrap();
    let mut reboot = Registry::load(&mut flash, 0).unwrap();
    assert_eq!(reboot.read(0, a, 0), Ok(Some(3)));
    reboot.write(&mut flash, 0, 0, replaced, 1, Some(12)).unwrap();
    assert_eq!(reboot.read(0, a, 0), Ok(None));
    assert_eq!(reboot.read(0, replaced, 0), Ok(None));
    assert_eq!(reboot.read(0, replaced, 1), Ok(Some(12)));
    assert_eq!(reboot.read(1, b, 0), Ok(Some(23)));
}

#[test]
fn interrupted_application_data_commit_preserves_peer_and_charges_attempts() {
    use nrios_core::app_data::{Error, Registry};
    use nrios_core::store::Identity;
    let a = Identity { app_id: 1, generation: 1, tag: 61 };
    let b = Identity { app_id: 2, generation: 1, tag: 62 };
    let mut flash = Flash::<4096>::new();
    let mut data = Registry::load(&mut flash, 0).unwrap();
    data.write(&mut flash, 0, 0, a, 2, Some(100)).unwrap();
    data.write(&mut flash, 0, 1, b, 0, Some(200)).unwrap();
    for cut in 0..=(4096 + 76) {
        let mut torn = flash.clone();
        let mut data = Registry::load(&mut torn, 0).unwrap();
        torn.interrupt_after = Some(cut);
        let result = data.write(&mut torn, 0, 0, a, 2, Some(101));
        let reboot = Registry::load(&mut torn, 0).unwrap();
        let value = reboot.read(0, a, 2).unwrap();
        assert!(matches!(value, Some(100 | 101)), "cutoff {cut}: {value:?}");
        if result.is_ok() { assert_eq!(value, Some(101)); }
        assert_eq!(reboot.read(1, b, 0), Ok(Some(200)));
    }
    let mut data = Registry::load(&mut flash, 0).unwrap();
    for _ in 0..4 {
        flash.interrupt_after = Some(0);
        assert_eq!(data.write(&mut flash, 0, 0, a, 2, Some(999)), Err(Error::Io));
    }
    flash.interrupt_after = None;
    assert_eq!(data.write(&mut flash, 0, 0, a, 2, Some(999)), Err(Error::Quota));
    assert_eq!(data.read(0, a, 2), Ok(Some(100)));
    data.write(&mut flash, 0, 1, b, 0, None).unwrap();
    assert_eq!(Registry::load(&mut flash, 0).unwrap().read(1, b, 0), Ok(None));
}
