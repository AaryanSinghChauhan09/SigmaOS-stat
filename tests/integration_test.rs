use pretty_assertions::assert_eq;
use sigmaos_stat::{human_size, mode_string, stat_path};

#[test]
fn stats_file() {
    let p = std::env::temp_dir().join(format!("sigstat-{}", std::process::id()));
    std::fs::write(&p, b"hello").unwrap();
    let st = stat_path(p.to_str().unwrap(), false).unwrap();
    assert_eq!(st.size, 5);
    assert!(!st.is_dir);
    assert!(mode_string(
        st.mode,
        st.is_dir,
        st.is_symlink,
        st.is_fifo,
        st.is_socket,
        st.is_block,
        st.is_char
    )
    .starts_with('-'));
    let _ = std::fs::remove_file(&p);
}

#[test]
fn human_sizes() {
    assert_eq!(human_size(500), "500");
    assert_eq!(human_size(2048), "2.0K");
}
