use nrios_core::package::{Error, Package};

pub const SIGNED: bool = cfg!(feature = "signed-apps");

#[cfg(not(feature = "signed-apps"))]
pub fn parse(bytes: &[u8]) -> Result<Package<'_>, Error> {
    Package::parse_for(bytes, crate::TARGET)
}

#[cfg(feature = "signed-apps")]
pub fn parse(bytes: &[u8]) -> Result<Package<'_>, Error> {
    use ed25519_dalek::{Signature, VerifyingKey};

    let (signature, body) = nrios_core::package::signed_parts(bytes).ok_or(Error::Signature)?;
    let package = Package::parse_for(body, crate::TARGET)?;
    let key = VerifyingKey::from_bytes(&PUBLIC_KEY).map_err(|_| Error::Signature)?;
    key.verify_strict(body, &Signature::from_bytes(signature))
        .map_err(|_| Error::Signature)?;
    Ok(package)
}

#[cfg(feature = "signed-apps")]
const PUBLIC_KEY: [u8; 32] = {
    const fn hex(byte: u8) -> u8 {
        match byte {
            b'0'..=b'9' => byte - b'0',
            b'a'..=b'f' => byte - b'a' + 10,
            b'A'..=b'F' => byte - b'A' + 10,
            _ => panic!("invalid public key"),
        }
    }

    let text = env!("NRIOS_ED25519_PUBKEY_HEX").as_bytes();
    assert!(
        text.len() == 64,
        "Ed25519 public key must have exactly 64 hex digits"
    );
    let mut key = [0; 32];
    let mut i = 0;
    while i < 32 {
        key[i] = (hex(text[2 * i]) << 4) | hex(text[2 * i + 1]);
        i += 1;
    }
    key
};
