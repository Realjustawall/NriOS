fn main() {
    println!("cargo:rustc-check-cfg=cfg(nrios_stm32)");
    println!("cargo:rustc-check-cfg=cfg(nrios_armv8m)");
    println!("cargo:rustc-cfg=nrios_armv8m");
    let directory = if cfg!(feature = "hazard3-board") {
        "hazard3"
    } else if cfg!(feature = "rv-virt") {
        "rv-virt"
    } else if cfg!(feature = "mps2") {
        "qemu"
    } else {
        "pico2"
    };
    println!(
        "cargo:rustc-link-search={}/{directory}",
        env!("CARGO_MANIFEST_DIR")
    );
    if cfg!(feature = "rv32") {
        println!("cargo:rustc-link-search={}", env!("CARGO_MANIFEST_DIR"));
        // Signed verification reaches about 11 KiB in QEMU. Leave space
        // for persistent repository buffers and calls into the board ROM.
        let stack_size = if cfg!(feature = "signed-apps") {
            24_576
        } else {
            8_192
        };
        println!("cargo:rustc-link-arg=--defsym=_hart_stack_size={stack_size}");
        println!("cargo:rustc-link-arg=-Tmemory.x");
        println!("cargo:rerun-if-changed=native.x");
    }
    println!("cargo:rustc-link-arg=-Tlink.x");
    if cfg!(feature = "hazard3-board") {
        println!("cargo:rustc-link-arg=-Tdevice.x");
    }
    println!("cargo:rerun-if-changed={directory}/memory.x");
}
