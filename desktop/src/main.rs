mod activity;
mod backup;
mod boards;
mod build;
mod build_locations;
mod debugger;
mod debug_source;
mod dependency_plan;
mod device;
mod event_view;
mod firmware;
mod install_plan;
mod native_debug;
mod native_view;
mod project;
mod resources;
mod studio;
mod theme;
mod workspace;

use std::path::PathBuf;

use eframe::egui;

fn main() -> eframe::Result {
    let mut args = std::env::args_os().skip(1);
    let first = args.next();
    if let Some(flag @ ("--backup-apps" | "--inspect-backup" | "--extract-backup" | "--plan-restore")) =
        first.as_deref().and_then(std::ffi::OsStr::to_str)
    {
        let input = args.next().map(PathBuf::from);
        let output = args.next().map(PathBuf::from);
        if input.is_none() || (flag == "--inspect-backup") != output.is_none() || args.next().is_some() {
            eprintln!("Usage: nrios-studio --backup-apps <serial:PORT|qemu:PORT> <new.nrbk>");
            eprintln!("       nrios-studio --inspect-backup <backup.nrbk>");
            eprintln!("       nrios-studio --extract-backup <backup.nrbk> <new-directory>");
            eprintln!("       nrios-studio --plan-restore <backup.nrbk> <serial:PORT|qemu:PORT>");
            std::process::exit(2);
        }
        let input = input.unwrap();
        let result = match flag {
            "--backup-apps" => (|| {
                let mut client = backup_client(&input)?;
                let backup = backup::capture(&mut client)?;
                backup.save(&output.unwrap())?;
                Ok(backup.summary())
            })(),
            "--inspect-backup" => backup::Backup::load(&input).map(|backup| backup.summary()),
            "--extract-backup" => backup::Backup::load(&input).and_then(|backup| {
                let destination = output.unwrap();
                backup.extract(&destination)?;
                Ok(vec![format!("Extracted native packages to {}", destination.display())])
            }),
            "--plan-restore" => (|| {
                let backup = backup::Backup::load(&input)?;
                let mut client = backup_client(&output.unwrap())?;
                backup.restore_plan(&client.snapshot()?)
            })(),
            _ => unreachable!(),
        };
        match result {
            Ok(lines) => for line in lines { println!("{line}"); },
            Err(error) => {
                eprintln!("{error}");
                std::process::exit(1);
            }
        }
        return Ok(());
    }
    if first.as_deref() == Some(std::ffi::OsStr::new("--version")) {
        println!("NriOS Studio {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if first.as_deref() == Some(std::ffi::OsStr::new("--workspace-root")) {
        println!("{}", workspace_root(args.next()).display());
        return Ok(());
    }
    if first.as_deref() == Some(std::ffi::OsStr::new("--plan-install")) {
        let target = args.next().and_then(|value| {
            value.to_str()?.parse().ok().and_then(nrios_core::package::Target::from_architecture)
        });
        let (Some(target), Some(image), None) = (target, args.next(), args.next()) else {
            eprintln!("Usage: nrios-studio --plan-install <architecture ID> <merged-image.bin>");
            std::process::exit(2);
        };
        match install_plan::inspect(&PathBuf::from(image), target, None) {
            Ok(plan) => for line in plan.lines() { println!("{line}"); },
            Err(error) => {
                eprintln!("{error}");
                std::process::exit(1);
            }
        }
        return Ok(());
    }
    if let Some(flag @ ("--export-project" | "--import-project")) =
        first.as_deref().and_then(std::ffi::OsStr::to_str)
    {
        let (Some(input), Some(output), None) = (args.next(), args.next(), args.next()) else {
            eprintln!("Usage: nrios-studio --export-project <manifest.json> <new.nrproj>");
            eprintln!("       nrios-studio --import-project <bundle.nrproj> <new-project-directory>");
            std::process::exit(2);
        };
        let input = PathBuf::from(input);
        let output = PathBuf::from(output);
        let result = if flag == "--export-project" {
            project::Project::load(&input)
                .and_then(|project| project::export_bundle(&project, &output))
                .map(|()| output)
        } else {
            project::import_bundle(&input, &output).map(|project| project.path)
        };
        match result {
            Ok(path) => println!("{}", path.display()),
            Err(error) => {
                eprintln!("{error}");
                std::process::exit(1);
            }
        }
        return Ok(());
    }
    if first.as_deref() == Some(std::ffi::OsStr::new("--plan-dependencies")) {
        let target = args.next().and_then(|value| {
            value.to_str()?.parse().ok().and_then(nrios_core::package::Target::from_architecture)
        });
        let (Some(target), Some(manifest), Some(catalog), endpoint, None) =
            (target, args.next(), args.next(), args.next(), args.next())
        else {
            eprintln!("Usage: nrios-studio --plan-dependencies <architecture ID> <manifest.json> <catalog.json> [serial:PORT|qemu:PORT]");
            std::process::exit(2);
        };
        let result = (|| {
            let project = project::Project::load(&PathBuf::from(manifest))?;
            let plan = dependency_plan::read_plan(&project, target, &PathBuf::from(catalog))?;
            let inventory = endpoint.map(|value| {
                let mut client = backup_client(&PathBuf::from(value))?;
                dependency_plan::inventory(&mut client, target)
            }).transpose()?;
            Ok::<_, String>(plan.lines(inventory.as_deref()))
        })();
        match result {
            Ok(lines) => for line in lines { println!("{line}"); },
            Err(error) => {
                eprintln!("{error}");
                std::process::exit(1);
            }
        }
        return Ok(());
    }
    if first.as_deref() == Some(std::ffi::OsStr::new("--build-project")) {
        let target = args.next().and_then(|value| {
            value
                .to_str()?
                .parse()
                .ok()
                .and_then(nrios_core::package::Target::from_architecture)
        });
        let (Some(target), Some(manifest)) = (target, args.next()) else {
            eprintln!(
                "Usage: nrios-studio --build-project <architecture ID> <manifest.json> [repository path]"
            );
            std::process::exit(2);
        };
        let root = workspace_root(args.next());
        let result = project::Project::load(&root.join(manifest)).and_then(|project| {
            build::build_project(&root, &project, &project.spec(target), &environment_tools())
        });
        match result {
            Ok(artifact) => println!("{}", artifact.path.display()),
            Err(error) => {
                eprintln!("{error}");
                std::process::exit(1);
            }
        }
        return Ok(());
    }
    if first.as_deref() == Some(std::ffi::OsStr::new("--build-firmware")) {
        let target = args.next().and_then(|value| {
            value
                .to_str()?
                .parse()
                .ok()
                .and_then(nrios_core::package::Target::from_architecture)
        });
        let Some(target) = target else {
            eprintln!("Usage: nrios-studio --build-firmware <architecture ID> [repository path]");
            std::process::exit(2);
        };
        let root = workspace_root(args.next());
        let tools = environment_tools();
        match firmware::build(&root, target, &tools) {
            Ok(result) => println!("{}", result.path.display()),
            Err(error) => {
                eprintln!("{error}");
                std::process::exit(1);
            }
        }
        return Ok(());
    }
    let root = workspace_root(first);
    eframe::run_native(
        "NriOS Studio",
        eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default()
                .with_inner_size([1280.0, 800.0])
                .with_min_inner_size([900.0, 620.0]),
            renderer: eframe::Renderer::Glow,
            ..Default::default()
        },
        Box::new(move |context| Ok(Box::new(studio::Studio::new(context, root)))),
    )
}

fn backup_client(endpoint: &std::path::Path) -> Result<device::Client, String> {
    let endpoint = endpoint.to_str().ok_or("Endpoint must be UTF-8")?;
    let endpoint = if let Some(port) = endpoint.strip_prefix("serial:").filter(|p| !p.is_empty()) {
        device::Endpoint::Serial(port.into())
    } else if let Some(port) = endpoint.strip_prefix("qemu:").and_then(|p| p.parse::<u16>().ok()).filter(|p| *p != 0) {
        device::Endpoint::Emulator(port)
    } else {
        return Err("Use serial:PORT or qemu:PORT for a loopback emulator".into());
    };
    device::Client::open(&endpoint)
}

fn environment_tools() -> build::Tools {
    let tool = |name, default: &str| std::env::var(name).unwrap_or_else(|_| default.into());
    build::Tools {
        rustc: tool("RUSTC", "rustc"),
        clang: tool("CLANG", "clang"),
        avr_gcc: tool("AVR_GCC", "avr-gcc"),
        xtensa_gcc: tool("NRIOS_XTENSA_GCC", "xtensa-esp32-elf-gcc"),
        xtensa_s3_gcc: tool("NRIOS_XTENSA_S3_GCC", "xtensa-esp32s3-elf-gcc"),
    }
}

fn workspace_root(path: Option<std::ffi::OsString>) -> PathBuf {
    let root = path.map(PathBuf::from).unwrap_or_else(|| {
        let cwd = std::env::current_dir().ok();
        let executable = std::env::current_exe().ok();
        let root = executable.as_deref().and_then(std::path::Path::parent);
        [cwd.as_deref(), root, root.and_then(std::path::Path::parent)]
            .into_iter().flatten()
            .find(|path| path.join("sdk/rv32-app.ld").is_file() && path.join("firmware/partitions.csv").is_file())
            .map(std::path::Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(".."))
    });
    let absolute = std::path::absolute(&root).unwrap_or(root);
    absolute.canonicalize().unwrap_or(absolute)
}

#[cfg(test)]
mod tests {
    use crate::dependency_plan;
    use std::fs;
    use std::path::PathBuf;

    use nrios_core::gpio::{Config, Mode, Pull};
    use nrios_core::package::Target;

    use crate::build::{self, Language, Spec, Tools};
    use crate::device::{Client, Endpoint, Gpio};

    #[test]
    #[ignore = "requires ESP32-C3/C6 QEMU and Clang/LLD"]
    fn native_studio_independent_projects() {
        let stage = std::env::var("NRIOS_PROJECT_TEST_STAGE").unwrap();
        let architecture = std::env::var("NRIOS_TEST_ARCH").unwrap().parse().unwrap();
        let target = Target::from_architecture(architecture).unwrap();
        let port = std::env::var("NRIOS_TEST_PORT").unwrap().parse().unwrap();
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .to_path_buf();
        let mut client = Client::open(&Endpoint::Emulator(port)).unwrap();
        assert_eq!(client.snapshot().unwrap().info.target(), Some(target));
        if stage == "verify" {
            let installed = client.apps().unwrap();
            assert!(installed.iter().any(|app| app.id == 61 && app.version == 2));
            assert!(installed.iter().any(|app| app.id == 62 && app.version == 1));
            assert_eq!(client.run(62).unwrap().events, [701]);
            let rebooted = client.snapshot().unwrap();
            let a = Spec { id: 61, version: 2, stack: 128, name: "Project A".into(), target };
            let b = Spec { id: 62, version: 1, stack: 128, name: "Project B".into(), target };
            let status = crate::workspace::device_status;
            assert!(status(&a, Ok(target), Some(&rebooted)).contains("No tracked task"));
            assert!(status(&b, Ok(target), Some(&rebooted)).contains("Last task by ID: Exited"));
            assert_eq!(client.run(61).unwrap().events, [997]);
            client.remove(61).unwrap();
            assert_eq!(client.run(62).unwrap().events, [701]);
            assert!(client.kernel_capabilities().unwrap().unwrap().can_rename);
            let before = client.rename_token(62).unwrap();
            let renamed = client.rename_application(before.clone(), "Project Renamed").unwrap();
            assert_eq!(renamed.name, "Project Renamed");
            assert!(client.rename_application(before, "Stale").unwrap_err().contains("revision changed"));
            assert_eq!(client.run(62).unwrap().events, [701]);
            return;
        }
        assert_eq!(stage, "build");
        let work = PathBuf::from(std::env::var_os("NRIOS_PROJECT_TEST_DIR").unwrap());
        let a = Spec {
            id: 61,
            version: 1,
            stack: 128,
            name: "Project A".into(),
            target,
        };
        let b = Spec {
            id: 62,
            version: 1,
            stack: 128,
            name: "Project B".into(),
            target,
        };
        let before = client.snapshot().unwrap();
        let status = crate::workspace::device_status;
        assert!(status(&a, Ok(target), None).contains("Connect"));
        assert!(status(&a, Ok(Target::Rp2040), Some(&before)).contains("differs"));
        assert!(status(&a, Ok(target), Some(&before)).contains("Not installed"));
        let mut project_a =
            crate::project::Project::create_example(&work.join("project A/nrios-project.json"), &a)
                .unwrap();
        let mut project_b =
            crate::project::Project::create_example(&work.join("project B/nrios-project.json"), &b)
                .unwrap();
        let tools = super::environment_tools();
        use crate::device::ProjectTaskAction::{Pause, Resume, Start, Stop};
        let build_spinner = |label: &str, spec: &Spec| {
            let project = crate::project::Project::create_example(
                &work.join(label).join("nrios-project.json"), spec,
            ).unwrap();
            let acquire = if spec.id == a.id {
                "  if (nrios_pin_claim(10, 1) != NRIOS_PIN_OK) return 11;
  if (nrios_bus_claim(NRIOS_BUS_I2C, 0x48) != NRIOS_BUS_OK) return 12;
"
            } else {
                ""
            };
            let source = format!(concat!(
                "#include \"nrios_app.h\"\n#include \"nrios_riscv.h\"\n",
                "int32_t nrios_app_main(nrios_emit_fn emit, void *ctx) {{\n",
                "{}  for (;;) __asm__ volatile (\"nop\");\n",
                "}}\n",
            ), acquire);
            fs::write(project.root.join("main.c"), source).unwrap();
            build::build_project(&root, &project, spec, &tools).unwrap()
        };
        let spinner_a = build_spinner("spinner A", &a);
        let spinner_b = build_spinner("spinner B", &b);
        assert!(client.control_project_task(&a, Start).unwrap_err().contains("not installed"));
        client.install_project(&spinner_a.payload).unwrap();
        client.install_project(&spinner_b.payload).unwrap();
        let other_target = Spec { target: Target::Rp2040, ..a.clone() };
        assert!(client.control_project_task(&other_target, Start).unwrap_err().contains("target or ABI"));
        let other_name = Spec { name: "Other A".into(), ..a.clone() };
        assert!(client.control_project_task(&other_name, Start).unwrap_err().contains("name or version"));
        assert!(client.control_project_task(&a, Pause).unwrap_err().contains("current task state"));
        assert_eq!(client.control_project_task(&a, Start).unwrap().state_of(a.id), Some(1));
        assert_eq!(client.control_project_task(&b, Start).unwrap().state_of(b.id), Some(1));
        use crate::resources::{Report, Slots};
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let occupied = loop {
            let snapshot = client.snapshot().unwrap();
            let report = Report::from_snapshot(&snapshot);
            assert_eq!(report.slots, Slots::Reported { used: 2, total: 2, free: 0 });
            if report.applications[0].gpio_leases == Some(1) && report.applications[0].bus_leases == Some(1) {
                assert_eq!(report.applications[1].gpio_leases, Some(0));
                assert_eq!(report.applications[1].bus_leases, Some(0));
                assert_eq!(report.declared_stack_bytes, 256);
                assert_eq!(report.code_bytes, (spinner_a.code_bytes + spinner_b.code_bytes) as u64);
                break snapshot;
            }
            assert!(std::time::Instant::now() < deadline, "Expected holder GPIO and I2C leases");
        };
        let stale = Spec { version: 2, ..a.clone() };
        assert!(client.control_project_task(&stale, Stop).unwrap_err().contains("name or version"));
        let paused = client.control_project_task(&a, Pause).unwrap();
        assert_eq!(paused.state_of(a.id), Some(6));
        assert_eq!(paused.state_of(b.id), Some(1));
        assert!(occupied.i2c_modules.iter().any(|entry| entry.chip == nrios_core::i2c_modules::Chip::Tmp102));
        assert!(client.tmp102(0x48).unwrap_err().contains("leased"));

        assert!(client.control_project_task(&a, Pause).unwrap_err().contains("current task state"));
        let resumed = client.control_project_task(&a, Resume).unwrap();
        assert_eq!(resumed.state_of(a.id), Some(1));
        assert_eq!(resumed.state_of(b.id), Some(1));
        let stopped = client.control_project_task(&a, Stop).unwrap();
        assert_eq!(stopped.state_of(a.id), Some(4));
        assert_eq!(stopped.state_of(b.id), Some(1));
        // A spinning peer may naturally exhaust its 64-slice budget during
        // cleanup. It was still runnable after the operation under test.
        if let Err(error) = client.control_project_task(&b, Stop) {
            assert!(error.contains("current task state"), "{error}");
            assert_eq!(client.scheduler().unwrap().unwrap().state_of(b.id), Some(5));
        }
        // Rendering and report checks use the captured snapshot. Do these
        // after pause/resume so GUI work cannot consume the guest's budget.
        crate::studio::Studio::assert_resources_render(&root, occupied.clone());
        let mut incomplete = occupied;
        incomplete.info.flash = 0;
        incomplete.info.storage = 0;
        incomplete.ownership = None;
        incomplete.bus_ownership = None;
        let unknown = Report::from_snapshot(&incomplete);
        assert!(unknown.chip_flash.is_none());
        assert!(unknown.storage_region_bytes.is_none());
        assert!(unknown.applications[0].gpio_leases.is_none());
        assert!(unknown.applications[0].bus_leases.is_none());
        incomplete.info.slots = 1;
        assert_eq!(Report::from_snapshot(&incomplete).slots, Slots::Inconsistent { listed: 2, advertised: 1 });
        let after_stop = Report::from_snapshot(&client.snapshot().unwrap());
        assert_eq!(after_stop.applications[0].gpio_leases, Some(0));
        assert_eq!(after_stop.applications[0].bus_leases, Some(0));
        client.remove(a.id).unwrap();
        let after_remove = Report::from_snapshot(&client.snapshot().unwrap());
        assert_eq!(after_remove.slots, Slots::Reported { used: 1, total: 2, free: 1 });
        assert_eq!(after_remove.applications[0].id, b.id);

        client.remove(b.id).unwrap();
        let required = crate::project::Dependency { id: b.id, min_version: 1, max_version: Some(1) };
        project_a.save_configuration(&a, std::slice::from_ref(&required)).unwrap();
        let source_archive = work.join("project A.nrproj");
        crate::project::export_bundle(&project_a, &source_archive).unwrap();
        let original_directory = project_a.root.clone();
        project_a = crate::project::import_bundle(&source_archive, &work.join("Moved project A")).unwrap();
        fs::remove_dir_all(original_directory).unwrap();
        assert_eq!(client.apps().unwrap().len(), 0, "Import never deploys code");
        let built_a = build::build_project(&root, &project_a, &a, &tools).unwrap();
        let built_b = build::build_project(&root, &project_b, &b, &tools).unwrap();
        assert_eq!(project_a.dependencies(), &[required]);
        let catalog = work.join("dependencies.json");
        fs::write(&catalog, serde_json::json!({"schema": 1, "peers": [{
            "id": b.id, "version": b.version, "architecture": target.architecture(),
            "dependencies": []
        }]}).to_string()).unwrap();
        let plan = dependency_plan::read_plan(&project_a, target, &catalog).unwrap();
        let before = client.apps().unwrap();
        let inventory = dependency_plan::inventory(&mut client, target).unwrap();
        assert!(plan.lines(Some(&inventory))[1].contains("not installed"));
        assert_eq!(client.apps().unwrap(), before);
        let wrong_target = if target == nrios_core::package::Target::Esp32C6 { nrios_core::package::Target::Esp32C3 } else { nrios_core::package::Target::Esp32C6 };
        assert!(dependency_plan::inventory(&mut client, wrong_target).unwrap_err().contains("does not match"));

        assert!(client.deploy_project(&built_a.payload, &project_a).unwrap_err().contains("not installed"));
        assert!(client.apps().unwrap().is_empty());
        let newer_b = Spec { version: 2, ..b.clone() };
        project_b.save_metadata(&newer_b).unwrap();
        let mismatched = build::build_project(&root, &project_b, &newer_b, &tools).unwrap();
        client.deploy_project(&mismatched.payload, &project_b).unwrap();
        assert!(client.deploy_project(&built_a.payload, &project_a).unwrap_err().contains("Incompatible dependency"));
        assert_eq!(client.apps().unwrap().iter().map(|app| (app.id, app.version)).collect::<Vec<_>>(), [(b.id, 2)]);
        assert_eq!(client.run(b.id).unwrap().events, [701]);
        project_b.save_metadata(&b).unwrap();
        assert_eq!(client.deploy_project(&built_b.payload, &project_b).unwrap().id, 62);
        let before = client.apps().unwrap();
        let inventory = dependency_plan::inventory(&mut client, target).unwrap();
        assert!(plan.lines(Some(&inventory))[1].contains("installed revision matches"));
        assert_eq!(client.apps().unwrap(), before);

        assert_eq!(client.deploy_project(&built_a.payload, &project_a).unwrap().id, 61);
        assert_eq!(client.run(61).unwrap().events, [701]);
        assert_eq!(client.run(62).unwrap().events, [701]);
        let boot = client.set_autostart(a.id, true).unwrap();
        let token = boot.retries.unwrap().into_iter().find(|rule| rule.id == a.id).unwrap();
        assert_eq!(token.limit, 0);
        let saved_boot = client.set_boot_retry(token, 2).unwrap();
        assert_eq!(saved_boot.retries.unwrap()[0].limit, 2);
        let deployed = client.snapshot().unwrap();
        assert!(status(&a, Ok(target), Some(&deployed)).contains("same version number"));
        assert!(status(&b, Ok(target), Some(&deployed)).contains("same version number"));
        let extra = Spec {
            id: 63,
            name: "Project extra".into(),
            ..b.clone()
        };
        let extra_project =
            crate::project::Project::create_example(&work.join("extra/nrios-project.json"), &extra)
                .unwrap();
        let extra_artifact = build::build_project(&root, &extra_project, &extra, &tools).unwrap();
        let error = client.install_project(&extra_artifact.payload).unwrap_err();
        assert!(error.contains("slot") || error.contains("space"), "{error}");
        assert_eq!(client.apps().unwrap().len(), 2);
        let conflict = Spec {
            id: 61,
            version: 2,
            ..b.clone()
        };
        let wrong = crate::project::Project::create_example(
            &work.join("collision/nrios-project.json"),
            &conflict,
        )
        .unwrap();
        let wrong = build::build_project(&root, &wrong, &conflict, &tools).unwrap();
        assert!(
            client
                .install_project(&wrong.payload)
                .unwrap_err()
                .contains("different app")
        );
        assert!(status(&conflict, Ok(target), Some(&deployed)).contains("ID conflict"));
        let next = Spec { version: 2, ..a.clone() };
        assert!(status(&next, Ok(target), Some(&deployed)).contains("project version is newer"));
        project_a.save_metadata(&next).unwrap();
        let source = project_a.root.join("value.cpp");
        fs::write(
            &source,
            "#include \"value.h\"
uint32_t value(void) { return 997; }
",
        )
        .unwrap();
        let replacement = build::build_project(&root, &project_a, &next, &tools).unwrap();
        assert_eq!(
            client
                .deploy_project(&replacement.payload, &project_a)
                .unwrap()
                .version,
            2
        );
        assert_eq!(client.run(61).unwrap().events, [997]);
        assert_eq!(client.run(62).unwrap().events, [701]);
        let updated = client.snapshot().unwrap();
        assert!(updated.autostart.as_ref().unwrap().selected.is_empty());
        assert!(client.set_boot_retry(token, 1).is_err());

        assert!(status(&a, Ok(target), Some(&updated)).contains("device version is newer"));
        assert!(status(&next, Ok(target), Some(&updated)).contains("same version number"));
        fs::write(&source, "broken C++ source").unwrap();
        let error = build::build_project(&root, &project_a, &next, &tools).unwrap_err();
        assert!(error.contains("Compile value.cpp"), "{error}");
        assert_eq!(client.run(61).unwrap().events, [997]);
    }

    #[test]
    #[ignore = "requires ESP32-C3 QEMU and all app compilers on PATH"]
    fn native_studio_toolchains_and_device() {
        let target = std::env::var("NRIOS_TEST_ARCH")
            .ok()
            .and_then(|value| value.parse().ok())
            .and_then(Target::from_architecture)
            .unwrap_or(Target::Esp32C3);
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .to_path_buf();
        let work = root.join("build/studio-test-source");
        fs::create_dir_all(&work).unwrap();
        let tools = Tools {
            rustc: "rustc".into(),
            clang: "clang".into(),
            avr_gcc: "avr-gcc".into(),
            xtensa_gcc: std::env::var("NRIOS_XTENSA_GCC")
                .unwrap_or_else(|_| "xtensa-esp32-elf-gcc".into()),
            xtensa_s3_gcc: std::env::var("NRIOS_XTENSA_S3_GCC")
                .unwrap_or_else(|_| "xtensa-esp32s3-elf-gcc".into()),
        };
        let mut apps = Vec::new();
        for (index, language) in [
            Language::Rust,
            Language::C,
            Language::Cpp,
            Language::Assembly,
        ]
        .into_iter()
        .enumerate()
        {
            let (file, source) = language.template(target);
            let path = work.join(file);
            fs::write(&path, source).unwrap();
            let spec = Spec {
                id: index as u32 + 11,
                version: 1,
                stack: 512,
                name: format!("Studio {index}"),
                target,
            };
            let app = build::build(&root, &path, language, &spec, &tools).unwrap();
            apps.push(app);
        }

        let port = std::env::var("NRIOS_TEST_PORT").unwrap().parse().unwrap();
        let mut client = Client::open(&Endpoint::Emulator(port)).unwrap();
        let mut snapshot = client.snapshot().unwrap();
        assert_eq!(snapshot.info.target(), Some(target));
        let kernel = snapshot
            .kernel
            .expect("RV32 scheduler capability discovery");
        assert_eq!(
            (kernel.min_weight, kernel.max_weight, kernel.mailbox_depth),
            (1, 4, 4)
        );
        assert_eq!(kernel.max_restarts, 3);
        assert!(kernel.can_export);
        let prefs = snapshot
            .module_preferences
            .expect("ESP saved module configuration");
        assert_eq!(prefs.settings.bytes(), [3, 0x76, 0x3c]);
        assert_eq!(prefs.generation, 0);
        let saved = client.save_module_preferences([1, 0x77, 0x3d]).unwrap();
        assert_eq!(saved.settings.bytes(), [1, 0x77, 0x3d]);
        assert_eq!(client.module_preferences().unwrap().unwrap().generation, 1);
        assert!(
            client
                .ssd1306_saved("A", "")
                .unwrap_err()
                .contains("disabled")
        );
        assert_eq!(
            client
                .save_module_preferences([3, 0x76, 0x3c])
                .unwrap()
                .generation,
            2
        );
        let owners = snapshot
            .ownership
            .as_ref()
            .expect("ESP GPIO ownership support");
        assert!(owners.app_claims);
        assert!(owners.pins.contains(&(10, crate::device::PinOwner::Free)));
        let buses = snapshot
            .bus_ownership
            .as_ref()
            .expect("ESP I²C/SPI ownership support");
        assert!(buses.app_claims);
        assert!(buses.leases.is_empty());
        let autostart = snapshot
            .autostart
            .as_ref()
            .expect("ESP development boot partition");
        assert_eq!(autostart.state, 0);
        assert!(autostart.selected.is_empty());
        assert!(client.recovery_info().unwrap().is_empty());
        assert!(client.crash_history().unwrap().is_empty());

        use nrios_core::ecm::{
            DEBUG_DISABLE_FUSE, ESP_FLASH_ENCRYPTION, ESP_SOFT_JTAG_DISABLE, ESP_USB_JTAG_DISABLE,
            SECURE_BOOT_FUSE, Source,
        };
        let report = snapshot.ecm.unwrap();
        let source = if target == Target::Esp32C6 {
            Source::Esp32C6Efuse
        } else {
            Source::Esp32C3Efuse
        };
        assert_eq!(report.source, source);
        assert_eq!(report.boot, None);
        assert_eq!(report.chained, None);
        for flag in [
            SECURE_BOOT_FUSE,
            ESP_FLASH_ENCRYPTION,
            DEBUG_DISABLE_FUSE,
            ESP_USB_JTAG_DISABLE,
            ESP_SOFT_JTAG_DISABLE,
        ] {
            assert_eq!(report.flag(flag), Some(false));
        }
        assert_eq!(snapshot.apps.len(), 0);
        let bus = snapshot.i2c.unwrap();
        let (sda, scl) = if target == Target::Esp32C6 { (6, 7) } else { (4, 5) };
        assert_eq!((bus.sda, bus.scl, bus.write_limit, bus.read_limit), (sda, scl, 16, 16));
        assert_eq!(snapshot.bme280, Some([0x76, 0x77]));
        assert_eq!(snapshot.ssd1306.unwrap().addresses, [0x3c, 0x3d]);
        for error in [client.bme280_sample(0x76).unwrap_err(), client.ssd1306_show(0x3d, "Ready", "NriOS").unwrap_err()] {
            assert!(matches!(error.as_str(), "I²C transaction timed out" | "I²C device did not acknowledge"));
        }
        let spi = snapshot.spi.unwrap();
        let pins = if target == Target::Esp32C6 { (18, 19, 20, 21) } else { (6, 7, 0, 1) };
        assert_eq!((spi.sck, spi.mosi, spi.miso, spi.cs), pins);
        assert_eq!((spi.clock_hz, spi.max_bytes), (500_000, 32));
        assert_eq!(client.spi_transfer(3, &[0x9f, 0x00]).unwrap(), vec![0; 2]);
        let (pwm_pin, adc_pin) = if target == Target::Esp32C6 { (22, 0) } else { (10, 3) };
        let idle = snapshot.pwm.unwrap();
        assert_eq!((idle.pin, idle.frequency_hz, idle.active), (pwm_pin, 1_000, false));
        let pwm = client.pwm_write(128).unwrap();
        assert_eq!((pwm.pin, pwm.frequency_hz, pwm.duty, pwm.active), (pwm_pin, 1_000, 128, true));
        let adc = snapshot.adc.unwrap();
        assert_eq!((adc.pin, adc.bits, adc.reference), (adc_pin, 12, 2));
        assert_eq!(client.adc_read().unwrap_err(), "ADC conversion failed");
        for (index, (artifact, event)) in apps.iter().zip([202, 101, 303, 404]).enumerate() {
            let app = client.install_checked(&artifact.payload).unwrap();
            assert_eq!(app.id, index as u32 + 11);
            assert_eq!(
                client.set_autostart(app.id, true).unwrap().selected,
                [app.id]
            );
            assert!(
                client
                    .set_autostart(app.id, false)
                    .unwrap()
                    .selected
                    .is_empty()
            );
            assert_eq!(client.export_package(app.id).unwrap(), artifact.payload);
            let result = client.run(app.id).unwrap();
            assert_eq!(result.events, [event]);
            client.remove(app.id).unwrap();
        }
        let Gpio::Supported(pins) = &snapshot.gpio else {
            panic!("missing GPIO catalog")
        };
        assert_eq!(pins.len(), 2);
        let pin_number = pins[0].number;
        let config = Config {
            mode: Mode::Output,
            initial_high: true,
            pull: Pull::Floating,
        };
        let configured = client.configure(pin_number, config).unwrap();
        assert_eq!(configured[0].config, config);
        assert!(configured[0].high);
        assert!(!client.write_gpio(pin_number, false).unwrap()[0].high);
        snapshot = client.snapshot().unwrap();
        assert!(snapshot.apps.is_empty());
    }

    #[test]
    #[ignore = "requires the read-only Netduino2 probe in QEMU"]
    fn native_studio_netduino2_probe() {
        let port = std::env::var("NRIOS_TEST_PORT").unwrap().parse().unwrap();
        let mut client = Client::open(&Endpoint::Emulator(port)).unwrap();
        let snapshot = client.snapshot().unwrap();
        assert_eq!(snapshot.info.target(), None);
        assert!(snapshot.info.label().contains("QEMU probe"));
        assert_eq!((snapshot.info.abi, snapshot.info.slots, snapshot.info.storage), (0, 0, 0));
        assert_eq!((snapshot.info.flash, snapshot.info.sram), (1_048_576, 131_072));
        assert!(snapshot.apps.is_empty() && snapshot.security.is_none() && snapshot.scheduler.is_none());
    }

    #[test]
    #[ignore = "requires a configured AVR or Cortex-M simulator and its compilers"]
    fn native_studio_secondary_target() {
        let architecture = std::env::var("NRIOS_TEST_ARCH").unwrap().parse().unwrap();
        let target = Target::from_architecture(architecture).unwrap();
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .to_path_buf();
        let work = root
            .join("build/studio-test-source")
            .join(format!("target-{architecture}"));
        fs::create_dir_all(&work).unwrap();
        let tools = Tools {
            rustc: "rustc".into(),
            clang: "clang".into(),
            avr_gcc: "avr-gcc".into(),
            xtensa_gcc: std::env::var("NRIOS_XTENSA_GCC")
                .unwrap_or_else(|_| "xtensa-esp32-elf-gcc".into()),
            xtensa_s3_gcc: std::env::var("NRIOS_XTENSA_S3_GCC")
                .unwrap_or_else(|_| "xtensa-esp32s3-elf-gcc".into()),
        };
        let port = std::env::var("NRIOS_TEST_PORT").unwrap().parse().unwrap();
        let mut client = Client::open(&Endpoint::Emulator(port)).unwrap();
        let snapshot = client.snapshot().unwrap();
        assert_eq!(snapshot.info.target(), Some(target));
        let board = match target {
            Target::Rp2040 => Some(crate::boards::Board::Pico),
            Target::Rp2350Arm | Target::Rp2350Riscv => Some(crate::boards::Board::Pico2),
            _ => None,
        };
        if let Some(board) = board {
            assert!(board.overlay(Some(&snapshot)).is_some());
            let wrong_board = if board == crate::boards::Board::Pico {
                crate::boards::Board::Pico2
            } else {
                crate::boards::Board::Pico
            };
            assert!(wrong_board.overlay(Some(&snapshot)).is_none());
            let mut unsupported = snapshot.clone();
            unsupported.info.abi += 1;
            assert!(board.overlay(Some(&unsupported)).is_none());
            if target == Target::Rp2040 {
                let gpio = crate::boards::pin(31).unwrap();
                assert_eq!(gpio, crate::boards::Pin::Gpio(26));
                assert!(crate::boards::runtime_roles(26, &snapshot).iter().any(|role| role.contains("ADC: 12 bits")));
                assert!(crate::boards::runtime_roles(4, &snapshot).contains(&"Reported I²C SDA".into()));
                assert!(crate::boards::runtime_roles(11, &snapshot).contains(&"Reported SPI MOSI".into()));
            }
            crate::studio::Studio::assert_board_map_render(&root, snapshot.clone(), board);
        }
        let detected_target = crate::studio::Studio::detected_build_target(snapshot.clone());
        assert_eq!(detected_target, target);
        if build::supports_project(target) && !snapshot.app_flash_locked() {
            let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
            let dir = work.join(format!("Native projects {nonce}"));
            let a = Spec { id: 81, version: 1, stack: 128, name: "Project A".into(), target };
            let b = Spec { id: 82, version: 1, stack: 128, name: "Project B".into(), target };
            let mut first = crate::project::Project::create_example(&dir.join("first/nrios-project.json"), &a).unwrap();
            let second = crate::project::Project::create_example(&dir.join("second/nrios-project.json"), &b).unwrap();
            let app_a = build::build_project(&root, &first, &a, &tools).unwrap();
            let app_b = build::build_project(&root, &second, &b, &tools).unwrap();
            client.install_project(&app_a.payload).unwrap();
            client.install_project(&app_b.payload).unwrap();
            assert_eq!(client.run(a.id).unwrap().events, [701]);
            assert_eq!(client.run(b.id).unwrap().events, [701]);

            let next = Spec { version: 2, ..a };
            first.save_metadata(&next).unwrap();
            fs::write(first.root.join("value.cpp"), "#include \"value.h\"\nuint32_t value(void) { return 909; }\n").unwrap();
            let updated = build::build_project(&root, &first, &next, &tools).unwrap();
            assert_eq!(client.install_project(&updated.payload).unwrap().version, 2);
            assert_eq!(client.run(next.id).unwrap().events, [909]);
            assert_eq!(client.run(b.id).unwrap().events, [701]);
            if target.is_xtensa() {
                fs::write(first.root.join("main.c"), concat!(
                    "#include \"nrios_app.h\"\n#include \"value.h\"\n",
                    "int32_t nrios_app_main(nrios_emit_fn emit, void *ctx) {\n",
                    "    return emit(ctx, (uint32_t)(uintptr_t)&value);\n}\n",
                )).unwrap();
                let error = build::build_project(&root, &first, &next, &tools).unwrap_err();
                assert!(error.contains("absolute relocation"), "{error}");
                assert_eq!(client.run(next.id).unwrap().events, [909]);
            }
            client.remove(next.id).unwrap();
            assert_eq!(client.run(b.id).unwrap().events, [701]);
            client.remove(b.id).unwrap();
            fs::remove_dir_all(dir).unwrap();
        }
        if target == Target::Rp2040 {
            let other = Target::Stm32f100rb;
            let (file, source) = Language::C.template(other);
            let path = work.join(format!("foreign-{file}"));
            fs::write(&path, source).unwrap();
            let artifact = build::build(
                &root,
                &path,
                Language::C,
                &Spec {
                    id: 99,
                    version: 1,
                    stack: 128,
                    name: "Foreign".into(),
                    target: other,
                },
                &tools,
            )
            .unwrap();
            assert!(
                client
                    .install_checked(&artifact.payload)
                    .unwrap_err()
                    .contains("Incompatible")
            );
            assert!(client.snapshot().unwrap().apps.is_empty());
        }
        if target.is_xtensa() {
            use nrios_core::ecm::{
                DEBUG_DISABLE_FUSE, ESP_FLASH_ENCRYPTION, ESP_SOFT_JTAG_DISABLE,
                ESP_USB_JTAG_DISABLE, SECURE_BOOT_FUSE, Source,
            };
            let report = snapshot.ecm.unwrap();
            let s3 = target == Target::Esp32S3;
            assert_eq!(report.source, if s3 { Source::Esp32S3Efuse } else { Source::Esp32Efuse });
            for flag in [SECURE_BOOT_FUSE, DEBUG_DISABLE_FUSE, ESP_FLASH_ENCRYPTION] {
                assert_eq!(report.flag(flag), Some(false));
            }
            for flag in [ESP_USB_JTAG_DISABLE, ESP_SOFT_JTAG_DISABLE] {
                assert_eq!(report.flag(flag), s3.then_some(false));
            }
            let bus = snapshot.i2c.unwrap();
            let (sda, scl) = if target == Target::Esp32Xtensa { (21, 22) } else { (8, 9) };
            assert_eq!((bus.sda, bus.scl, bus.write_limit, bus.read_limit), (sda, scl, 16, 16));
            let pwm = snapshot.pwm.unwrap();
            let pin = if s3 { 14 } else { 4 };
            assert_eq!((pwm.pin, pwm.frequency_hz, pwm.duty, pwm.active), (pin, 1000, 0, false));
            assert_eq!(client.pwm_write(128).unwrap_err(), "GPIO is unavailable for this operation");
            let adc = snapshot.adc.unwrap();
            assert_eq!((adc.pin, adc.bits, adc.reference), (if s3 { 6 } else { 34 }, 12, 2));
            assert_eq!(client.adc_read().unwrap_err(), "ADC conversion failed");
            assert_eq!(
                client.i2c_transfer(0x76, &[0xd0], 1).unwrap_err(),
                "GPIO is unavailable for this operation"
            );
            let spi = snapshot.spi.unwrap();
            let pins = if target == Target::Esp32Xtensa { (25, 23, 26, 27) } else { (12, 11, 13, 10) };
            assert_eq!((spi.sck, spi.mosi, spi.miso, spi.cs), pins);
            assert_eq!((spi.max_bytes, spi.clock_hz), (32, 500_000));
            assert_eq!(
                client.spi_transfer(3, &[0xa5]).unwrap_err(),
                "GPIO is unavailable for this operation"
            );
            assert_eq!(snapshot.bme280, Some([0x76, 0x77]));
            let display = snapshot.ssd1306.unwrap();
            assert_eq!(display.addresses, [0x3c, 0x3d]);
            assert_eq!((display.width, display.height, display.max_text), (128, 64, 16));
            assert_eq!(client.bme280_sample(0x76).unwrap_err(), "GPIO is unavailable for this operation");
            assert_eq!(
                client.ssd1306_show(0x3d, "Ready", "NriOS").unwrap_err(),
                "GPIO is unavailable for this operation"
            );
        }
        if target == Target::Rp2350Arm {
            let report = snapshot.ecm.unwrap();
            assert_eq!(report.source, nrios_core::ecm::Source::An505);
            assert_eq!(report.flag(nrios_core::ecm::SECURE_BOOT_FUSE), None);
            assert_eq!(report.boot, None);
        }
        if let Some(source) = match target {
            Target::Stm32f100rb => Some(nrios_core::ecm::Source::Stm32F100Fixture),
            Target::Stm32f405 => Some(nrios_core::ecm::Source::Stm32F405Fixture),
            _ => None,
        } {
            let report = snapshot.ecm.unwrap();
            assert_eq!(report, nrios_core::ecm::Report::new(source));
        }
        if target == Target::Stm32f405 && let Some(spi) = snapshot.spi {
            assert!(matches!(snapshot.gpio, Gpio::Unavailable(_)));
            assert_eq!((spi.sck, spi.mosi, spi.miso, spi.cs), (5, 7, 6, 4));
            assert_eq!(client.spi_transfer(3, &[0x9f, 0x00]).unwrap(), vec![0; 2]);
            let pwm = client.pwm_write(128).unwrap();
            assert_eq!((pwm.pin, pwm.frequency_hz, pwm.duty, pwm.active), (0x16, 1_000, 128, true));
            let adc = snapshot.adc.unwrap();
            assert_eq!((adc.pin, adc.bits, adc.reference), (0x10, 12, 2));
            assert_eq!(client.adc_read().unwrap_err(), "ADC conversion failed");
        }
        if target == Target::Stm32f100rb && let Some(spi) = snapshot.spi {
            assert_eq!((spi.sck, spi.mosi, spi.miso, spi.cs), (0x1d, 0x1f, 0x1e, 0x1c));
            assert_eq!(client.spi_transfer(3, &[0x9f, 0x00]).unwrap(), vec![0; 2]);
            assert!(snapshot.pwm.is_none());
            let adc = snapshot.adc.unwrap();
            assert_eq!((adc.pin, adc.bits, adc.reference), (0x20, 12, 2));
            assert_eq!(client.adc_read().unwrap_err(), "ADC conversion failed");
        }
        if matches!(target, Target::Stm32f100rb | Target::Stm32f405) && let Some(i2c) = snapshot.i2c {
            let (sda, scl) = if target == Target::Stm32f100rb { (0x17, 0x16) } else { (0x19, 0x18) };
            assert_eq!((i2c.sda, i2c.scl, i2c.write_limit, i2c.read_limit), (sda, scl, 16, 16));
            assert_eq!(snapshot.bme280, Some([0x76, 0x77]));
            assert_eq!(snapshot.ssd1306.unwrap().addresses, [0x3c, 0x3d]);
            assert_eq!(client.i2c_transfer(0x76, &[0xd0], 1).unwrap_err(), "I²C transaction timed out");
            assert_eq!(client.bme280_sample(0x76).unwrap_err(), "I²C transaction timed out");
            assert_eq!(client.ssd1306_show(0x3d, "Ready", "NriOS").unwrap_err(), "I²C transaction timed out");
        }
        if target == Target::Rp2040 {
            let bus = snapshot.i2c.unwrap();
            assert_eq!(
                (bus.sda, bus.scl, bus.write_limit, bus.read_limit),
                (4, 5, 16, 16)
            );
            assert_eq!(client.i2c_transfer(0x50, &[0x30], 2).unwrap(), [0x30, 0x31]);
            let spi = snapshot.spi.unwrap();
            assert_eq!(
                (spi.sck, spi.mosi, spi.miso, spi.cs, spi.max_bytes),
                (10, 11, 8, 9, 32)
            );
            assert_eq!(spi.clock_hz, 992_063);
            assert_eq!(client.spi_transfer(2, &[0x10, 0xab]).unwrap(), [0xb7, 0x0c]);
            assert_eq!(snapshot.bme280, Some([0x76, 0x77]));
            let sample = client.bme280_sample(0x76).unwrap();
            assert_eq!(sample.temperature_centi, 2508);
            assert_eq!(sample.pressure_pa, 100653);
            assert!((47498..=47538).contains(&sample.humidity_milli));
            let display = snapshot.ssd1306.unwrap();
            assert_eq!(display.addresses, [0x3c, 0x3d]);
            assert_eq!(
                (display.width, display.height, display.max_text),
                (128, 64, 16)
            );
            client.ssd1306_show(0x3c, "Ready", "NriOS").unwrap();
            let pixels = client.i2c_transfer(0x3e, &[44], 8).unwrap();
            assert!(pixels.iter().any(|&byte| byte != 0));
        }
        let is_avr = matches!(target, Target::Atmega328p | Target::Atmega2560);
        if is_avr {
            use nrios_core::ecm::{AVR_BOOTRST, AVR_DEBUG_ENABLE, AVR_SPIEN, SECURE_BOOT_FUSE, Source};
            let ecm = snapshot.ecm.unwrap();
            let nano = target == Target::Atmega328p;
            assert_eq!(ecm.source, if nano { Source::AvrNanoFixture } else { Source::AvrMegaFixture });
            assert_eq!(ecm.flag(AVR_BOOTRST), Some(nano));
            assert_eq!(ecm.flag(AVR_SPIEN), Some(true));
            assert_eq!(ecm.flag(AVR_DEBUG_ENABLE), Some(!nano));
            assert_eq!(ecm.flag(SECURE_BOOT_FUSE), None);
            if std::env::var_os("NRIOS_TEST_AVR_FLASH_LOCKED").is_some() {
                assert!(snapshot.app_flash_locked());
                let model = if nano { "atmega328p" } else { "atmega2560" };
                let package = fs::read(root.join(format!("build/avr/{model}/app-101.nra"))).unwrap();
                assert_eq!(
                    client.install(&package).unwrap_err(),
                    "AVR BLB01 locks application flash writes"
                );
                return;
            }
            assert!(!snapshot.app_flash_locked());
            assert!(!snapshot.scheduler.as_ref().unwrap().isolated);
            let bus = snapshot.i2c.unwrap();
            let twi_pins = if target == Target::Atmega328p {
                (18, 19)
            } else {
                (20, 21)
            };
            assert_eq!((bus.sda, bus.scl), twi_pins);
            assert_eq!((bus.write_limit, bus.read_limit), (16, 16));
            assert_eq!(client.i2c_transfer(0x54, &[0x30], 2).unwrap(), [0x30, 0x31]);
            assert_eq!(snapshot.bme280, Some([0x76, 0x77]));
            let sample = client.bme280_sample(0x76).unwrap();
            assert_eq!(sample.temperature_centi, 2508);
            assert_eq!(sample.pressure_pa, 100653);
            assert_eq!(sample.humidity_milli, 47515);
            let display = snapshot.ssd1306.unwrap();
            assert_eq!(display.addresses, [0x3c, 0x3d]);
            assert_eq!((display.width, display.height, display.max_text), (128, 64, 16));
            client.ssd1306_show(0x3c, "A", "B").unwrap();
            client.i2c_transfer(0x3e, &[0xfd, 2], 0).unwrap();
            assert_eq!(
                client.i2c_transfer(0x3e, &[60], 8).unwrap(),
                [0x7c, 0x7e, 0x13, 0x13, 0x7e, 0x7c, 0, 0]
            );
            let spi = snapshot.spi.unwrap();
            let pins = if target == Target::Atmega328p {
                (13, 11, 12, 10)
            } else {
                (52, 51, 50, 53)
            };
            assert_eq!((spi.sck, spi.mosi, spi.miso, spi.cs), pins);
            assert_eq!((spi.max_bytes, spi.clock_hz), (32, 1_000_000));
            assert_eq!(client.spi_transfer(2, &[0x10, 0xab]).unwrap(), [0xb7, 0x0c]);
            client
                .configure(
                    13,
                    Config {
                        mode: Mode::Input,
                        initial_high: false,
                        pull: Pull::Up,
                    },
                )
                .unwrap();
            if target == Target::Atmega328p {
                assert!(
                    client
                        .spi_transfer(0, &[0x10])
                        .unwrap_err()
                        .contains("already in use")
                );
            } else {
                assert_eq!(client.spi_transfer(0, &[0x10]).unwrap(), [0xb5]);
            }
            client.configure(13, Config::default()).unwrap();
            assert_eq!(client.spi_transfer(0, &[0x10]).unwrap(), [0xb5]);
        }
        let languages: &[(Language, u32)] = if target.is_thumb() || target == Target::Rp2350Riscv {
            &[
                (Language::Rust, 202),
                (Language::C, 101),
                (Language::Cpp, 303),
                (Language::Assembly, 404),
            ]
        } else {
            &[
                (Language::C, 101),
                (Language::Cpp, 303),
                (Language::Assembly, 404),
            ]
        };
        for (index, &(language, event)) in languages.iter().enumerate() {
            let (name, source) = language.template(detected_target);
            let path = work.join(name);
            fs::write(&path, source).unwrap();
            let id = (index + 1) as u32;
            let spec = Spec {
                id,
                version: 1,
                stack: 128,
                name: format!("Studio {id}"),
                target: detected_target,
            };
            let artifact = build::build(&root, &path, language, &spec, &tools).unwrap();
            assert_eq!(client.install_checked(&artifact.payload).unwrap().id, id);
            assert_eq!(client.run(id).unwrap().events, [event]);
            if index == 0
                && (target.is_thumb() || target.is_xtensa() || is_avr || target == Target::Rp2350Riscv)
            {
                let started = client.start(id).unwrap();
                assert!(
                    started
                        .tasks
                        .iter()
                        .any(|task| task.id == id && task.state == 1)
                );
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
                loop {
                    let scheduler = client.scheduler().unwrap().unwrap();
                    let task = scheduler.tasks.iter().find(|task| task.id == id).unwrap();
                    if task.state != 1 {
                        assert_eq!(task.state, 2);
                        assert_eq!(task.last_event, Some(event));
                        let changes = crate::activity::task_changes(Some(&started), &scheduler);
                        assert!(changes.iter().any(|line| line.starts_with(&format!("Task {id} · Exited"))
                            && line.ends_with(&format!("last event {event}"))));
                        break;
                    }
                    assert!(std::time::Instant::now() < deadline);
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            }
            client.remove(id).unwrap();
        }
        {
            let language = Language::Assembly;
            let (name, source) = language.template(target);
            let path = work.join(name);
            let (source, instruction, diagnosis) = if target.is_xtensa() {
                (source.replace("jx a8", "ill"), "ill", "raised an Xtensa exception")
            } else if is_avr {
                (
                    source.replace("ijmp", ".Lspin:\n    rjmp .Lspin"),
                    "rjmp .Lspin",
                    "exceeded its execution budget",
                )
            } else if target.is_thumb() {
                (source.replace("bx r2", "udf #0x42"), "udf #0x42", "raised HardFault")
            } else {
                (source.replace("jr t0", "unimp"), "unimp", "raised a RISC-V trap")
            };
            fs::write(&path, &source).unwrap();
            let mut spec = Spec {
                id: 21,
                version: 1,
                stack: 128,
                name: "Test fault".into(),
                target,
            };
            let artifact = build::build(&root, &path, language, &spec, &tools).unwrap();
            client.install(&artifact.payload).unwrap();
            if is_avr {
                let active = client.start(spec.id).unwrap();
                assert!(
                    active
                        .tasks
                        .iter()
                        .any(|task| task.id == spec.id && task.state == 1)
                );
                let stopped = client.stop(spec.id).unwrap();
                assert!(
                    stopped
                        .tasks
                        .iter()
                        .any(|task| task.id == spec.id && task.state == 4)
                );
            }
            let (error, location) = match client.run_with_location(spec.id, artifact.symbols.is_some()) {
                Err(error) => error,
                Ok(_) => panic!("The test application did not fault"),
            };
            assert!(error.starts_with(&format!("Application 21 {diagnosis} at PC 0x")));
            if std::env::var_os("NRIOS_REQUIRE_SOURCE_LOCATION").is_some() {
                let location = location.expect("Firmware must report the app-relative location");
                assert_eq!(location.app_id, spec.id);
                assert!(location.offset > 0);
                let resolved = artifact.fault_source(location, "llvm-addr2line").unwrap().unwrap();
                let line = source.lines().position(|line| line.trim() == instruction).unwrap() + 1;
                let filename = path.file_name().unwrap().to_str().unwrap();
                assert!(resolved.contains(&format!("{filename}:{line}")), "{resolved}");
                let wrong_version = nrios_core::protocol::FaultLocation { version: 2, ..location };
                assert_eq!(artifact.fault_source(wrong_version, "llvm-addr2line").unwrap(), None);
                let wrong_code = nrios_core::protocol::FaultLocation {
                    code_crc: location.code_crc ^ 1,
                    ..location
                };
                assert_eq!(artifact.fault_source(wrong_code, "llvm-addr2line").unwrap(), None);
            }
            if is_avr {
                fs::write(&path, source.replace(".Lspin:", "    cli\n.Lspin:")).unwrap();
                spec.version = 2;
                let artifact = build::build(&root, &path, language, &spec, &tools).unwrap();
                client.install(&artifact.payload).unwrap();
                assert_eq!(
                    client.run(spec.id).unwrap_err(),
                    "Application 21 caused a watchdog reset"
                );
                let recovered = client.snapshot().unwrap();
                assert_eq!(recovered.watchdog_app, Some(spec.id));
                assert!(recovered.scheduler.unwrap().tasks.is_empty());
            }
            client.remove(spec.id).unwrap();
        }
    }

}
