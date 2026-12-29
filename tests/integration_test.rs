use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::process::Command;

fn stat(args: &[&str]) -> (Vec<u8>, Vec<u8>, i32) {
    let out = Command::new(env!("CARGO_BIN_EXE_stat"))
        .args(args)
        .output()
        .unwrap();
    (out.stdout, out.stderr, out.status.code().unwrap_or(-1))
}

fn fixture(name: &str, data: &[u8]) -> PathBuf {
    let p = std::env::temp_dir().join(format!("sigstat-{}-{}", std::process::id(), name));
    std::fs::write(&p, data).unwrap();
    p
}

fn s(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

#[test]
fn stats_regular_file_default() {
    let p = fixture("a", b"hello");
    let (out, err, code) = stat(&[p.to_str().unwrap()]);
    assert_eq!(code, 0);
    assert!(err.is_empty());
    let o = s(&out);
    assert!(o.contains("File:"));
    assert!(o.contains("Size: 5"));
    assert!(o.contains("regular file"));
    assert!(o.contains("Access: (") && o.contains("Uid:"));
    let _ = std::fs::remove_file(&p);
}

#[test]
fn terse_format_directives() {
    let p = fixture("b", b"hello");
    let path = p.to_str().unwrap();
    let (out, _, code) = stat(&["-c", "%F %s %a %u %g %h %i", path]);
    assert_eq!(code, 0);
    let o = s(&out);
    assert!(o.starts_with("regular file 5 "), "got: {}", o);
    assert!(o.trim_end().split(' ').count() >= 7);
    let _ = std::fs::remove_file(&p);
}

#[test]
fn symlink_n_shows_target() {
    let target = fixture("t", b"x");
    let link = std::env::temp_dir().join(format!("sigstat-{}-l", std::process::id()));
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let (out, _, code) = stat(&["-c", "%F %N", link.to_str().unwrap()]);
    assert_eq!(code, 0);
    let o = s(&out);
    assert!(o.contains("symbolic link"), "got: {}", o);
    assert!(o.contains("->"), "got: {}", o);
    let _ = std::fs::remove_file(&link);
    let _ = std::fs::remove_file(&target);
}

#[test]
fn dangling_symlink_reports_target() {
    let link = std::env::temp_dir().join(format!("sigstat-{}-d", std::process::id()));
    let _ = std::fs::remove_file(&link);
    std::os::unix::fs::symlink("nosuch-target-xyz", &link).unwrap();
    let (out, _, code) = stat(&["-c", "%N", link.to_str().unwrap()]);
    assert_eq!(code, 0);
    let o = s(&out);
    assert!(
        o.contains("-> 'nosuch-target-xyz'") || o.contains("-> nosuch-target-xyz"),
        "got: {}",
        o
    );
    let _ = std::fs::remove_file(&link);
}

#[test]
fn missing_file_error() {
    let p = std::env::temp_dir().join(format!("sigstat-{}-missing", std::process::id()));
    let _ = std::fs::remove_file(&p);
    let (out, err, code) = stat(&[p.to_str().unwrap()]);
    assert_eq!(code, 1);
    assert!(out.is_empty());
    let e = s(&err);
    assert!(e.contains("cannot statx"), "got: {}", e);
    assert!(e.contains("No such file or directory"), "got: {}", e);
}

#[test]
fn no_args_usage_error() {
    let (_, err, code) = stat(&[]);
    assert_eq!(code, 1);
    let e = s(&err);
    assert!(e.contains("missing operand"), "got: {}", e);
    assert!(e.contains("Try '"), "got: {}", e);
}

#[test]
fn help_and_version() {
    let (out, _, code) = stat(&["--help"]);
    assert_eq!(code, 0);
    let o = s(&out);
    assert!(o.contains("Usage:") && o.contains("stat"), "got: {}", o);

    let (out, _, code) = stat(&["--version"]);
    assert_eq!(code, 0);
    let o = s(&out);
    assert!(o.contains("stat (GNU coreutils)"), "got: {}", o);
}

#[test]
fn invalid_directive_fatal() {
    let p = fixture("c", b"x");
    let (out, err, code) = stat(&["-c", "%5", p.to_str().unwrap()]);
    assert_eq!(code, 1);
    let _ = s(&out);
    let e = s(&err);
    assert!(e.contains("invalid directive"), "got: {}", e);
    let _ = std::fs::remove_file(&p);
}

#[test]
fn format_does_not_interpret_escapes() {
    // GNU: -c/--format prints backslashes literally.
    let p = fixture("fmtesc", b"x");
    let (out, err, code) = stat(&["-c", "a\\nb\\t%F", p.to_str().unwrap()]);
    assert_eq!(code, 0, "stderr: {}", s(&err));
    assert!(s(&out).starts_with("a\\nb\\t"), "got: {:?}", out);
    let _ = std::fs::remove_file(&p);
}

#[test]
fn printf_interprets_escapes_no_trailing_newline() {
    // GNU: --printf interprets escapes and adds no trailing newline.
    let p = fixture("e", b"x");
    let (out, _, code) = stat(&["--printf", "%F\\n", p.to_str().unwrap()]);
    assert_eq!(code, 0);
    assert_eq!(out, b"regular file\n");
    let (out2, _, _) = stat(&["--printf", "%F", p.to_str().unwrap()]);
    assert_eq!(out2, b"regular file");
    let _ = std::fs::remove_file(&p);
}

#[test]
fn filesystem_mode() {
    let (out, _, code) = stat(&["-f", "-c", "%T %b %f %a %s %S %c %d", "/"]);
    assert_eq!(code, 0);
    let o = s(&out).trim().to_string();
    assert!(!o.is_empty());
    assert!(o.split_whitespace().count() >= 8, "got: {}", o);
}

#[test]
fn filesystem_default_output() {
    let (out, _, code) = stat(&["-f", "/"]);
    assert_eq!(code, 0);
    let o = s(&out);
    assert!(
        o.contains("File:") && o.contains("ID:") && o.contains("Type:"),
        "got: {}",
        o
    );
    assert!(
        o.contains("Block size:") && o.contains("Inodes:"),
        "got: {}",
        o
    );
}

#[test]
fn follow_flag_on_symlink() {
    let target = fixture("ft", b"data");
    let link = std::env::temp_dir().join(format!("sigstat-{}-fl", std::process::id()));
    let _ = std::fs::remove_file(&link);
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let (out, _, code) = stat(&["-L", "-c", "%F %s", link.to_str().unwrap()]);
    assert_eq!(code, 0);
    let o = s(&out);
    assert!(o.starts_with("regular file 4"), "got: {}", o);
    let _ = std::fs::remove_file(&link);
    let _ = std::fs::remove_file(&target);
}

#[test]
fn non_utf8_filename_works() {
    let p = std::env::temp_dir().join(OsStr::from_bytes(b"sigstat-nonutf8-\xff"));
    std::fs::write(&p, b"x").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_stat"))
        .arg("-c")
        .arg("%s")
        .arg(&p)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(out.stdout, b"1\n");
    let _ = std::fs::remove_file(&p);
}

#[test]
fn multiple_operands() {
    let p1 = fixture("m1", b"a");
    let p2 = fixture("m2", b"bb");
    let (out, _, code) = stat(&["-c", "%s", p1.to_str().unwrap(), p2.to_str().unwrap()]);
    assert_eq!(code, 0);
    assert_eq!(out, b"1\n2\n");
    let _ = std::fs::remove_file(&p1);
    let _ = std::fs::remove_file(&p2);
}

#[test]
fn stdout_path_bytes_roundtrip() {
    // argv[0]-style sanity: binary runs and emits on stdout only.
    let p = fixture("z", b"q");
    let (out, err, code) = stat(&["-t", p.to_str().unwrap()]);
    assert_eq!(code, 0);
    assert!(err.is_empty());
    assert!(!out.is_empty());
    let _ = std::fs::remove_file(&p);
}
