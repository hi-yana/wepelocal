use super::*;
use std::{env, os::windows::ffi::OsStringExt, thread};

#[test]
fn quotes_crt_arguments() {
    for (arg, expected) in [
        ("", r#""""#),
        ("two words", r#""two words""#),
        ("tab\tstop", "\"tab\tstop\""),
        (r"ordinary\slashes", r#""ordinary\slashes""#),
        (r"C:\path with spaces\", r#""C:\path with spaces\\""#),
        (r#"x\"y"#, r#""x\\\"y""#),
        (r#"x"y"#, r#""x\"y""#),
        ("你好🌏", "\"你好🌏\""),
        ("a&b|c%PATH%", r#""a&b|c%PATH%""#),
    ] {
        let mut line = Vec::new();
        push_arg(&mut line, OsStr::new(arg)).unwrap();
        assert_eq!(line, expected.encode_utf16().collect::<Vec<_>>(), "{arg:?}");
    }
}

#[test]
fn builds_command_line_without_lossy_conversion() {
    let executable: Vec<_> = r"C:\Some Folder\fixture.exe".encode_utf16().collect();
    let args = [OsString::from_wide(&[0xd800]), OsString::new()];
    let mut expected = r#""C:\Some Folder\fixture.exe" "#.encode_utf16().collect::<Vec<_>>();
    expected.extend([QUOTE, 0xd800, QUOTE, b' ' as u16, QUOTE, QUOTE, 0]);
    assert_eq!(command_line(&executable, &args).unwrap(), expected);
}

#[test]
fn rejects_invalid_launch_inputs() {
    let exe = Path::new(r"C:\app\fixture.exe");
    let cwd = Path::new(r"C:\app");
    for (program, directory, args) in [
        (Path::new(r"C:fixture.exe"), cwd, vec![]),
        (exe, Path::new(r"\app"), vec![]),
        (Path::new(r"C:\app\fixture.CmD"), cwd, vec![]),
        (Path::new("C:\\bad\0name.exe"), cwd, vec![]),
        (exe, cwd, vec![OsString::from("bad\0arg")]),
    ] {
        let error = OwnedProcess::spawn(program, directory, &args, true)
            .err()
            .unwrap();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    }
}

#[test]
fn counts_the_terminator_in_the_windows_length_limit() {
    let program = [b'x' as u16];
    let max_arg_len = MAX_COMMAND_LINE - 7;
    let args = [OsString::from("x".repeat(max_arg_len))];
    assert_eq!(
        command_line(&program, &args).unwrap().len(),
        MAX_COMMAND_LINE
    );

    let args = [OsString::from("x".repeat(max_arg_len + 1))];
    assert_eq!(
        command_line(&program, &args).unwrap_err().kind(),
        io::ErrorKind::InvalidInput
    );
}

#[test]
fn dropping_owner_kills_only_its_fixture() -> io::Result<()> {
    let exe = env::current_exe()?;
    let cwd = exe.parent().expect("test executable must have a parent");
    let (_, test_module) = module_path!().split_once("::").expect("nested test module");
    let args = [
        OsString::from("--ignored"),
        OsString::from("--exact"),
        OsString::from(format!("{test_module}::sleeping_fixture")),
    ];
    let owned = OwnedProcess::spawn(&exe, cwd, &args, true)?;
    let control = OwnedProcess::spawn(&exe, cwd, &args, true)?;
    assert_ne!(owned.id(), control.id());
    assert_eq!(owned.wait_timeout(Duration::from_millis(100))?, None);
    assert_eq!(control.try_wait()?, None);

    // Duplicate only the process handle, so observing exit cannot keep the job alive.
    let observer = owned.process.try_clone()?;
    drop(owned);
    assert!(wait_on_process(&observer, 5_000)?.is_some());
    assert_eq!(control.try_wait()?, None);
    Ok(())
}

#[test]
#[ignore = "subprocess fixture for the ownership test"]
fn sleeping_fixture() {
    thread::sleep(Duration::from_secs(30));
}
