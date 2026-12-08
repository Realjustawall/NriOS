use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::Path;

use nrios_core::package::{ABI, MAX_PACKAGE, Package, Target};
use sha2::{Digest, Sha256};

use crate::device::{App, Client, Snapshot};

const VERSION: u16 = 1;
const HEADER: usize = 12;
const DIGEST: usize = 32;
const MAX_APPS: usize = 2;
const LIMIT: usize = HEADER + MAX_APPS * (2 + MAX_PACKAGE) + DIGEST;

#[derive(Debug)]
pub struct Backup {
    pub target: Target,
    entries: Vec<(App, Vec<u8>)>,
}

fn supported(target: Target) -> bool {
    matches!(target, Target::Esp32C3 | Target::Esp32C6)
}

fn package_app(payload: &[u8], target: Target) -> Result<App, String> {
    let m = Package::parse_for(payload, target)
        .map_err(|error| format!("Invalid native package: {error:?}"))?
        .metadata;
    let end = m
        .name
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(m.name.len());
    Ok(App {
        id: m.id,
        version: m.version,
        code_bytes: m.code_len,
        stack_bytes: m.stack,
        name: std::str::from_utf8(&m.name[..end])
            .map_err(|error| error.to_string())?
            .into(),
    })
}

trait AppReader {
    fn inventory(&mut self) -> Result<Vec<App>, String>;
    fn export(&mut self, id: u32) -> Result<Vec<u8>, String>;
}

impl AppReader for Client {
    fn inventory(&mut self) -> Result<Vec<App>, String> {
        self.apps()
    }
    fn export(&mut self, id: u32) -> Result<Vec<u8>, String> {
        self.export_package(id)
    }
}

fn inventory(reader: &mut impl AppReader) -> Result<Vec<App>, String> {
    let mut list = reader.inventory()?;
    list.sort_by_key(|app| app.id);
    if list.len() > MAX_APPS || list.windows(2).any(|pair| pair[0].id == pair[1].id) {
        return Err("Invalid installed-app inventory; no backup created".into());
    }
    Ok(list)
}

fn capture_exact(target: Target, reader: &mut impl AppReader) -> Result<Backup, String> {
    let initial = inventory(reader)?;
    if initial.is_empty() {
        return Err("No installed applications to back up".into());
    }
    let mut entries = Vec::new();
    for app in &initial {
        let bytes = reader.export(app.id)?;
        if package_app(&bytes, target)? != *app {
            return Err(
                "Installed metadata changed during backup; retry with a stable device".into(),
            );
        }
        entries.push((app.clone(), bytes));
    }
    // A second pass also detects replacement with different bytes when metadata
    // remains unchanged. This is a consistency check, not a transaction lock.
    for (app, bytes) in &entries {
        if reader.export(app.id)? != *bytes {
            return Err(
                "Installed package changed during backup; retry with a stable device".into(),
            );
        }
    }
    if inventory(reader)? != initial {
        return Err("Installed app list changed during backup; no backup created".into());
    }
    Ok(Backup { target, entries })
}

pub fn capture(client: &mut Client) -> Result<Backup, String> {
    let info = client.info()?;
    let target = info
        .target()
        .filter(|target| supported(*target))
        .ok_or("App-set backup is supported on ESP32-C3/C6 only")?;
    if info.slots == 0
        || !client.security()?.is_some_and(|policy| !policy.signed)
        || !client
            .kernel_capabilities()?
            .is_some_and(|caps| caps.can_export)
    {
        return Err("A development device with native-package export is required".into());
    }
    capture_exact(target, client)
}

impl Backup {
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        if !(HEADER + DIGEST..=LIMIT).contains(&bytes.len()) || &bytes[..4] != b"NRBK" {
            return Err("Not a bounded NriOS app backup".into());
        }
        let word = |at| u16::from_le_bytes([bytes[at], bytes[at + 1]]);
        if word(4) != VERSION || word(8) != ABI || bytes[11] != 0 {
            return Err("Unsupported backup version or native ABI".into());
        }
        let target = Target::from_architecture(word(6))
            .filter(|target| supported(*target))
            .ok_or("Unsupported backup target")?;
        let count = usize::from(bytes[10]);
        if !(1..=MAX_APPS).contains(&count) {
            return Err("Invalid backup app count".into());
        }
        let (body, digest) = bytes.split_at(bytes.len() - DIGEST);
        if &Sha256::digest(body)[..] != digest {
            return Err("Backup checksum mismatch".into());
        }
        let mut records = &body[HEADER..];
        let mut entries = Vec::with_capacity(count);
        for _ in 0..count {
            let prefix = records.get(..2).ok_or("Truncated backup record")?;
            let len = usize::from(u16::from_le_bytes([prefix[0], prefix[1]]));
            let payload = records.get(2..2 + len).ok_or("Truncated native package")?;
            let app = package_app(payload, target)?;
            if entries
                .last()
                .is_some_and(|(previous, _): &(App, Vec<u8>)| previous.id >= app.id)
            {
                return Err("Duplicate or unordered app ID in backup".into());
            }
            entries.push((app, payload.to_vec()));
            records = &records[2 + len..];
        }
        if !records.is_empty() {
            return Err("Unexpected trailing backup data".into());
        }
        Ok(Self { target, entries })
    }

    fn bytes(&self) -> Vec<u8> {
        let mut output = b"NRBK".to_vec();
        output.extend(VERSION.to_le_bytes());
        output.extend(self.target.architecture().to_le_bytes());
        output.extend(ABI.to_le_bytes());
        output.extend([self.entries.len() as u8, 0]);
        for (_, package) in &self.entries {
            output.extend((package.len() as u16).to_le_bytes());
            output.extend(package);
        }
        output.extend(Sha256::digest(&output));
        output
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        if !path.is_file() {
            return Err("Choose an existing backup file".into());
        }
        let mut bytes = Vec::new();
        File::open(path)
            .and_then(|file| file.take((LIMIT + 1) as u64).read_to_end(&mut bytes))
            .map_err(|error| error.to_string())?;
        Self::from_bytes(&bytes)
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        if path.extension().and_then(|ext| ext.to_str()) != Some("nrbk") {
            return Err("Choose a new .nrbk backup file".into());
        }
        write_new(path, &self.bytes())
    }

    pub fn extract(&self, destination: &Path) -> Result<(), String> {
        fs::create_dir(destination).map_err(|error| format!("Choose a new directory: {error}"))?;
        let mut completed = Vec::new();
        for (app, bytes) in &self.entries {
            let path = destination.join(format!("app-{}-v{}.nra", app.id, app.version));
            if let Err(error) = write_new(&path, bytes) {
                for written in &completed {
                    let _ = fs::remove_file(written);
                }
                let _ = fs::remove_dir(destination);
                return Err(error);
            }
            completed.push(path);
        }
        Ok(())
    }

    pub fn summary(&self) -> Vec<String> {
        let mut lines = vec![
            format!("Native-app backup · {} · ABI {ABI}", self.target.label()),
            "Contains native packages only; excludes source, settings and full-device flash."
                .into(),
        ];
        lines.extend(self.entries.iter().map(|(app, bytes)| {
            format!(
                "{} · ID {} · v{} · {} B code · {} B declared stack · SHA-256 {:x}",
                app.name,
                app.id,
                app.version,
                app.code_bytes,
                app.stack_bytes,
                Sha256::digest(bytes)
            )
        }));
        lines
    }

    pub fn restore_plan(&self, snapshot: &Snapshot) -> Result<Vec<String>, String> {
        if snapshot.info.target() != Some(self.target) {
            return Err("Destination target or ABI does not match the backup".into());
        }
        if snapshot.app_flash_locked()
            || snapshot.info.slots == 0
            || !snapshot.security.is_some_and(|policy| !policy.signed)
        {
            return Err(
                "Destination is locked, signed, or does not advertise application slots".into(),
            );
        }
        let installed = &snapshot.apps;
        if installed.len() > usize::from(snapshot.info.slots)
            || installed
                .iter()
                .enumerate()
                .any(|(i, app)| installed[..i].iter().any(|prior| prior.id == app.id))
        {
            return Err("Destination reports an inconsistent app inventory".into());
        }
        let mut free = usize::from(snapshot.info.slots) - installed.len();
        let mut lines =
            vec!["Read-only restore plan — no applications were installed or removed.".into()];
        for (app, _) in &self.entries {
            let state = if app.code_bytes > snapshot.info.code_bytes
                || app.stack_bytes > snapshot.info.stack_bytes
            {
                "exceeds destination code/stack limit".into()
            } else if let Some(existing) = installed.iter().find(|other| other.id == app.id) {
                format!(
                    "ID occupied by {} v{}; do not overwrite automatically",
                    existing.name, existing.version
                )
            } else if free == 0 {
                "no free slot".into()
            } else {
                free -= 1;
                "fits a currently free slot (no write performed)".into()
            };
            lines.push(format!(
                "ID {} · {} v{}: {state}",
                app.id, app.name, app.version
            ));
        }
        Ok(lines)
    }
}

fn write_new(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(path)
        .map_err(|error| format!("Cannot create {}: {error}", path.display()))?;
    let result = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    if let Err(error) = result {
        let _ = fs::remove_file(path);
        return Err(format!("Cannot write {}: {error}", path.display()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    fn package(id: u32, code: [u8; 4]) -> Vec<u8> {
        let mut bytes = vec![0; 48];
        bytes[..4].copy_from_slice(b"NRA1");
        bytes[4..6].copy_from_slice(&Target::Esp32C3.architecture().to_le_bytes());
        bytes[6..8].copy_from_slice(&ABI.to_le_bytes());
        bytes[8..12].copy_from_slice(&id.to_le_bytes());
        bytes[12..16].copy_from_slice(&1u32.to_le_bytes());
        bytes[16..18].copy_from_slice(&4u16.to_le_bytes());
        bytes[20..22].copy_from_slice(&128u16.to_le_bytes());
        bytes[24..27].copy_from_slice(b"App");
        bytes[40..44].copy_from_slice(&nrios_core::crc32(&code).to_le_bytes());
        let header_crc = nrios_core::crc32(&bytes[..44]);
        bytes[44..48].copy_from_slice(&header_crc.to_le_bytes());
        bytes.extend(code);
        bytes
    }

    struct Fixture {
        lists: VecDeque<Vec<App>>,
        payloads: VecDeque<Vec<u8>>,
    }

    impl AppReader for Fixture {
        fn inventory(&mut self) -> Result<Vec<App>, String> {
            Ok(self.lists.pop_front().unwrap())
        }
        fn export(&mut self, _id: u32) -> Result<Vec<u8>, String> {
            Ok(self.payloads.pop_front().unwrap())
        }
    }

    #[test]
    fn rejects_inventory_races_and_same_metadata_with_changed_bytes() {
        let target = Target::Esp32C3;
        let old = package(1, [1, 2, 3, 4]);
        let changed = package(1, [4, 3, 2, 1]);
        let app = package_app(&old, target).unwrap();
        assert_eq!(app, package_app(&changed, target).unwrap());
        let mut reader = Fixture {
            lists: [vec![app.clone()]].into(),
            payloads: [old.clone(), changed].into(),
        };
        assert!(
            capture_exact(target, &mut reader)
                .unwrap_err()
                .contains("package changed")
        );
        let mut reader = Fixture {
            lists: [vec![app], Vec::new()].into(),
            payloads: [old.clone(), old].into(),
        };
        assert!(
            capture_exact(target, &mut reader)
                .unwrap_err()
                .contains("list changed")
        );
    }

    #[test]
    fn round_trip_rejects_trailing_damage_wrong_arch_and_duplicate_app() {
        let target = Target::Esp32C3;
        let a = package(1, [1, 2, 3, 4]);
        let b = package(2, [4, 3, 2, 1]);
        let entries = vec![
            (package_app(&a, target).unwrap(), a),
            (package_app(&b, target).unwrap(), b),
        ];
        let snapshot = Backup { target, entries };
        let bytes = snapshot.bytes();
        assert_eq!(
            Backup::from_bytes(&bytes).unwrap().entries,
            snapshot.entries
        );
        assert!(Backup::from_bytes(&bytes[..bytes.len() - 1]).is_err());
        let mut damaged = bytes.clone();
        damaged[20] ^= 1;
        assert!(
            Backup::from_bytes(&damaged)
                .unwrap_err()
                .contains("checksum")
        );
        let mut wrong = bytes.clone();
        wrong[6..8].copy_from_slice(&Target::Esp32C6.architecture().to_le_bytes());
        let data_end = wrong.len() - DIGEST;
        let hash = Sha256::digest(&wrong[..data_end]);
        wrong[data_end..].copy_from_slice(&hash);
        assert!(
            Backup::from_bytes(&wrong)
                .unwrap_err()
                .contains("native package")
        );
        let dup = Backup {
            target,
            entries: vec![snapshot.entries[0].clone(), snapshot.entries[0].clone()],
        };
        assert!(
            Backup::from_bytes(&dup.bytes())
                .unwrap_err()
                .contains("Duplicate")
        );
    }
}
