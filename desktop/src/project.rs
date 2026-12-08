use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::build::{Language, Spec};
use nrios_core::package::Target;

const MAX_MANIFEST: u64 = 16 * 1024;
const MAX_INPUT: u64 = 512 * 1024;
const MAX_FILES: usize = 16;

pub const MAX_DEPENDENCIES: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Dependency {
    pub id: u32,
    pub min_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_version: Option<u32>,
}

impl Dependency {
    pub fn requirement(&self) -> String {
        match self.max_version {
            Some(maximum) => format!("ID {} · v{}–v{maximum}", self.id, self.min_version),
            None => format!("ID {} · v{} or newer", self.id, self.min_version),
        }
    }

    pub fn accepts(&self, version: u32) -> bool {
        version >= self.min_version && self.max_version.is_none_or(|maximum| version <= maximum)
    }
}

pub(crate) fn validate_dependencies(id: u32, dependencies: &[Dependency]) -> Result<(), String> {
    if dependencies.len() > MAX_DEPENDENCIES {
        return Err("A project can declare at most 8 direct application dependencies".into());
    }
    for (index, dependency) in dependencies.iter().enumerate() {
        if dependency.id == 0 || dependency.id == id {
            return Err(
                "Dependency ID must be nonzero and must not reference the app itself".into(),
            );
        }
        if dependency.min_version == 0
            || dependency
                .max_version
                .is_some_and(|max| max < dependency.min_version)
        {
            return Err(format!(
                "Invalid inclusive version range for dependency ID {}",
                dependency.id
            ));
        }
        if dependencies[..index]
            .iter()
            .any(|prior| prior.id == dependency.id)
        {
            return Err(format!("Duplicate dependency ID {}", dependency.id));
        }
    }
    Ok(())
}

pub fn check_dependencies(
    id: u32,
    dependencies: &[Dependency],
    apps: &[crate::device::App],
) -> Result<(), String> {
    validate_dependencies(id, dependencies)?;
    for dependency in dependencies {
        let mut candidates = apps.iter().filter(|app| app.id == dependency.id);
        let installed = candidates.next().ok_or_else(|| {
            format!(
                "Required app is not installed: {}",
                dependency.requirement()
            )
        })?;
        if candidates.next().is_some() {
            return Err(format!(
                "Device reported multiple apps with dependency ID {}",
                dependency.id
            ));
        }
        if !dependency.accepts(installed.version) {
            return Err(format!(
                "Incompatible dependency: {} currently at v{}",
                dependency.requirement(),
                installed.version
            ));
        }
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    schema: u8,
    name: String,
    id: u32,
    version: u32,
    stack: u16,
    sources: Vec<String>,
    #[serde(default)]
    headers: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    dependencies: Vec<Dependency>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectFile {
    pub label: String,
    pub path: PathBuf,
    pub language: Language,
    pub build_input: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Project {
    pub path: PathBuf,
    pub root: PathBuf,
    pub files: Vec<ProjectFile>,
    manifest: Manifest,
}

impl Project {
    pub fn load(path: &Path) -> Result<Self, String> {
        let path = path
            .canonicalize()
            .map_err(|error| format!("Cannot open project {}: {error}", path.display()))?;
        let root = path
            .parent()
            .ok_or("Project must have a directory")?
            .to_owned();
        if !path.is_file() {
            return Err("Project needs a regular JSON manifest".into());
        }
        let mut bytes = Vec::new();
        File::open(&path)
            .map_err(|error| error.to_string())?
            .take(MAX_MANIFEST + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| error.to_string())?;
        if bytes.len() as u64 > MAX_MANIFEST {
            return Err("Project manifest exceeds 16 KiB".into());
        }
        let manifest: Manifest = serde_json::from_slice(&bytes)
            .map_err(|error| format!("Invalid project manifest: {error}"))?;
        if manifest.schema != 1
            || manifest.sources.is_empty()
            || manifest.sources.len() + manifest.headers.len() > MAX_FILES
        {
            return Err("Use project schema 1 with 1–16 combined sources and headers".into());
        }
        validate_dependencies(manifest.id, &manifest.dependencies)?;
        let mut files: Vec<ProjectFile> = Vec::new();
        for (build_input, label) in manifest
            .sources
            .iter()
            .map(|name| (true, name))
            .chain(manifest.headers.iter().map(|name| (false, name)))
        {
            let input = Path::new(label);
            if label.is_empty()
                || input
                    .components()
                    .any(|piece| !matches!(piece, Component::Normal(_)))
            {
                return Err(format!(
                    "Project file must be a relative path inside the project: {label}"
                ));
            }
            let candidate = root
                .join(input)
                .canonicalize()
                .map_err(|error| format!("{label}: {error}"))?;
            if !candidate.starts_with(&root)
                || !candidate.is_file()
                || candidate.to_str().is_none()
                || files.iter().any(|file| file.path == candidate)
                || candidate
                    .metadata()
                    .map_err(|error| error.to_string())?
                    .len()
                    > MAX_INPUT
            {
                return Err(format!(
                    "Invalid, duplicate, external, or oversized project file: {label}"
                ));
            }
            let language = if build_input {
                match (Language::from_path(input), Language::from_path(&candidate)) {
                    (Some(language @ (Language::C | Language::Cpp)), Some(actual))
                        if language == actual =>
                    {
                        language
                    }
                    _ => {
                        return Err(format!(
                            "Only C/C++ translation units are supported: {label}"
                        ));
                    }
                }
            } else {
                match input.extension().and_then(|part| part.to_str()) {
                    Some("h") => Language::C,
                    Some("hpp" | "hh" | "hxx") => Language::Cpp,
                    _ => return Err(format!("Unsupported header extension: {label}")),
                }
            };
            files.push(ProjectFile {
                label: label.to_owned(),
                path: candidate,
                language,
                build_input,
            });
        }
        Ok(Self {
            path,
            root,
            files,
            manifest,
        })
    }

    pub fn spec(&self, target: Target) -> Spec {
        Spec {
            id: self.manifest.id,
            version: self.manifest.version,
            stack: self.manifest.stack,
            name: self.manifest.name.clone(),
            target,
        }
    }

    pub fn dependencies(&self) -> &[Dependency] {
        &self.manifest.dependencies
    }

    #[cfg(test)]
    pub fn save_metadata(&mut self, spec: &Spec) -> Result<(), String> {
        self.save_configuration(spec, &self.manifest.dependencies.clone())
    }

    pub fn save_configuration(
        &mut self,
        spec: &Spec,
        dependencies: &[Dependency],
    ) -> Result<(), String> {
        validate_dependencies(spec.id, dependencies)?;
        crate::build::validate(spec)?;
        if Self::load(&self.path)? != *self {
            return Err("Project changed on disk; reopen it before saving metadata".into());
        }
        let mut next = self.manifest.clone();
        next.name.clone_from(&spec.name);
        next.id = spec.id;
        next.version = spec.version;
        next.stack = spec.stack;
        next.dependencies = dependencies.to_vec();
        if next == self.manifest {
            return Ok(());
        }
        let bytes = serde_json::to_vec_pretty(&next).map_err(|error| error.to_string())?;
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|error| error.to_string())?
            .as_nanos();
        let scratch = self
            .root
            .join(format!(".nrios-project-{}-{nonce}", std::process::id()));
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&scratch)
            .map_err(|error| error.to_string())?;
        let result = file.write_all(&bytes).and_then(|_| file.sync_all());
        drop(file);
        if let Err(error) = result.and_then(|_| fs::rename(&scratch, &self.path)) {
            let _ = fs::remove_file(scratch);
            return Err(format!(
                "Could not save project {}: {error}",
                self.path.display()
            ));
        }
        self.manifest = next;
        Ok(())
    }

    pub fn create_example(path: &Path, spec: &Spec) -> Result<Self, String> {
        let parent = path
            .parent()
            .ok_or("Enter a new project directory and manifest filename")?;
        let grandparent = parent
            .parent()
            .ok_or("Enter a path in a new project directory")?;
        if !path.extension().is_some_and(|ext| ext == "json") {
            return Err("A project manifest needs a .json filename".into());
        }
        fs::create_dir_all(grandparent).map_err(|error| error.to_string())?;
        fs::create_dir(parent)
            .map_err(|error| format!("Create the template in a new directory: {error}"))?;
        let manifest = Manifest {
            schema: 1,
            name: spec.name.clone(),
            id: spec.id,
            version: spec.version,
            stack: spec.stack,
            sources: vec!["main.c".into(), "value.cpp".into()],
            headers: vec!["value.h".into()],
            dependencies: Vec::new(),
        };
        let write_new = |file: &Path, bytes: &[u8]| {
            OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(file)
                .and_then(|mut output| output.write_all(bytes))
                .map_err(|error| format!("Cannot create {}: {error}", file.display()))
        };
        write_new(&parent.join("main.c"), b"#include \"nrios_app.h\"\n#include \"value.h\"\nint32_t nrios_app_main(nrios_emit_fn emit, void *ctx) { return emit(ctx, value()); }\n")?;
        write_new(
            &parent.join("value.cpp"),
            b"#include \"value.h\"\nuint32_t value(void) { return 701; }\n",
        )?;
        write_new(&parent.join("value.h"), b"#pragma once\n#include <stdint.h>\n#ifdef __cplusplus\nextern \"C\" {\n#endif\nuint32_t value(void);\n#ifdef __cplusplus\n}\n#endif\n")?;
        write_new(
            path,
            &serde_json::to_vec_pretty(&manifest).map_err(|error| error.to_string())?,
        )?;
        Self::load(path)
    }
}

const BUNDLE_LIMIT: u64 = 12 * 1024 * 1024;
const BUNDLE_MANIFEST: &str = "nrios-project.json";

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SourceBundle {
    format: String,
    version: u8,
    manifest: Manifest,
    // Source texts follow the manifest's sources then headers in declared order.
    contents: Vec<String>,
}

fn read_limited(path: &Path, limit: u64) -> Result<Vec<u8>, String> {
    if !path.is_file() {
        return Err(format!("Expected a regular file: {}", path.display()));
    }
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|file| file.take(limit + 1).read_to_end(&mut bytes))
        .map_err(|error| error.to_string())?;
    if bytes.len() as u64 > limit {
        return Err(format!("File exceeds the size limit: {}", path.display()));
    }
    Ok(bytes)
}

fn portable_parts(path: &str) -> Result<Vec<&str>, String> {
    let parts: Vec<_> = path.split('/').collect();
    let reserved = |part: &str| {
        let stem = part
            .split('.')
            .next()
            .unwrap_or("")
            .trim_end()
            .to_ascii_uppercase();
        matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            || (stem.starts_with("COM") || stem.starts_with("LPT"))
                && stem.len() == 4
                && stem.as_bytes()[3].is_ascii_digit()
    };
    if path.len() > 200
        || parts.len() > 8
        || parts.iter().any(|part| {
            part.is_empty()
                || part.len() > 64
                || part.starts_with(['.', ' '])
                || part.ends_with(['.', ' '])
                || reserved(part)
                || !part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b" _-.".contains(&byte))
        })
    {
        return Err(format!("Non-portable bundle path: {path}"));
    }
    Ok(parts)
}

impl SourceBundle {
    fn validate(&self) -> Result<(), String> {
        if self.format != "nrios-source-project" || self.version != 1 || self.manifest.schema != 1 {
            return Err("Unsupported source bundle format or version".into());
        }
        let count = self.manifest.sources.len() + self.manifest.headers.len();
        if self.manifest.sources.is_empty() || count > MAX_FILES || self.contents.len() != count {
            return Err("Source bundle needs 1–16 declared source and header files".into());
        }
        let manifest = &self.manifest;
        validate_dependencies(manifest.id, &manifest.dependencies)?;
        // The bundle has no target; check the largest current stack budget here.
        // The selected processor's own limit is checked at build time.
        crate::build::validate(&Spec {
            id: manifest.id,
            version: manifest.version,
            stack: manifest.stack,
            name: manifest.name.clone(),
            target: Target::Esp32C3,
        })?;
        let mut paths = vec![vec![BUNDLE_MANIFEST]];
        for (index, (label, text)) in manifest
            .sources
            .iter()
            .chain(&manifest.headers)
            .zip(&self.contents)
            .enumerate()
        {
            let path = Path::new(label);
            let permitted = if index < manifest.sources.len() {
                matches!(Language::from_path(path), Some(Language::C | Language::Cpp))
            } else {
                matches!(
                    path.extension().and_then(|part| part.to_str()),
                    Some("h" | "hpp" | "hh" | "hxx")
                )
            };
            let parts = portable_parts(label)?;
            if !permitted
                || text.len() as u64 > MAX_INPUT
                || text
                    .bytes()
                    .any(|byte| byte.is_ascii_control() && !matches!(byte, b'\n' | b'\r' | b'\t'))
            {
                return Err(format!("Unsupported source or header content: {label}"));
            }
            for prior in &paths {
                let mut common = 0;
                for (a, b) in prior.iter().zip(&parts) {
                    if !a.eq_ignore_ascii_case(b) {
                        break;
                    }
                    if a != b {
                        return Err(format!("Case-conflicting bundle paths: {label}"));
                    }
                    common += 1;
                }
                if common == prior.len().min(parts.len()) {
                    return Err(format!("Duplicate or overlapping bundle path: {label}"));
                }
            }
            paths.push(parts);
        }
        Ok(())
    }

    fn from_project(project: &Project) -> Result<Self, String> {
        let project_on_disk = Project::load(&project.path)?;
        if &project_on_disk != project {
            return Err("Project changed on disk; reopen it before exporting".into());
        }
        let contents = project
            .files
            .iter()
            .map(|file| {
                let bytes = read_limited(&file.path, MAX_INPUT)?;
                String::from_utf8(bytes)
                    .map_err(|_| format!("Project source is not UTF-8: {}", file.label))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let bundle = Self {
            format: "nrios-source-project".into(),
            version: 1,
            manifest: project.manifest.clone(),
            contents,
        };
        bundle.validate()?;
        Ok(bundle)
    }
}

fn write_new_synced(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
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

pub fn export_bundle(project: &Project, destination: &Path) -> Result<(), String> {
    if destination.extension().and_then(|ext| ext.to_str()) != Some("nrproj") {
        return Err("Choose a new .nrproj source bundle file".into());
    }
    let bundle = SourceBundle::from_project(project)?;
    let bytes = serde_json::to_vec(&bundle).map_err(|error| error.to_string())?;
    if bytes.len() as u64 > BUNDLE_LIMIT {
        return Err("Source bundle exceeds the 12 MiB limit".into());
    }
    write_new_synced(destination, &bytes)
}

pub fn import_bundle(input: &Path, destination: &Path) -> Result<Project, String> {
    let bundle: SourceBundle = serde_json::from_slice(&read_limited(input, BUNDLE_LIMIT)?)
        .map_err(|error| format!("Invalid source bundle: {error}"))?;
    bundle.validate()?;
    let manifest =
        serde_json::to_vec_pretty(&bundle.manifest).map_err(|error| error.to_string())?;
    if manifest.len() as u64 > MAX_MANIFEST {
        return Err("Imported manifest exceeds 16 KiB".into());
    }
    fs::create_dir(destination)
        .map_err(|error| format!("Choose a new project directory: {error}"))?;
    let mut files = Vec::new();
    let mut directories = vec![destination.to_owned()];
    let result = (|| {
        for (label, text) in bundle
            .manifest
            .sources
            .iter()
            .chain(&bundle.manifest.headers)
            .zip(&bundle.contents)
        {
            let mut path = destination.to_owned();
            let parts = portable_parts(label)?;
            for folder in &parts[..parts.len() - 1] {
                path.push(folder);
                if !directories.contains(&path) {
                    fs::create_dir(&path).map_err(|error| error.to_string())?;
                    directories.push(path.clone());
                }
            }
            path.push(parts.last().expect("nonempty portable path"));
            write_new_synced(&path, text.as_bytes())?;
            files.push(path);
        }
        let path = destination.join(BUNDLE_MANIFEST);
        write_new_synced(&path, &manifest)?;
        files.push(path.clone());
        Project::load(&path)
    })();
    if result.is_err() {
        for path in files.iter().rev() {
            let _ = fs::remove_file(path);
        }
        for directory in directories.iter().rev() {
            let _ = fs::remove_dir(directory);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn test_directory() -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("nrios-project-{}-{nonce}", std::process::id()));
        fs::create_dir(&root).unwrap();
        root
    }

    #[test]
    fn bundle_moves_only_declared_files_and_never_replaces_inputs() {
        let root = test_directory();
        let original =
            Project::create_example(&root.join("original/template.json"), &spec()).unwrap();
        fs::write(original.root.join("unlisted.env"), "do not export").unwrap();
        fs::create_dir(original.root.join("include")).unwrap();
        let old_header = original.root.join("value.h");
        fs::rename(old_header, original.root.join("include/value.h")).unwrap();
        let mut manifest = original.manifest.clone();
        manifest.headers[0] = "include/value.h".into();
        fs::write(&original.path, serde_json::to_vec(&manifest).unwrap()).unwrap();
        let original = Project::load(&original.path).unwrap();
        let output = root.join("copy.nrproj");
        export_bundle(&original, &output).unwrap();
        let bytes = fs::read(&output).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("do not export"));
        assert!(export_bundle(&original, &output).is_err());
        assert_eq!(fs::read(&output).unwrap(), bytes);
        assert!(import_bundle(&output, &original.root).is_err());
        let next = import_bundle(&output, &root.join("new location")).unwrap();
        assert_eq!(next.spec(Target::Esp32C3), original.spec(Target::Esp32C3));
        assert_eq!(next.manifest, original.manifest);
        for (now, before) in next.files.iter().zip(&original.files) {
            assert_eq!(now.label, before.label);
            assert_eq!(
                fs::read(&now.path).unwrap(),
                fs::read(&before.path).unwrap()
            );
        }
        assert!(!next.root.join("unlisted.env").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn bad_bundles_are_rejected_before_creating_a_destination() {
        let root = test_directory();
        let src = Project::create_example(&root.join("sample/project.json"), &spec()).unwrap();
        let file = root.join("incoming.nrproj");
        let target = root.join("new");
        let bad_paths = [
            "../outside.c",
            "A.c/../../x.c",
            "/tmp/bad.c",
            "C:/bad.c",
            "C:\\bad.c",
            ".git/c.c",
            "NUL.c",
            "sys/aux.h/a.c",
            "x//file.c",
            "nrios-project.json/foo.c",
            "main.c/nested.c",
            "MAIN.C",
            "main.c",
        ];
        for path in bad_paths {
            let mut bundle = SourceBundle::from_project(&src).unwrap();
            bundle.manifest.sources[1] = path.into();
            fs::write(&file, serde_json::to_vec(&bundle).unwrap()).unwrap();
            assert!(
                import_bundle(&file, &target).is_err(),
                "Unexpectedly accepted {path}"
            );
            assert!(!target.exists());
        }
        for kind in 0..5 {
            let mut bundle = SourceBundle::from_project(&src).unwrap();
            match kind {
                0 => bundle.version = 2,
                1 => bundle.manifest.id = 0,
                2 => bundle.contents[1].push('\0'),
                3 => bundle.contents[1] = "X".repeat(MAX_INPUT as usize + 1),
                4 => {
                    bundle.contents.pop();
                }
                _ => unreachable!(),
            }
            fs::write(&file, serde_json::to_vec(&bundle).unwrap()).unwrap();
            assert!(import_bundle(&file, &target).is_err());
            assert!(!target.exists());
        }
        File::options()
            .write(true)
            .truncate(true)
            .open(&file)
            .unwrap()
            .set_len(BUNDLE_LIMIT + 1)
            .unwrap();
        assert!(
            import_bundle(&file, &target)
                .unwrap_err()
                .contains("size limit")
        );
        assert!(!target.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn dependencies_validate_inclusive_versions_and_unique_app_ids() {
        let dep = Dependency {
            id: 2,
            min_version: 3,
            max_version: Some(6),
        };
        let present = crate::device::App {
            id: 2,
            version: 6,
            name: "Library".into(),
            code_bytes: 32,
            stack_bytes: 128,
        };
        assert!(dep.accepts(3) && dep.accepts(6));
        assert!(!dep.accepts(2) && !dep.accepts(7));
        assert!(
            check_dependencies(
                1,
                std::slice::from_ref(&dep),
                std::slice::from_ref(&present)
            )
            .is_ok()
        );
        assert!(
            check_dependencies(1, std::slice::from_ref(&dep), &[])
                .unwrap_err()
                .contains("not installed")
        );
        let wrong = crate::device::App {
            version: 7,
            ..present.clone()
        };
        assert!(
            check_dependencies(1, std::slice::from_ref(&dep), &[wrong])
                .unwrap_err()
                .contains("Incompatible")
        );
        assert!(
            check_dependencies(1, std::slice::from_ref(&dep), &[present.clone(), present]).is_err()
        );
        assert!(validate_dependencies(2, std::slice::from_ref(&dep)).is_err());
        assert!(validate_dependencies(1, &[dep.clone(), dep.clone()]).is_err());
        assert!(
            validate_dependencies(
                1,
                &[Dependency {
                    min_version: 7,
                    ..dep.clone()
                }]
            )
            .is_err()
        );
        assert!(
            validate_dependencies(
                1,
                &[Dependency {
                    id: 0,
                    ..dep.clone()
                }]
            )
            .is_err()
        );
        assert!(validate_dependencies(1, &vec![dep; MAX_DEPENDENCIES + 1]).is_err());
    }

    #[test]
    fn dependency_metadata_survives_transfer_and_invalid_backup_is_non_mutating() {
        let root = test_directory();
        let spec = spec();
        let mut project =
            Project::create_example(&root.join("sample/project.json"), &spec).unwrap();
        assert!(project.dependencies().is_empty());
        let dependencies = vec![Dependency {
            id: 31,
            min_version: 2,
            max_version: None,
        }];
        project.save_configuration(&spec, &dependencies).unwrap();
        let file = root.join("sample.nrproj");
        export_bundle(&project, &file).unwrap();
        let imported = import_bundle(&file, &root.join("imported")).unwrap();
        assert_eq!(imported.dependencies(), dependencies);
        let mut invalid = SourceBundle::from_project(&project).unwrap();
        invalid.manifest.dependencies[0].id = spec.id;
        fs::write(&file, serde_json::to_vec(&invalid).unwrap()).unwrap();
        let blocked = root.join("blocked");
        assert!(
            import_bundle(&file, &blocked)
                .unwrap_err()
                .contains("itself")
        );
        assert!(!blocked.exists());
        fs::remove_dir_all(root).unwrap();
    }

    fn spec() -> Spec {
        Spec {
            id: 8,
            version: 1,
            name: "Test project".into(),
            stack: 128,
            target: Target::Esp32C3,
        }
    }

    #[test]
    fn template_and_metadata_do_not_overwrite_unrelated_files() {
        let root = test_directory();
        let path = root.join("example/nrios-project.json");
        let mut project = Project::create_example(&path, &spec()).unwrap();
        assert_eq!(project.files.len(), 3);
        assert!(Project::create_example(&path, &spec()).is_err());
        let next = Spec {
            version: 2,
            ..spec()
        };
        project.save_metadata(&next).unwrap();
        assert_eq!(Project::load(&path).unwrap().spec(next.target), next);
        assert_eq!(
            fs::read_to_string(root.join("example/value.cpp")).unwrap(),
            "#include \"value.h\"\nuint32_t value(void) { return 701; }\n"
        );
        let mut external = Project::load(&path).unwrap();
        external
            .save_metadata(&Spec {
                version: 3,
                ..spec()
            })
            .unwrap();
        assert!(
            project
                .save_metadata(&next)
                .unwrap_err()
                .contains("changed on disk")
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rejects_escape_duplicate_and_unrecognized_manifest_fields() {
        let root = test_directory();
        let path = root.join("example/nrios-project.json");
        let project = Project::create_example(&path, &spec()).unwrap();
        let mut manifest = project.manifest.clone();
        let write =
            |manifest: &Manifest| fs::write(&path, serde_json::to_vec(manifest).unwrap()).unwrap();
        manifest.sources.push("../outsider.c".into());
        fs::write(root.join("outsider.c"), "").unwrap();
        write(&manifest);
        assert!(Project::load(&path).unwrap_err().contains("relative"));
        manifest.sources.pop();
        manifest.sources.push("main.c".into());
        write(&manifest);
        assert!(Project::load(&path).unwrap_err().contains("duplicate"));
        let mut unknown = serde_json::to_value(&project.manifest).unwrap();
        unknown["compiler"] = "custom-command".into();
        fs::write(&path, serde_json::to_vec(&unknown).unwrap()).unwrap();
        assert!(Project::load(&path).unwrap_err().contains("unknown field"));
        fs::remove_dir_all(root).unwrap();
    }
}
