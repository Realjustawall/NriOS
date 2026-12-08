use nrios_core::ecm::{
    Boot, DEBUG_DISABLE_FUSE, DEBUG_OVERRIDE_SET, Report, SECURE_BOOT_FUSE, Source,
};

#[test]
fn hardware_reports_keep_clear_and_unknown_distinct() {
    let mut report = Report::new(Source::Rp2350);
    report.record(SECURE_BOOT_FUSE, true);
    report.record(DEBUG_DISABLE_FUSE, false);
    report.boot = Some(Boot::Normal);
    report.chained = Some(false);
    let bytes = report.encode();
    assert_eq!(bytes, [1, 1, 5, 0, 1, 0, 1, 1]);
    let parsed = Report::decode(&bytes).unwrap();
    assert_eq!(parsed, report);
    assert_eq!(parsed.flag(DEBUG_DISABLE_FUSE), Some(false));
    assert_eq!(parsed.flag(DEBUG_OVERRIDE_SET), None);
}

#[test]
fn reject_claims_with_unavailable_or_malformed_hardware_observations() {
    assert_eq!(
        Report::new(Source::An505).encode(),
        [1, 2, 0, 0, 0, 0, 0, 0]
    );
    for invalid in [
        [1, 2, 1, 0, 1, 0, 0, 0], // Emulator cannot report fuse state.
        [1, 2, 0, 0, 0, 0, 1, 0], // Emulator cannot report boot source.
        [1, 1, 0, 0, 1, 0, 0, 0], // Flag value is set without an observation.
        [1, 1, 0, 1, 0, 0, 0, 0], // Reserved flag.
        [1, 1, 0, 0, 0, 0, 6, 0], // Reserved boot source.
        [1, 1, 0, 0, 0, 0, 0, 3], // Reserved chained value.
        [2, 1, 0, 0, 0, 0, 0, 0], // Unknown report version.
        [1, 3, 1, 0, 0, 0, 0, 0], // AVR report cannot describe RP2350 secure boot.
        [1, 6, 0, 0, 0, 0, 1, 0], // AVR does not report a boot mode.
    ] {
        assert_eq!(Report::decode(&invalid), None);
    }
}

#[test]
fn avr_sources_share_flags_without_claiming_rp2350_state() {
    use nrios_core::ecm::{AVR_BOOTRST, AVR_SPIEN};
    for source in [Source::AvrNano, Source::AvrMega, Source::AvrNanoFixture, Source::AvrMegaFixture] {
        let mut report = Report::new(source);
        report.record(AVR_BOOTRST, false);
        report.record(AVR_SPIEN, true);
        let decoded = Report::decode(&report.encode()).unwrap();
        assert_eq!(decoded, report);
        assert_eq!(decoded.flag(SECURE_BOOT_FUSE), None);
        assert_eq!(decoded.flag(AVR_BOOTRST), Some(false));
    }
}

#[test]
fn esp_efuse_flags_are_source_scoped() {
    use nrios_core::ecm::{ESP_FLASH_ENCRYPTION, ESP_SOFT_JTAG_DISABLE, ESP_USB_JTAG_DISABLE};
    let classic = [1, 7, 0x85, 0, 0x81, 0, 0, 0];
    let report = Report::decode(&classic).unwrap();
    assert_eq!(report.source, Source::Esp32Efuse);
    assert_eq!(report.flag(SECURE_BOOT_FUSE), Some(true));
    assert_eq!(report.flag(ESP_FLASH_ENCRYPTION), Some(true));
    assert_eq!(report.flag(DEBUG_DISABLE_FUSE), Some(false));
    assert_eq!(report.flag(ESP_USB_JTAG_DISABLE), None);

    for source in [
        Source::Esp32S3Efuse,
        Source::Esp32C3Efuse,
        Source::Esp32C6Efuse,
    ] {
        let bytes = [1, source as u8, 0x85, 3, 4, 2, 0, 0];
        let report = Report::decode(&bytes).unwrap();
        assert_eq!(report.source, source);
        assert_eq!(report.flag(DEBUG_DISABLE_FUSE), Some(true));
        assert_eq!(report.flag(ESP_USB_JTAG_DISABLE), Some(false));
        assert_eq!(report.flag(ESP_SOFT_JTAG_DISABLE), Some(true));
        assert_eq!(report.boot, None);
        assert_eq!(report.chained, None);
        assert_eq!(Report::decode(&[1, source as u8, 0, 0, 0, 0, 1, 0]), None);
    }
    assert_eq!(Report::decode(&[1, 7, 0, 1, 0, 0, 0, 0]), None);
}

#[test]
fn rp2350_chained_bit_does_not_change_boot_type() {
    use nrios_core::ecm::rp2350_boot_type;

    assert_eq!(rp2350_boot_type(0x00), (Some(Boot::Normal), false));
    assert_eq!(rp2350_boot_type(0x80), (Some(Boot::Normal), true));
    assert_eq!(rp2350_boot_type(0x8d), (Some(Boot::PcSp), true));
    assert_eq!(rp2350_boot_type(0x87), (None, true));
}

#[test]
fn stm32_option_byte_reports_decode_read_protection_and_journal_sectors() {
    use nrios_core::ecm::{
        STM32_APP_FLASH_WRITE_PROTECTION as WRITE, STM32_PERMANENT_READ_PROTECTION as LEVEL2,
        STM32_READ_PROTECTION as READ, stm32f100_options, stm32f405_options,
    };

    let f100 = stm32f100_options(2, u32::MAX ^ (1 << 19));
    assert_eq!(f100.encode(), [1, 11, 0x80, 2, 0x80, 2, 0, 0]);
    assert_eq!(stm32f100_options(0, u32::MAX ^ (1 << 20)).flag(WRITE), Some(false));
    assert_eq!(stm32f100_options(3, 0), Report::new(Source::Stm32F100Options));
    assert_eq!(f100.flag(LEVEL2), None);
    assert_eq!(Report::decode(&f100.encode()), Some(f100));

    for (rdp, expected_read, expected_level2) in [(0xaa, false, false), (0, true, false), (0xcc, true, true)] {
        let f405 = stm32f405_options((0xfff << 16) | rdp << 8);
        assert_eq!(f405.flag(READ), Some(expected_read));
        assert_eq!(f405.flag(LEVEL2), Some(expected_level2));
        assert_eq!(f405.flag(WRITE), Some(false));
        assert_eq!(Report::decode(&f405.encode()), Some(f405));
    }
    for sector in [7, 8, 11] {
        let f405 = stm32f405_options(((0xfff ^ (1 << sector)) << 16) | (0xaa << 8));
        assert_eq!(f405.flag(WRITE), Some(sector >= 8));
    }
    assert_eq!(Report::decode(&[1, 11, 0, 1, 0, 1, 0, 0]), None);
    assert_eq!(Report::decode(&[1, 13, 0, 1, 0, 1, 0, 0]), None);
    assert_eq!(Report::decode(&[1, 14, 1, 0, 1, 0, 0, 0]), None);
    let fixture = Report::decode(&[1, 14, 0, 2, 0, 2, 0, 0]).unwrap();
    assert_eq!(fixture.flag(WRITE), Some(true));
}
