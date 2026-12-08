pub const FLASH_LEN: u32 = 4 * 1024 * 1024;
pub const JOURNAL_LEN: u32 = nrios_core::store::REGION_LEN + nrios_core::gpio::REGION_LEN;
pub const HAZARD3_SIGNED_OFFSET: u32 = FLASH_LEN - 2 * JOURNAL_LEN - nrios_core::store::REGION_LEN;

pub const fn journal_offset(riscv: bool) -> u32 {
    FLASH_LEN - if riscv { 2 * JOURNAL_LEN } else { JOURNAL_LEN }
}
