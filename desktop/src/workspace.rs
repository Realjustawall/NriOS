use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use nrios_core::package::Target;
use serde::{Deserialize, Serialize};

use crate::{build::Spec, device::Snapshot};

const MAX_RECENT: usize = 12;
const FILE_LIMIT: u64 = 512 * 1024;
static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

#[derive(Deserialize, Serialize)]
struct History {
    schema: u8,
    manifests: Vec<PathBuf>,
}

pub fn load(root: &Path) -> Result<Vec<PathBuf>, String> {
    let path = root.join("build/studio/recent-projects.json");
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.to_string()),
    };
    let mut bytes = Vec::new();
    file.take(FILE_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() as u64 > FILE_LIMIT {
        return Err("Workspace history exceeds the file size limit".into());
    }
    let history: History = serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
    if history.schema != 1
        || history.manifests.len() > MAX_RECENT
        || history.manifests.iter().any(|path| !path.is_absolute())
    {
        return Err("Unsupported workspace history format".into());
    }
    let mut paths = Vec::new();
    for path in history.manifests {
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    Ok(paths)
}

pub fn promote(paths: &mut Vec<PathBuf>, manifest: &Path) {
    paths.retain(|entry| entry != manifest);
    paths.insert(0, manifest.to_owned());
    paths.truncate(MAX_RECENT);
}

pub fn remember(root: &Path, manifest: &Path) -> Result<Vec<PathBuf>, String> {
    // Refuse to replace an unreadable or newer history, but the project still opens.
    let mut paths = load(root)?;
    promote(&mut paths, manifest);
    let bytes = serde_json::to_vec_pretty(&History {
        schema: 1,
        manifests: paths.clone(),
    })
    .map_err(|error| error.to_string())?;
    if bytes.len() as u64 > FILE_LIMIT {
        return Err("Workspace history exceeds the file size limit".into());
    }
    let directory = root.join("build/studio");
    fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
    let (temp, mut file) = loop {
        let temp = directory.join(format!(
            ".recent-{}-{}.tmp",
            std::process::id(),
            NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
        ));
        match OpenOptions::new().create_new(true).write(true).open(&temp) {
            Ok(file) => break (temp, file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.to_string()),
        }
    };
    let result = file.write_all(&bytes).and_then(|()| file.sync_all());
    drop(file);
    let result = result.and_then(|()| fs::rename(&temp, directory.join("recent-projects.json")));
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result.map(|()| paths).map_err(|error| error.to_string())
}

pub fn device_status(
    spec: &Spec,
    target: Result<Target, &'static str>,
    snapshot: Option<&Snapshot>,
) -> String {
    let Some(snapshot) = snapshot else {
        return "Connect an NriOS device to check deployment.".into();
    };
    let Some(device_target) = snapshot.info.target() else {
        return "Connected device has an unsupported processor or ABI.".into();
    };
    if target != Ok(device_target) {
        return format!(
            "Selected target differs from the connected {}.",
            device_target.label()
        );
    }
    if snapshot.info.slots == 0 {
        return "Connected firmware does not provide application slots.".into();
    }
    let Some(app) = snapshot.apps.iter().find(|app| app.id == spec.id) else {
        return format!(
            "Not installed · {} of {} slots used",
            snapshot.apps.len(),
            snapshot.info.slots
        );
    };
    if app.name != spec.name {
        return format!(
            "ID conflict: device ID {} belongs to {} (v{}).",
            app.id, app.name, app.version
        );
    }
    let version = match spec.version.cmp(&app.version) {
        std::cmp::Ordering::Less => "device version is newer",
        std::cmp::Ordering::Equal => "same version number",
        std::cmp::Ordering::Greater => "project version is newer",
    };
    let run = match &snapshot.scheduler {
        None => "Task state unavailable".into(),
        Some(scheduler) => scheduler
            .tasks
            .iter()
            .find(|task| task.id == app.id)
            .map_or_else(
                || "No tracked task".into(),
                |task| match task.state {
                    1 | 6 => format!("Active task: {}", task.state_name()),
                    _ => format!(
                        "Last task by ID: {} (task version not reported)",
                        task.state_name()
                    ),
                },
            ),
    };
    format!("Installed v{} ({version}) · {run}", app.version)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_is_bounded_and_an_unknown_schema_is_not_replaced() {
        let root = std::env::temp_dir().join(format!("nrios-history-test-{}", std::process::id()));
        assert!(load(&root).unwrap().is_empty());
        for num in 0..15 {
            remember(&root, &root.join(format!("{num}/project.json"))).unwrap();
        }
        let paths = load(&root).unwrap();
        assert_eq!(paths.len(), MAX_RECENT);
        assert_eq!(paths[0], root.join("14/project.json"));
        assert_eq!(paths[11], root.join("3/project.json"));
        let changed = remember(&root, &paths[6]).unwrap();
        assert_eq!(changed[0], paths[6]);
        assert_eq!(
            changed.iter().filter(|entry| *entry == &paths[6]).count(),
            1
        );
        let path = root.join("build/studio/recent-projects.json");
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
        for unknown in [
            br#"{"schema":2,"manifests":[]}"#.as_slice(),
            b"{broken json",
        ] {
            fs::write(&path, unknown).unwrap();
            assert!(remember(&root, &paths[0]).is_err());
            assert_eq!(fs::read(&path).unwrap(), unknown);
        }
        fs::remove_dir_all(root).unwrap();
    }
}
