use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use nrios_core::package::Target;
use sha2::{Digest, Sha256};

const IMAGE_BYTES: usize = 4 * 1024 * 1024;
const TABLE_AT: usize = 0x8000;
const TABLE_END: usize = 0x9000;
const APP_AT: usize = 0x10000;
const APP_END: usize = 0x110000;
// SHA-256 of the entire canonical 4 KiB sector built from firmware/partitions.csv
// by the current espflash recipe, including its validated MD5 row and FF padding.
// Only this fixed NriOS layout is planned; there is no generic ESP partition parser.
const LEGACY_TABLE_SHA: &str = "944cfd2a3c6a07348dc226000d852123258f7159019596d4a11a85e346deb31d";
const DATA_TABLE_SHA: &str = "408402d577ae252a6b5f4ff697713649ffffffd4f7f18b29c325d826996b1ff0";

#[derive(Clone, Debug)]
pub struct Observation {
    pub target: Target,
    pub source: String,
    pub flash: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Region {
    pub name: &'static str,
    pub offset: usize,
    pub end: usize,
}

const LAYOUT: [Region; 7] = [
    Region {
        name: "Bootloader area",
        offset: 0,
        end: TABLE_AT,
    },
    Region {
        name: "Partition table",
        offset: TABLE_AT,
        end: TABLE_END,
    },
    Region {
        name: "factory",
        offset: APP_AT,
        end: APP_END,
    },
    Region {
        name: "nrios-apps",
        offset: APP_END,
        end: 0x114000,
    },
    Region {
        name: "nrios-gpio",
        offset: 0x114000,
        end: 0x116000,
    },
    Region {
        name: "nrios-boot",
        offset: 0x116000,
        end: 0x118000,
    },
    Region {
        name: "nrios-module",
        offset: 0x118000,
        end: 0x11a000,
    },
];

pub struct Plan {
    pub path: PathBuf,
    pub target: Target,
    pub observation: Option<Observation>,
    pub sha256: String,
    pub bootloader_bytes: usize,
    pub firmware_bytes: usize,
    pub data_region: bool,
}

pub fn supported(target: Target) -> bool {
    matches!(target, Target::Esp32C3 | Target::Esp32C6)
}

fn chip(target: Target) -> Result<u16, String> {
    match target {
        Target::Esp32C3 => Ok(5),
        Target::Esp32C6 => Ok(13),
        _ => Err("Image preflight supports the NriOS ESP32-C3/C6 merged images only".into()),
    }
}

fn app_image(bytes: &[u8], chip: u16) -> Result<usize, String> {
    let invalid = "Invalid ESP segment range or image footer";
    if bytes.len() < 24
        || bytes[0] != 0xe9
        || !(1..=16).contains(&bytes[1])
        || bytes[3] >> 4 != 2
        || bytes[23] != 1
        || u32::from_le_bytes(bytes[4..8].try_into().unwrap()) == 0
    {
        return Err("Not a 4 MiB ESP image with an appended integrity digest".into());
    }
    if u16::from_le_bytes([bytes[12], bytes[13]]) != chip {
        return Err("ESP image chip ID does not match the selected target".into());
    }
    let mut at = 24usize;
    let mut checksum = 0xef;
    for _ in 0..bytes[1] {
        let header = bytes.get(at..at + 8).ok_or(invalid)?;
        let len = u32::from_le_bytes(header[4..8].try_into().unwrap()) as usize;
        at += 8;
        let end = at.checked_add(len).ok_or(invalid)?;
        let data = bytes.get(at..end).ok_or(invalid)?;
        checksum = data
            .iter()
            .fold(checksum, |before, current| before ^ current);
        at = end;
    }
    let footer = at | 15;
    if bytes.get(footer) != Some(&checksum) {
        return Err("ESP segment checksum mismatch".into());
    }
    let content_end = footer + 1;
    let image_end = content_end + 32;
    let stored = bytes.get(content_end..image_end).ok_or(invalid)?;
    if &Sha256::digest(&bytes[..content_end])[..] != stored {
        return Err("ESP image digest mismatch".into());
    }
    if bytes[image_end..].iter().any(|byte| *byte != 0xff) {
        return Err("Found unexpected data after an ESP image".into());
    }
    Ok(image_end)
}

pub fn inspect(
    path: &Path,
    target: Target,
    observation: Option<Observation>,
) -> Result<Plan, String> {
    let id = chip(target)?;
    if let Some(observation) = &observation {
        if observation.target != target {
            return Err("Selected image target conflicts with the last detected target".into());
        }
        if observation
            .flash
            .is_some_and(|size| (size as usize) < IMAGE_BYTES)
        {
            return Err("Reported flash capacity is smaller than the merged image".into());
        }
    }
    if !path.is_file() {
        return Err("Choose an existing merged firmware image file".into());
    }
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|file| file.take((IMAGE_BYTES + 1) as u64).read_to_end(&mut bytes))
        .map_err(|error| error.to_string())?;
    if bytes.len() != IMAGE_BYTES {
        return Err("Expected exactly 4 MiB for the merged NriOS image".into());
    }
    let table_sha = format!("{:x}", Sha256::digest(&bytes[TABLE_AT..TABLE_END]));
    let data_region = match table_sha.as_str() {
        LEGACY_TABLE_SHA => false,
        DATA_TABLE_SHA => true,
        _ => {
            return Err(
                "Partition table does not match the canonical NriOS ESP32-C3/C6 layouts".into(),
            );
        }
    };
    if bytes[TABLE_END..APP_AT]
        .iter()
        .chain(&bytes[APP_END..])
        .any(|b| *b != 0xff)
    {
        return Err(
            "Unexpected data outside the bootloader, partition table, or factory image".into(),
        );
    }
    let bootloader_bytes =
        app_image(&bytes[..TABLE_AT], id).map_err(|e| format!("Bootloader: {e}"))?;
    let firmware_bytes =
        app_image(&bytes[APP_AT..APP_END], id).map_err(|e| format!("Factory image: {e}"))?;
    Ok(Plan {
        path: path.to_owned(),
        target,
        observation,
        sha256: format!("{:x}", Sha256::digest(&bytes)),
        bootloader_bytes,
        firmware_bytes,
        data_region,
    })
}

impl Plan {
    pub fn lines(&self) -> Vec<String> {
        let mut lines = vec![
            format!("Read-only first-install preview · {}", self.target.label()),
            format!("Image: {}", self.path.display()),
            format!("SHA-256: {}", self.sha256),
            format!(
                "Verified image structure: {} B bootloader, {} B factory",
                self.bootloader_bytes, self.firmware_bytes
            ),
        ];
        lines.push(match &self.observation {
            Some(info) => format!(
                "Target evidence: {} · {}",
                info.source,
                info.flash
                    .map_or("flash capacity not checked".into(), |n| format!(
                        "{n} B flash reported"
                    ))
            ),
            None => "Target evidence: selected manually; connected hardware not verified".into(),
        });
        lines.extend(LAYOUT.iter().map(|region| {
            format!(
                "0x{:06x}–0x{:06x}  {}",
                region.offset,
                region.end - 1,
                region.name
            )
        }));
        if self.data_region {
            lines.push("0x11a000–0x11bfff  nrios-data".into());
        }
        lines.extend([
            "A whole-image write from offset 0 would cover 0x000000–0x3fffff, including FF padding and existing application/configuration regions.".into(),
            "Existing board data, bootloader revisions, security/fuse state, image provenance and physical compatibility are not verified. Back up authorized data and verify the exact board before deployment.".into(),
            "No write, reset, erase, or deployment command was run by this preview.".into(),
        ]);
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn esp_image_checks_target_segments_xor_and_digest() {
        let mut bytes = vec![0; 23];
        bytes[0] = 0xe9;
        bytes[1] = 1;
        bytes[3] = 0x20;
        bytes[4] = 1;
        bytes[12] = 5;
        bytes.push(1);
        bytes.extend([0, 0, 0, 0, 4, 0, 0, 0, 1, 2, 3, 4]);
        bytes.resize(47, 0);
        bytes.push(0xef ^ 1 ^ 2 ^ 3 ^ 4);
        bytes.extend(Sha256::digest(&bytes));
        assert_eq!(app_image(&bytes, 5).unwrap(), 80);
        assert!(app_image(&bytes, 13).unwrap_err().contains("chip ID"));
        assert!(app_image(&bytes[..76], 5).is_err());
        let mut changed = bytes.clone();
        changed[33] ^= 1;
        assert!(app_image(&changed, 5).unwrap_err().contains("checksum"));
        let mut changed = bytes;
        changed[64] ^= 1;
        assert!(app_image(&changed, 5).unwrap_err().contains("digest"));
    }

    #[test]
    fn conflicting_target_and_too_small_reported_capacity_stop_preflight() {
        let path = Path::new("not read.bin");
        let observation = Observation {
            target: Target::Esp32C6,
            source: "fixture".into(),
            flash: None,
        };
        assert!(
            inspect(path, Target::Esp32C3, Some(observation.clone()))
                .err()
                .unwrap()
                .contains("detected target")
        );
        let observation = Observation {
            flash: Some(2 * 1024 * 1024),
            ..observation
        };
        assert!(
            inspect(path, Target::Esp32C6, Some(observation))
                .err()
                .unwrap()
                .contains("capacity")
        );
    }
}
