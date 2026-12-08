//! Full-duplex Motorola SPI over GPIO with a bounded, caller-supplied delay.

pub trait Lines {
    fn select(&mut self, selected: bool);
    fn clock(&mut self, high: bool);
    fn send(&mut self, high: bool);
    fn receive(&mut self) -> bool;
    fn half_period(&mut self) -> Result<(), u8>;
}

pub fn exchange(lines: &mut impl Lines, mode: u8, tx: &[u8], rx: &mut [u8]) -> Result<(), u8> {
    let idle_high = mode & 2 != 0;
    lines.clock(idle_high);
    lines.select(true);
    let result = transfer(lines, idle_high, mode & 1 != 0, tx, rx);
    lines.select(false);
    lines.clock(idle_high);
    lines.send(false);
    result
}

fn transfer(
    lines: &mut impl Lines,
    idle_high: bool,
    trailing_edge_sample: bool,
    tx: &[u8],
    rx: &mut [u8],
) -> Result<(), u8> {
    lines.half_period()?;
    for (&sent, received) in tx.iter().zip(rx) {
        let mut value = 0;
        for bit in (0..8).rev() {
            let high = sent & (1 << bit) != 0;
            if trailing_edge_sample {
                lines.clock(!idle_high);
                lines.send(high);
                lines.half_period()?;
                lines.clock(idle_high);
                lines.half_period()?;
                value = (value << 1) | u8::from(lines.receive());
            } else {
                lines.send(high);
                lines.half_period()?;
                lines.clock(!idle_high);
                lines.half_period()?;
                value = (value << 1) | u8::from(lines.receive());
                lines.clock(idle_high);
            }
        }
        *received = value;
    }
    lines.half_period()
}
