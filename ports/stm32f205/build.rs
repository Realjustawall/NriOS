fn main() {
    println!("cargo:rustc-check-cfg=cfg(nrios_stm32)");
    println!("cargo:rustc-check-cfg=cfg(nrios_armv8m)");
    println!("cargo:rustc-check-cfg=cfg(feature, values(\"protected-mpu\"))");
    println!("cargo:rustc-cfg=nrios_stm32");
    println!("cargo:rustc-link-search={}", env!("CARGO_MANIFEST_DIR"));
    println!("cargo:rustc-link-arg=-Tlink.x");
    println!("cargo:rerun-if-changed=memory.x");
    println!("cargo:rerun-if-changed=device.x");
}
