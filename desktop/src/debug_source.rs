use std::{
    fs::File,
    io::Read,
    path::{Component, Path, PathBuf},
};

const MAX_SOURCE: u64 = 512 * 1024;
const MAX_LINE: u32 = 200_000;
const ROOTS: &[&str] = &["firmware/src", "ports", "core/src", "sdk", "examples"];

#[derive(Debug)]
pub struct Frame {
    pub path: String,
    pub line: u32,
}

#[derive(Debug)]
pub struct Source {
    pub relative: PathBuf,
    pub line: u32,
    pub lines: Vec<(u32, String)>,
}

pub fn path_and_line(root: &Path, path: &Path, line: u32) -> Result<PathBuf, String> {
    if line == 0 || line > MAX_LINE {
        return Err("Source line is outside the supported range".into());
    }
    let source = validate_path(root, path)?;
    if read_source(&source)?.lines().count() < line as usize {
        return Err("Source line is outside the local file".into());
    }
    Ok(source)
}

pub fn around(root: &Path, frame: Frame) -> Result<Source, String> {
    let source = validate_path(root, Path::new(&frame.path))?;
    let root = root.canonicalize().map_err(|error| error.to_string())?;
    if frame.line == 0 || frame.line > MAX_LINE {
        return Err("GDB did not report a valid source line".into());
    }
    let relative = source
        .strip_prefix(root)
        .map_err(|error| error.to_string())?
        .to_path_buf();
    excerpt(relative, &read_source(&source)?, frame.line)
}

pub(crate) fn excerpt(relative: PathBuf, content: &str, line: u32) -> Result<Source, String> {
    if line == 0 || line > MAX_LINE || content.lines().count() < line as usize {
        return Err(
            "Source is shorter than the debug line table; use the matching checkout".into(),
        );
    }
    let lines = content
        .lines()
        .enumerate()
        .skip(line.saturating_sub(6) as usize)
        .take_while(|(at, _)| *at < (line + 5) as usize)
        .map(|(at, value)| {
            let text: String = value
                .chars()
                .take(240)
                .map(|c| {
                    if c.is_control() && c != '\t' {
                        '�'
                    } else {
                        c
                    }
                })
                .collect();
            (at as u32 + 1, text)
        })
        .collect();
    Ok(Source {
        relative,
        line,
        lines,
    })
}

pub fn validate_path(root: &Path, path: &Path) -> Result<PathBuf, String> {
    fn denied() -> String {
        "Source is outside the local NriOS firmware source directories".into()
    }
    let root = root.canonicalize().map_err(|error| error.to_string())?;
    let safe_text = |path: &Path| {
        path.to_str()
            .is_some_and(|s| !s.is_empty() && s.len() <= 2048 && !s.chars().any(char::is_control))
    };
    if !safe_text(path) || path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(denied());
    }
    let candidate = root.join(path);
    let canonical = candidate.canonicalize().map_err(|_| denied())?;
    if !safe_text(&canonical)
        || !canonical.is_file()
        || !canonical.starts_with(&root)
        || !matches!(
            canonical.extension().and_then(|s| s.to_str()),
            Some("rs" | "c" | "cc" | "cpp" | "h" | "hpp" | "s" | "S")
        )
    {
        return Err(denied());
    }
    let allowed = ROOTS.iter().any(|allowed| {
        let subtree = root.join(allowed);
        // Do not let a symlink replace one of the allowlisted source roots.
        subtree.canonicalize().is_ok_and(|base| base == subtree) && canonical.starts_with(subtree)
    });
    if !allowed {
        return Err(denied());
    }
    Ok(canonical)
}

pub(crate) fn read_source(source: &Path) -> Result<String, String> {
    let mut bytes = Vec::new();
    File::open(source)
        .map_err(|error| error.to_string())?
        .take(MAX_SOURCE + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() as u64 > MAX_SOURCE || bytes.contains(&0) {
        return Err("Source preview requires a text file no larger than 512 KiB".into());
    }
    String::from_utf8(bytes).map_err(|_| "Source is not UTF-8".into())
}

pub fn frame(result: &str) -> Option<Frame> {
    let frame = field(result.strip_prefix("GDB done,")?, "frame")?;
    location(frame)
}

pub fn breakpoint(result: &str) -> Option<(u32, Option<Frame>)> {
    let info = field(result.strip_prefix("GDB done,")?, "bkpt")?;
    let id = string_field(tuple(info)?, "number")?.parse::<u32>().ok()?;
    (id != 0).then(|| (id, location(info)))
}

fn location(tuple_value: &str) -> Option<Frame> {
    let fields = tuple(tuple_value)?;
    let path = string_field(fields, "fullname").or_else(|| string_field(fields, "file"))?;
    let line = string_field(fields, "line")?.parse::<u32>().ok()?;
    (line != 0 && line <= MAX_LINE).then_some(Frame { path, line })
}

fn tuple(s: &str) -> Option<&str> {
    s.strip_prefix('{')?.strip_suffix('}')
}

pub(crate) fn string_field(fields: &str, name: &str) -> Option<String> {
    let mut raw = field(fields, name)?
        .strip_prefix('"')?
        .strip_suffix('"')?
        .bytes()
        .peekable();
    let mut decoded = Vec::new();
    while let Some(c) = raw.next() {
        let next = match c {
            b'"' => return None,
            b'\\' => match raw.next()? {
                c @ (b'\\' | b'"') => c,
                b'n' => b'\n',
                b'r' => b'\r',
                b't' => b'\t',
                first @ b'0'..=b'7' => {
                    let mut n = u16::from(first - b'0');
                    for _ in 0..2 {
                        if let Some(b'0'..=b'7') = raw.peek() {
                            n = n * 8 + u16::from(raw.next()? - b'0');
                        } else {
                            break;
                        }
                    }
                    u8::try_from(n).ok()?
                }
                _ => return None,
            },
            c => c,
        };
        decoded.push(next);
        if decoded.len() > 2048 {
            return None;
        }
    }
    String::from_utf8(decoded).ok()
}

// Find exactly one top-level field without treating quoted/nested MI text as syntax.
pub(crate) fn field<'a>(input: &'a str, wanted: &str) -> Option<&'a str> {
    let mut nesting = [0; 24];
    let mut depth = 0;
    let mut quoted = false;
    let mut escaped = false;
    let mut start = 0;
    let mut found = None;
    for (index, c) in input.bytes().chain([b',']).enumerate() {
        if quoted {
            if escaped {
                escaped = false;
            } else if c == b'\\' {
                escaped = true;
            } else if c == b'"' {
                quoted = false;
            }
            continue;
        }
        match c {
            b'"' => quoted = true,
            b'{' | b'[' => {
                *nesting.get_mut(depth)? = if c == b'{' { b'}' } else { b']' };
                depth += 1;
            }
            b'}' | b']' => {
                depth = depth.checked_sub(1)?;
                if nesting[depth] != c {
                    return None;
                }
            }
            b',' if depth == 0 => {
                let (key, value) = input[start..index].split_once('=')?;
                if key == wanted && found.replace(value).is_some() {
                    return None;
                }
                start = index + 1;
            }
            _ => {}
        }
    }
    if depth == 0 && !quoted { found } else { None }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn strict_mi_location_not_nested_or_duplicate() {
        let f = frame(r#"GDB done,frame={level="0",args=[{name="fullname",value="/elsewhere"}],fullname="/src/te\303\251st.rs",line="18"}"#).unwrap();
        assert_eq!((f.path.as_str(), f.line), ("/src/teést.rs", 18));
        assert!(frame(r#"GDB done,frame={file="main.rs",line="1",line="99"}"#).is_none());
        assert!(frame(r#"GDB done,frame={file="missing.rs",line="0"}"#).is_none());
        assert!(frame(r#"GDB done,frame={file="missing.rs",nested=[{line="18"}]}"#).is_none());
        assert!(frame(r#"GDB done,frame={file="missing.rs",line="18",nested=[}"#).is_none());
    }
    #[test]
    fn source_root_bounds_and_excerpt() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        assert!(validate_path(root, Path::new("examples/../examples/task.c")).is_err());
        assert!(validate_path(root, Path::new("README.md")).is_err());
        assert!(validate_path(root, Path::new("/etc/passwd")).is_err());
        assert!(path_and_line(root, Path::new("examples/task.c"), MAX_LINE).is_err());
        let source = around(
            root,
            Frame {
                path: "examples/task.c".into(),
                line: 4,
            },
        )
        .unwrap();
        assert_eq!(source.relative, Path::new("examples/task.c"));
        assert!(source.lines.len() <= 11 && source.lines.iter().any(|line| line.0 == 4));
    }
}
