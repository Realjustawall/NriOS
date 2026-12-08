use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::device::{Scheduler, Task};

pub struct Recording {
    pub path: PathBuf,
    file: File,
}

#[derive(Serialize)]
struct Entry<'a> {
    unix_ms: u64,
    level: &'a str,
    message: &'a str,
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| {
            u64::try_from(time.as_millis()).unwrap_or(u64::MAX)
        })
}

impl Recording {
    pub fn create(directory: &Path) -> io::Result<Self> {
        fs::create_dir_all(directory)?;
        let start = unix_ms();
        for index in 0..100 {
            let path = directory.join(format!("activity-{start}-{index}.jsonl"));
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(file) => return Ok(Self { path, file }),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "Could not reserve a new activity log filename",
        ))
    }

    pub fn write(&mut self, level: &str, message: &str) -> io::Result<()> {
        let mut line = serde_json::to_vec(&Entry {
            unix_ms: unix_ms(),
            level,
            message,
        })?;
        line.push(b'\n');
        self.file.write_all(&line)
    }

    pub fn finish(self) -> io::Result<()> {
        self.file.sync_data()
    }
}

pub fn task_changes(previous: Option<&Scheduler>, current: &Scheduler) -> Vec<String> {
    let previous = previous.map_or(&[][..], |scheduler| scheduler.tasks.as_slice());
    let mut messages = Vec::new();
    for task in &current.tasks {
        let old = previous.iter().find(|old| old.id == task.id);
        if old.is_some_and(|old| {
            task.state == old.state
                && task.last_event == old.last_event
                && match task.state {
                    2 => task.exit_code == old.exit_code,
                    3 => (task.cause, task.pc, task.address) == (old.cause, old.pc, old.address),
                    5 => task.pc == old.pc,
                    _ => true,
                }
        }) {
            continue;
        }
        let mut message = format!("Task {} · {}", task.id, task.state_name());
        if let Some(detail) = task_details(task) {
            message.push_str(&format!(" · {detail}"));
        }
        if let Some(event) = task.last_event {
            message.push_str(&format!(" · last event {event}"));
        }
        messages.push(message);
    }
    for old in previous {
        if !current.tasks.iter().any(|task| task.id == old.id) {
            messages.push(format!("Task {} is no longer listed", old.id));
        }
    }
    messages
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recording_writes_independent_json_lines_without_replacing_another_session() {
        let directory = std::env::temp_dir().join(format!(
            "nrios-activity-{}-{}",
            std::process::id(),
            unix_ms()
        ));
        fs::create_dir(&directory).unwrap();
        let mut first = Recording::create(&directory).unwrap();
        let second = Recording::create(&directory).unwrap();
        assert_ne!(first.path, second.path);
        let path = first.path.clone();
        first.write("BUILD", "line one\nخط دوم").unwrap();
        first.write("TASK", "Task 7 exited").unwrap();
        first.finish().unwrap();
        let contents = fs::read_to_string(path).unwrap();
        let entries: Vec<serde_json::Value> = contents
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0]["level"], "BUILD");
        assert_eq!(entries[0]["message"], "line one\nخط دوم");
        assert_eq!(entries[1]["message"], "Task 7 exited");
        assert!(entries[0]["unix_ms"].is_u64());
        second.finish().unwrap();
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn task_capture_ignores_slice_churn_and_records_terminal_details() {
        let initial = Scheduler {
            isolated: false,
            tasks: vec![Task {
                id: 7,
                state: 1,
                exit_code: 0,
                cause: 0,
                pc: 0,
                address: 0,
                quanta: 0,
                last_event: None,
            }],
        };
        assert_eq!(task_changes(None, &initial), ["Task 7 · Runnable"]);
        let mut current = initial.clone();
        current.tasks[0].quanta = 4;
        assert!(task_changes(Some(&initial), &current).is_empty());
        current.tasks[0].last_event = Some(21);
        assert_eq!(
            task_changes(Some(&initial), &current),
            ["Task 7 · Runnable · last event 21"]
        );
        current.tasks[0].state = 3;
        current.tasks[0].pc = 0x20001000;
        current.tasks[0].cause = 42;
        assert_eq!(
            task_changes(Some(&initial), &current),
            ["Task 7 · Faulted · cause 42 · PC 0x20001000 · address 0x00000000 · last event 21"]
        );
        assert!(task_changes(Some(&current), &current).is_empty());
    }
}

fn task_details(task: &Task) -> Option<String> {
    match task.state {
        2 => Some(format!("exit code {}", task.exit_code)),
        3 => Some(format!(
            "cause {} · PC {:#010x} · address {:#010x}",
            task.cause, task.pc, task.address
        )),
        5 => Some(format!("PC {:#010x}", task.pc)),
        _ => None,
    }
}
