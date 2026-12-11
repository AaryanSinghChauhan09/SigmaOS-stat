use pretty_assertions::assert_eq;
use sigmaos_stat::{fs_type_name, mode_string, stat_path, FileKind, TimeStamp};

fn tmpfile(name: &str, data: &[u8]) -> std::path::PathBuf {
    let p = std::env::temp_dir().join(format!("sigstat-{}-{}", std::process::id(), name));
    std::fs::write(&p, data).unwrap();
    p
}

#[test]
fn stats_regular_file() {
    let p = tmpfile("a", b"hello");
    let st = stat_path(p.to_str().unwrap(), false).unwrap();
    assert_eq!(st.kind, FileKind::Regular);
    assert_eq!(st.size, 5);
    assert!(mode_string(&st).starts_with('-'));
    assert!(st.atime.sec > 0);
    let _ = std::fs::remove_file(&p);
}

#[test]
fn stats_symlink_without_deref() {
    let target = tmpfile("t", b"x");
    let link = std::env::temp_dir().join(format!("sigstat-{}-l", std::process::id()));
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let st = stat_path(link.to_str().unwrap(), true).unwrap();
    assert_eq!(st.kind, FileKind::Symlink);
    assert_eq!(st.link_target.as_deref(), Some(target.to_str().unwrap()));
    let _ = std::fs::remove_file(&link);
    let _ = std::fs::remove_file(&target);
}

#[test]
fn mode_string_special_bits() {
    let st = stat_path("/", false).unwrap();
    assert!(mode_string(&st).starts_with('d'));
    assert_eq!(FileKind::from_mode(0o120777), FileKind::Symlink);
    assert_eq!(FileKind::from_mode(0o060640), FileKind::Block);
}

#[test]
fn fmt_time_renders_local() {
    let ts = TimeStamp { sec: 0, nsec: 0 };
    let s = sigmaos_stat::fmt_time(ts);
    assert!(s.contains("1970-01-01"));
    assert!(s.ends_with("+0000") || s.contains('+') || s.contains('-'));
}

#[test]
fn fs_type_names() {
    assert_eq!(fs_type_name(0xef53), "ext2/ext3");
    assert_eq!(fs_type_name(0x1021994), "tmpfs");
    assert_eq!(fs_type_name(0xdeadbeef), "unknown");
}
