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
    copy_with(source, destination, options, |source, staging, _| {
        let actual = command(
            Path::new("FastCopy.exe"),
            source,
            staging,
            options.verify_hash,
        );
        // Reuse this test executable as an isolated subprocess fixture. All
        // actual FastCopy arguments still cross the Windows process boundary;
        // only the test runner's selector is prepended. No installed app needed.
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
                if options.verify_hash { "yes" } else { "no" },
            )
            .creation_flags(0x08000000)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        run_command(
            &mut helper,
            Duration::from_secs(if mode == "hang" { 1 } else { 10 }),
        )
    })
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
        let mut permissions = fs::metadata(path).unwrap().permissions();
        permissions.set_readonly(false);
        fs::set_permissions(path, permissions).unwrap();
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
        mode => panic!("unknown fixture mode {mode}"),
    }
}
