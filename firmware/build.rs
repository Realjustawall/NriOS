fn main() {
    println!("cargo:rustc-link-search={}", env!("CARGO_MANIFEST_DIR"));
    println!("cargo:rerun-if-changed=rwtext_hook.x");
    println!("cargo:rerun-if-changed=src/switch.S");
    println!("cargo:rerun-if-changed=src/p4_clic.S");
    println!("cargo:rustc-link-arg=-Tlinkall.x");
    println!("cargo:rerun-if-env-changed=NRIOS_ED25519_PUBKEY_HEX");
    if std::env::var_os("CARGO_FEATURE_SIGNED_APPS").is_some() {
        let key = std::env::var("NRIOS_ED25519_PUBKEY_HEX")
            .expect("signed-apps requires a provisioned 32-byte Ed25519 public key");
        assert!(
            key.len() == 64 && key.bytes().all(|byte| byte.is_ascii_hexdigit()),
            "NRIOS_ED25519_PUBKEY_HEX must contain exactly 64 hexadecimal digits"
        );
        println!("cargo:rustc-env=NRIOS_ED25519_PUBKEY_HEX={key}");
    }
}
