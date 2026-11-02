use super::*;
use crate::file_ops::tests::CopyFixture;

#[test]
fn detection_finds_existing_installations_and_portable_overrides() {
    let fixture = CopyFixture::new();
    let installed = fixture.0.join("FastCopy/FastCopy.exe");
    fs::create_dir(installed.parent().unwrap()).unwrap();
    fs::write(&installed, b"fixture").unwrap();
    for key in [
        "ProgramW6432",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "LOCALAPPDATA",
    ] {
        assert_eq!(
            detect_with(
                |name| (name == key).then(|| fixture.0.as_os_str().to_owned()),
                Vec::new,
            ),
            Some(installed.clone())
        );
    }
    assert_eq!(
        detect_with(|_| None, || vec![installed.clone()]),
        Some(installed.clone())
    );
    assert_eq!(
        detect_with(
            |key| (key == "PATH").then(|| env::join_paths([installed.parent().unwrap()]).unwrap()),
            Vec::new,
        ),
        Some(installed)
    );
    let portable = fixture.0.join("portable.exe");
    fs::write(&portable, b"fixture").unwrap();
    assert_eq!(
        detect_with(
            |key| (key == "FOLDER_FASTCOPY").then(|| portable.as_os_str().to_owned()),
            Vec::new,
        ),
        Some(portable)
    );
    for path in [
        OsString::from("FastCopy.exe"),
        fixture.0.clone().into_os_string(),
    ] {
        assert_eq!(
            detect_with(
                |key| (key == "FOLDER_FASTCOPY").then(|| path.clone()),
                Vec::new,
            ),
            None
        );
    }
}

#[test]
fn missing_or_unlaunchable_fastcopy_uses_native_copy() {
    let fixture = CopyFixture::new();
    assert_eq!(detect_with(|_| None, Vec::new), None);
    let source = fixture.0.join("source.mp4");
    let destination = fixture.0.join("target.mp4");
    fs::write(&source, b"preserved").unwrap();
    copy(
        &source,
        &destination,
        &fixture.0.join("missing.exe"),
        CopyOptions::default(),
    )
    .unwrap();
    assert_eq!(fs::read(&source).unwrap(), b"preserved");
    assert_eq!(fs::read(&destination).unwrap(), b"preserved");
    assert_no_staging(&fixture.0);
}

fn fixture_copy(source: &Path, destination: &Path, mode: &str) -> io::Result<()> {
    fixture_copy_options(source, destination, mode, CopyOptions::default())
}

fn fixture_copy_options(
    source: &Path,
    destination: &Path,
    mode: &str,
    options: CopyOptions,
) -> io::Result<()> {
    fixture_copy_cancellable(source, destination, mode, options, &AtomicBool::new(false))
}

fn fixture_copy_cancellable(
    source: &Path,
    destination: &Path,
    mode: &str,
    options: CopyOptions,
    cancelled: &AtomicBool,
) -> io::Result<()> {
    copy_with_cancellable(
        source,
        destination,
        options,
        cancelled,
        |source, staging, _| {
            let mut helper = fixture_command(source, staging, mode, options.verify_hash)?;
            run_command(
                &mut helper,
                Duration::from_secs(if mode == "hang" { 1 } else { 10 }),
                cancelled,
            )
        },
    )
}

fn fixture_command(
    source: &Path,
    staging: &Path,
    mode: &str,
    verify_hash: bool,
) -> io::Result<Command> {
    let actual = command(Path::new("FastCopy.exe"), source, staging, verify_hash);
    // Exercise the actual FastCopy arguments through a real Windows process.
    let mut helper = Command::new(env::current_exe()?);
    helper
        .args([
            "--exact",
            "file_ops::fastcopy::tests::copy_process_fixture",
            "--ignored",
            "--",
        ])
        .args(actual.get_args())
        .env("FOLDER_TEST_COPY_MODE", mode)
        .env(
            "FOLDER_TEST_COPY_VERIFY",
            if verify_hash { "yes" } else { "no" },
        )
        .creation_flags(0x08000000)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    Ok(helper)
}

#[test]
fn delayed_job_assignment_cannot_admit_an_unowned_copy_descendant() {
    use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
    use windows_sys::Win32::System::JobObjects::IsProcessInJob;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, SYNCHRONIZATION_SYNCHRONIZE,
        WaitForSingleObject,
    };

    let fixture = CopyFixture::new();
    let source = fixture.0.join("source.mp4");
    let staging = fixture.0.join("staging");
    fs::write(&source, b"preserved original").unwrap();
    fs::create_dir(&staging).unwrap();
    let ready = source.with_extension("copy-ready");
    let job = new_job().unwrap();
    let child =
        spawn_suspended(&mut fixture_command(&source, &staging, "cancel_tree", true).unwrap())
            .unwrap();
    let mut process = CopyProcess { child, job };
    // Deliberately widen the old spawn-to-assignment window. No fixture code
    // may execute (or create its writer descendant) until the Job owns it.
    std::thread::sleep(Duration::from_millis(250));
    assert!(!ready.exists());
    assert!(!staging.join("source.mp4").exists());
    process.assign_and_resume().unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let pid = loop {
        if let Ok(pid) = fs::read_to_string(&ready)
            && let Ok(pid) = pid.parse::<u32>()
        {
            break pid;
        }
        assert!(
            Instant::now() < deadline,
            "FastCopy descendant did not start"
        );
        std::thread::sleep(Duration::from_millis(10));
    };
    let raw = unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | SYNCHRONIZATION_SYNCHRONIZE,
            0,
            pid,
        )
    };
    assert!(!raw.is_null());
    let descendant = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut member = 0;
    assert_ne!(
        unsafe {
            IsProcessInJob(
                descendant.as_raw_handle(),
                process.job.as_raw_handle(),
                &mut member,
            )
        },
        0
    );
    assert_ne!(member, 0, "copy descendant escaped the cancellation Job");
    let members = seal_and_capture_job_processes(&process.job).unwrap();
    assert!(
        members.len() >= 2,
        "retain both parent and descendant handles"
    );
    // Setting the shutdown limit below the existing member count must retain
    // those members while refusing any later admission into the same Job.
    let mut late = CopyProcess {
        child: spawn_suspended(
            &mut fixture_command(&source, &staging, "cancel_tree", true).unwrap(),
        )
        .unwrap(),
        job: new_job().unwrap(),
    };
    let admitted = unsafe {
        AssignProcessToJobObject(process.job.as_raw_handle(), late.child.as_raw_handle())
    };
    late.terminate_and_reap(Duration::from_secs(2)).unwrap();
    // Rejected admission can retain its accounting slot until the last process
    // handle closes, even after the process itself has terminated.
    drop(late);
    assert_eq!(admitted, 0, "shutdown Job admitted another process");
    process.terminate_and_reap(Duration::from_secs(2)).unwrap();
    for member in members {
        assert_eq!(
            unsafe { WaitForSingleObject(member.as_raw_handle(), 0) },
            WAIT_OBJECT_0,
            "cleanup returned before a retained Job member terminated"
        );
    }
    assert_eq!(
        unsafe { WaitForSingleObject(descendant.as_raw_handle(), 0) },
        WAIT_OBJECT_0
    );
    assert_eq!(fs::read(source).unwrap(), b"preserved original");
}

#[test]
fn cancellation_prevents_fastcopy_fallback_and_publication() {
    for copied in [false, true] {
        let fixture = CopyFixture::new();
        let source = fixture.0.join("source.mp4");
        let destination = fixture.0.join("destination.mp4");
        fs::write(&source, b"preserved original").unwrap();
        let cancelled = AtomicBool::new(false);
        let result = copy_with_cancellable(
            &source,
            &destination,
            CopyOptions::default(),
            &cancelled,
            |source, staging, _| {
                fs::copy(source, staging.join(source.file_name().unwrap()))?;
                cancelled.store(true, std::sync::atomic::Ordering::Release);
                Ok(copied)
            },
        );
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::Interrupted);
        assert_eq!(fs::read(&source).unwrap(), b"preserved original");
        assert!(!destination.exists());
        assert_no_staging(&fixture.0);
    }
}

#[test]
fn unconfirmed_cleanup_retains_staging_and_preserves_the_source() {
    let fixture = CopyFixture::new();
    let source = fixture.0.join("source.mp4");
    let destination = fixture.0.join("destination.mp4");
    fs::write(&source, b"preserved original").unwrap();
    let mut retained = None;
    let result = copy_with_cancellable(
        &source,
        &destination,
        CopyOptions::default(),
        &AtomicBool::new(false),
        |source, staging, _| {
            fs::copy(source, staging.join(source.file_name().unwrap()))?;
            retained = Some(staging.to_path_buf());
            Err(io::Error::other(CleanupUnconfirmed(
                "test query failure".into(),
            )))
        },
    );
    let retained = retained.unwrap();
    let error = result.unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Other);
    assert!(error.to_string().contains(&retained.display().to_string()));
    assert_eq!(
        fs::read(retained.join("source.mp4")).unwrap(),
        b"preserved original"
    );
    assert_eq!(fs::read(&source).unwrap(), b"preserved original");
    assert!(!destination.exists());
}

#[test]
fn cancellation_terminates_fastcopy_and_its_descendant_before_returning() {
    use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, SYNCHRONIZATION_SYNCHRONIZE, WaitForSingleObject,
    };

    let fixture = CopyFixture::new();
    let source = fixture.0.join("source.mp4");
    let destination = fixture.0.join("destination.mp4");
    let ready = source.with_extension("copy-ready");
    fs::write(&source, b"preserved original").unwrap();
    let cancelled = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let worker = scope.spawn(|| {
            fixture_copy_cancellable(
                &source,
                &destination,
                "cancel_tree",
                CopyOptions::default(),
                &cancelled,
            )
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        let pid = loop {
            if let Ok(pid) = fs::read_to_string(&ready)
                && let Ok(pid) = pid.parse::<u32>()
            {
                break Some(pid);
            }
            if Instant::now() >= deadline {
                break None;
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        let descendant = pid.and_then(|pid| {
            let handle = unsafe { OpenProcess(SYNCHRONIZATION_SYNCHRONIZE, 0, pid) };
            (!handle.is_null()).then(|| unsafe { OwnedHandle::from_raw_handle(handle) })
        });
        let stopping = Instant::now();
        cancelled.store(true, std::sync::atomic::Ordering::Release);
        let result = worker.join().unwrap();
        assert!(stopping.elapsed() < Duration::from_secs(3));
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::Interrupted);
        let descendant = descendant.expect("FastCopy fixture descendant did not start");
        assert_eq!(
            unsafe { WaitForSingleObject(descendant.as_raw_handle(), 0) },
            WAIT_OBJECT_0
        );
    });
    assert_eq!(fs::read(&source).unwrap(), b"preserved original");
    assert!(!destination.exists());
    assert_no_staging(&fixture.0);
}

#[test]
fn fastcopy_handles_unicode_spaces_and_collision_renaming() {
    let fixture = CopyFixture::new();
    let source = fixture.0.join("素材 & (original) 你好.mp4");
    let destination = fixture.0.join("output folder/素材_2.mp4");
    fs::create_dir(destination.parent().unwrap()).unwrap();
    fs::write(&source, b"video bytes").unwrap();
    let modified = fs::metadata(&source).unwrap().modified().unwrap();
    fixture_copy(&source, &destination, "success").unwrap();
    assert_eq!(fs::read(&source).unwrap(), b"video bytes");
    assert_eq!(fs::read(&destination).unwrap(), b"video bytes");
    assert_eq!(
        fs::metadata(&destination).unwrap().modified().unwrap(),
        modified
    );
    assert_no_staging(destination.parent().unwrap());
}

#[test]
fn fastcopy_failures_never_publish_or_remove_the_source() {
    for mode in ["failure", "renamed_failure", "missing", "truncated", "hang"] {
        let fixture = CopyFixture::new();
        let source = fixture.0.join("source.mp4");
        let destination = fixture.0.join("destination.mp4");
        fs::write(&source, b"original contents").unwrap();
        let error = fixture_copy(&source, &destination, mode).unwrap_err();
        if mode == "hang" {
            assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        }
        assert_eq!(fs::read(&source).unwrap(), b"original contents", "{mode}");
        assert!(!destination.exists(), "{mode}");
        assert_no_staging(&fixture.0);
    }
}

#[test]
fn fastcopy_cannot_overwrite_a_destination_created_during_copy() {
    let fixture = CopyFixture::new();
    let source = fixture.0.join("source.mp4");
    let destination = fixture.0.join("destination.mp4");
    fs::write(&source, b"original contents").unwrap();
    let result = copy_with(
        &source,
        &destination,
        CopyOptions::default(),
        |source, staging, _| {
            fs::copy(source, staging.join(source.file_name().unwrap()))?;
            fs::write(&destination, b"another process's file")?;
            Ok(true)
        },
    );
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(fs::read(&destination).unwrap(), b"another process's file");
    assert_eq!(fs::read(&source).unwrap(), b"original contents");
    assert_no_staging(&fixture.0);
    assert_eq!(
        copy_with(
            &source,
            &destination,
            CopyOptions::default(),
            |_, _, _| panic!("must not start")
        )
        .unwrap_err()
        .kind(),
        io::ErrorKind::AlreadyExists
    );
}

#[test]
fn fastcopy_preserves_readonly_sources_and_cleans_failed_output() {
    let fixture = CopyFixture::new();
    let source = fixture.0.join("source.mp4");
    let destination = fixture.0.join("destination.mp4");
    fs::write(&source, b"original contents").unwrap();
    let mut permissions = fs::metadata(&source).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&source, permissions).unwrap();
    fixture_copy(&source, &destination, "success").unwrap();
    assert!(fs::metadata(&destination).unwrap().permissions().readonly());
    assert!(fs::metadata(&source).unwrap().permissions().readonly());
    assert_eq!(fs::read(&destination).unwrap(), b"original contents");
    let failed = fixture.0.join("failed.mp4");
    assert!(fixture_copy(&source, &failed, "renamed_failure").is_err());
    assert!(!failed.exists());
    assert_no_staging(&fixture.0);
    for path in [&source, &destination] {
        clear_readonly_attribute(path, fs::metadata(path).unwrap().permissions()).unwrap();
    }
}

fn assert_no_staging(parent: &Path) {
    assert!(fs::read_dir(parent).unwrap().all(|entry| {
        !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".folder-fastcopy-")
    }));
}

#[test]
fn disabled_hash_keeps_fastcopy_size_failure_and_collision_protections() {
    let fixture = CopyFixture::new();
    let source = fixture.0.join("source.mp4");
    fs::write(&source, b"preserved original contents").unwrap();
    let options = CopyOptions { verify_hash: false };
    for mode in ["success", "truncated", "failure"] {
        let destination = fixture.0.join(mode);
        let result = fixture_copy_options(&source, &destination, mode, options);
        if mode == "success" {
            result.unwrap();
            assert_eq!(
                fs::read(&destination).unwrap(),
                b"preserved original contents"
            );
            assert_eq!(
                fixture_copy_options(&source, &destination, mode, options)
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::AlreadyExists
            );
        } else {
            assert!(result.is_err());
            assert!(!destination.exists());
        }
        assert_eq!(fs::read(&source).unwrap(), b"preserved original contents");
        assert_no_staging(&fixture.0);
    }
    copy(
        &source,
        &fixture.0.join("fallback"),
        &fixture.0.join("missing.exe"),
        options,
    )
    .unwrap();
    assert_eq!(
        fs::read(fixture.0.join("fallback")).unwrap(),
        b"preserved original contents"
    );
}

#[test]
#[ignore = "subprocess fixture; executed by the FastCopy integration tests"]
fn copy_process_fixture() {
    let args: Vec<_> = env::args_os()
        .skip_while(|arg| arg != "--")
        .skip(1)
        .collect();
    for required in ["/cmd=noexist_only", "/no_ui", "/postproc=FALSE"] {
        assert!(args.iter().any(|arg| arg == required));
    }
    let verify = env::var("FOLDER_TEST_COPY_VERIFY").unwrap() == "yes";
    assert_eq!(args.iter().any(|arg| arg == "/verify"), verify);
    assert_eq!(args.iter().any(|arg| arg == "/verify=FALSE"), !verify);
    let source = PathBuf::from(&args[args.len() - 2]);
    let to = args.last().unwrap().to_string_lossy();
    let directory = PathBuf::from(to.strip_prefix("/to=").unwrap());
    assert!(directory.is_dir());
    let output = directory.join(source.file_name().unwrap());
    match env::var("FOLDER_TEST_COPY_MODE").unwrap().as_str() {
        "success" => {
            fs::copy(source, output).unwrap();
        }
        "failure" => {
            fs::copy(source, output).unwrap();
            std::process::exit(1);
        }
        "renamed_failure" => {
            fs::copy(source, output.with_extension("fc_verify_err")).unwrap();
            std::process::exit(1);
        }
        "missing" => {}
        "truncated" => fs::write(output, b"partial").unwrap(),
        "hang" => {
            fs::write(output, b"partial").unwrap();
            loop {
                std::thread::sleep(Duration::from_secs(60));
            }
        }
        "cancel_tree" => {
            fs::write(&output, b"partial").unwrap();
            let mut child = Command::new(env::current_exe().unwrap())
                .args([
                    "--exact",
                    "file_ops::fastcopy::tests::copy_descendant_fixture",
                    "--ignored",
                ])
                .env(
                    "FOLDER_TEST_COPY_CHILD_FILE",
                    output.with_extension("child"),
                )
                .creation_flags(0x08000000)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            fs::write(source.with_extension("copy-ready"), child.id().to_string()).unwrap();
            child.wait().unwrap();
        }
        mode => panic!("unknown fixture mode {mode}"),
    }
}

#[test]
#[ignore = "subprocess fixture; executed by the FastCopy cancellation test"]
fn copy_descendant_fixture() {
    use std::io::Write;

    let path = env::var_os("FOLDER_TEST_COPY_CHILD_FILE").unwrap();
    let mut file = fs::File::create(path).unwrap();
    loop {
        file.write_all(b"partial").unwrap();
        std::thread::sleep(Duration::from_millis(20));
    }
}
