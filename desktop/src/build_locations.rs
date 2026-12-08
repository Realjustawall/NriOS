//! Convert local compiler diagnostics to bounded, checked editor locations.
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

use nrios_core::package::Target;
use sha2::{Digest, Sha256};

use crate::project::Project;

const MAX_FILE: u64 = 512 * 1024;
const MAX_LINE: u32 = 200_000;
const MAX_LINKS: usize = 12;

#[derive(Debug)]
struct Input {
    path: PathBuf,
    reported: String,
    label: String,
    digest: [u8; 32],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Location {
    pub input: usize,
    pub line: u32,
    pub column: u32,
}

#[derive(Debug)]
pub struct BuildLocations {
    manifest: Option<Project>,
    standalone: Option<PathBuf>,
    target: Target,
    inputs: Vec<Input>,
    pub points: Vec<Location>,
}

fn read_local(path: &Path) -> Option<String> {
    if path.canonicalize().ok()?.as_path() != path || !path.is_file() {
        return None;
    }
    let mut source = String::new();
    File::open(path)
        .ok()?
        .take(MAX_FILE + 1)
        .read_to_string(&mut source)
        .ok()?;
    (source.len() as u64 <= MAX_FILE).then_some(source)
}

fn still_declared(project: &Project) -> bool {
    project.path.canonicalize().ok().as_deref() == Some(&project.path)
        && Project::load(&project.path).ok().as_ref() == Some(project)
}

fn digest(source: &str) -> [u8; 32] {
    Sha256::digest(source.as_bytes()).into()
}

fn compiler_path(raw: &str) -> Option<String> {
    if raw.is_empty() || raw.len() > 4096 || raw.chars().any(char::is_control) {
        return None;
    }
    if cfg!(windows) {
        Some(raw.strip_prefix(r"\\?\").unwrap_or(raw).replace('\\', "/"))
    } else {
        Some(raw.to_owned())
    }
}

fn decimal(value: &str) -> Option<u32> {
    if value.is_empty() || value.len() > 6 || !value.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let value = value.parse().ok()?;
    (1..=MAX_LINE).contains(&value).then_some(value)
}

fn parse_point(raw: &str, inputs: &[Input]) -> Option<Location> {
    let line = raw.trim_start();
    let rust = line
        .strip_prefix("--> ")
        .or_else(|| line.strip_prefix("::: "));
    let line = compiler_path(rust.unwrap_or(line))?;
    let (input, rest) = inputs
        .iter()
        .enumerate()
        .filter_map(|(index, file)| {
            Some((index, line.strip_prefix(&file.reported)?.strip_prefix(':')?))
        })
        .max_by_key(|(index, _)| inputs[*index].reported.len())?;
    let (line, rest) = rest.split_once(':')?;
    let line = decimal(line)?;
    let (column, tail) = if rust.is_some() {
        (decimal(rest.trim_end())?, "")
    } else {
        let (position, tail) = rest.split_once(':').unwrap_or(("", rest));
        if let Some(column) = decimal(position) {
            (column, tail.trim_start())
        } else {
            (1, rest.trim_start())
        }
    };
    if rust.is_none()
        && !["error:", "fatal error:", "warning:", "note:"]
            .iter()
            .any(|prefix| tail.starts_with(prefix))
    {
        return None;
    }
    Some(Location {
        input,
        line,
        column,
    })
}

pub fn line_start(source: &str, line: u32) -> Option<usize> {
    if line == 0 || line > MAX_LINE {
        return None;
    }
    // Count characters rather than bytes for egui's cursor.
    let mut lines = source.split_inclusive('\n');
    let index = (&mut lines)
        .take(line as usize - 1)
        .map(|p| p.chars().count())
        .sum();
    lines.next().map(|_| index)
}

impl BuildLocations {
    pub fn capture(project: Option<&Project>, source: &Path, target: Target) -> Option<Self> {
        fn input(path: &Path, emitted: &Path, label: String) -> Option<Input> {
            let text = read_local(path)?;
            Some(Input {
                path: path.to_owned(),
                reported: compiler_path(emitted.to_str()?)?,
                label,
                digest: digest(&text),
            })
        }
        let (standalone, inputs) = if let Some(project) = project {
            if !still_declared(project) {
                return None;
            }
            let inputs = project
                .files
                .iter()
                .map(|file| input(&file.path, &file.path, file.label.clone()))
                .collect::<Option<Vec<_>>>()?;
            (None, inputs)
        } else {
            let actual = source.canonicalize().ok()?;
            let label = source.file_name()?.to_str()?.to_owned();
            let input = input(&actual, source, label)?;
            (Some(source.to_owned()), vec![input])
        };
        Some(Self {
            manifest: project.cloned(),
            standalone,
            target,
            inputs,
            points: Vec::new(),
        })
    }

    pub fn prepare(mut self, log: &str) -> Option<Self> {
        for line in log.lines().take(1000) {
            if let Some(point) = parse_point(line, &self.inputs)
                && !self.points.contains(&point)
            {
                self.points.push(point);
                if self.points.len() == MAX_LINKS {
                    break;
                }
            }
        }
        (!self.points.is_empty()).then_some(self)
    }

    pub fn matches_editor(
        &self,
        project: Option<&Project>,
        opened: Option<&Path>,
        target: Target,
    ) -> bool {
        target == self.target
            && match (&self.manifest, project) {
                (Some(compiled), Some(current)) => {
                    compiled == current
                        && opened
                            .is_some_and(|path| current.files.iter().any(|file| file.path == path))
                }
                (None, None) => self.standalone.as_deref() == opened,
                _ => false,
            }
    }

    pub fn label(&self, point: Location) -> String {
        format!(
            "{}:{}:{}",
            self.inputs[point.input].label, point.line, point.column
        )
    }

    pub fn open(&self, point: Location) -> Result<(PathBuf, String, usize), String> {
        if !self.points.contains(&point) {
            return Err("Invalid build diagnostic".into());
        }
        let changed =
            || "Build inputs changed on disk; build again to locate this diagnostic".to_owned();
        if self
            .manifest
            .as_ref()
            .is_some_and(|compiled| !still_declared(compiled))
            || self.standalone.as_ref().is_some_and(|opened| {
                opened.canonicalize().ok().as_deref() != Some(&self.inputs[0].path)
            })
        {
            return Err(changed());
        }
        let mut selected = None;
        for (index, input) in self.inputs.iter().enumerate() {
            let source = read_local(&input.path).ok_or_else(changed)?;
            if digest(&source) != input.digest {
                return Err(changed());
            }
            if index == point.input {
                selected = Some(source);
            }
        }
        let source = selected.ok_or_else(changed)?;
        let offset = line_start(&source, point.line)
            .ok_or("The compiler reported a line outside the verified file")?;
        Ok((self.inputs[point.input].path.clone(), source, offset))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn exact_locations_from_rust_clang_and_gcc_only() {
        let path = "/project with spaces/source.h";
        let inputs = [Input {
            path: PathBuf::from(path),
            label: "source.h".into(),
            reported: path.into(),
            digest: [0; 32],
        }];
        for line in [
            format!("  --> {path}:23:5"),
            format!("{path}:23:5: error: expected expression"),
            format!("{path}:23:5: warning: unused value"),
        ] {
            assert_eq!(
                parse_point(&line, &inputs),
                Some(Location {
                    input: 0,
                    line: 23,
                    column: 5
                })
            );
        }
        let no_column = format!("{path}:9: error: declaration");
        assert_eq!(parse_point(&no_column, &inputs).unwrap().column, 1);
        for bad in [
            format!("{path}:200001:5: error: bounds"),
            format!("{path}:0:5: warning: bounds"),
            format!("{path}:1:0: error: bounds"),
            format!("{path}.external:1:2: error: not local"),
            "/etc/passwd:1:1: warning: outside".into(),
            format!("prefix {path}:1:5: error: not a location"),
            format!("{path}:1:5: arbitrary device text"),
            format!(" --> {path}:9:9: injected"),
            format!("{path}:1:5: error: nul\0"),
        ] {
            assert!(parse_point(&bad, &inputs).is_none(), "{bad}");
        }
        assert_eq!(line_start("é\r\nαbc\nlast", 3), Some(7));
        assert_eq!(line_start("one\n", 2), None);
    }

    #[test]
    #[ignore = "requires host rustc and GCC"]
    fn real_rustc_and_gcc_locations() {
        use std::process::Command;
        let temp =
            std::env::temp_dir().join(format!("nrios-real-diagnostic-{}", std::process::id()));
        fs::create_dir(&temp).unwrap();
        let temp = temp.canonicalize().unwrap();
        for (driver, args, name, source) in [
            (
                "rustc",
                &["--color=never", "--crate-type=lib"][..],
                "sample.rs",
                "// NriOS\npub fn test() { let x = ; }\n",
            ),
            (
                "gcc",
                &["-fdiagnostics-color=never", "-fsyntax-only"][..],
                "sample.c",
                "// NriOS\nint test(void) { int x = ; return x; }\n",
            ),
        ] {
            let path = temp.join(name);
            fs::write(&path, source).unwrap();
            let capture = BuildLocations::capture(None, &path, Target::Esp32C3).unwrap();
            let output = Command::new(driver)
                .args(args)
                .arg(&path)
                .current_dir(&temp)
                .output()
                .unwrap();
            assert!(!output.status.success());
            let diagnostics = String::from_utf8_lossy(&output.stderr);
            let captured = capture
                .prepare(&diagnostics)
                .unwrap_or_else(|| panic!("{diagnostics}"));
            let point = captured.points[0];
            assert_eq!(point.line, 2);
            assert_eq!(captured.open(point).unwrap(), (path, source.into(), 9));
        }
        fs::remove_dir_all(temp).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn refuses_changed_manifest_or_source_symlink_after_capture() {
        use std::os::unix::fs::symlink;
        let temp =
            std::env::temp_dir().join(format!("nrios-diagnostics-safe-{}", std::process::id()));
        fs::create_dir(&temp).unwrap();
        let spec = crate::build::Spec {
            id: 21,
            version: 1,
            stack: 128,
            name: "Diagnostic".into(),
            target: Target::Esp32C3,
        };
        let project = Project::create_example(&temp.join("allowed/project.json"), &spec).unwrap();
        let target = &project.files[0].path;
        let locations = BuildLocations::capture(Some(&project), target, spec.target)
            .unwrap()
            .prepare(&format!("{}:1:1: error: good location", target.display()))
            .unwrap();
        let first = locations.points[0];
        assert!(locations.open(first).is_ok());
        let external = temp.join("outside.c");
        fs::write(&external, "should not be opened").unwrap();
        let original = fs::read(target).unwrap();
        fs::remove_file(target).unwrap();
        symlink(&external, target).unwrap();
        assert!(locations.open(first).is_err());
        fs::remove_file(target).unwrap();
        fs::write(target, original).unwrap();
        fs::rename(&project.path, temp.join("outside.json")).unwrap();
        symlink(temp.join("outside.json"), &project.path).unwrap();
        assert!(locations.open(first).is_err());
        fs::remove_dir_all(temp).unwrap();
    }
}
