//! stat — display file or filesystem status.
#![forbid(unsafe_code)]

use std::fs;
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};

/// Collected file metadata.
#[derive(Debug, Clone)]
pub struct FileStat {
    pub size: u64,
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    pub atime: i64,
    pub mtime: i64,
    pub ctime: i64,
    pub nlink: u64,
    pub rdev: u64,
    pub blksize: u64,
    pub blocks: u64,
    pub ino: u64,
    pub dev: u64,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub is_fifo: bool,
    pub is_socket: bool,
    pub is_block: bool,
    pub is_char: bool,
}

/// Stat a path (follows symlinks unless `nofollow`).
pub fn stat_path(path: &str, nofollow: bool) -> std::io::Result<FileStat> {
    let md = if nofollow {
        fs::symlink_metadata(path)?
    } else {
        fs::metadata(path)?
    };
    let ft = md.file_type();
    Ok(FileStat {
        size: md.len(),
        mode: md.permissions().mode(),
        uid: md.uid(),
        gid: md.gid(),
        atime: md.atime(),
        mtime: md.mtime(),
        ctime: md.ctime(),
        nlink: md.nlink(),
        rdev: md.rdev(),
        blksize: md.blksize() as u64,
        blocks: md.blocks(),
        ino: md.ino(),
        dev: md.dev(),
        is_dir: ft.is_dir(),
        is_symlink: ft.is_symlink(),
        is_fifo: ft.is_fifo(),
        is_socket: ft.is_socket(),
        is_block: ft.is_block_device(),
        is_char: ft.is_char_device(),
    })
}

/// Format mode string like "-rw-r--r--".
pub fn mode_string(
    mode: u32,
    is_dir: bool,
    is_symlink: bool,
    is_fifo: bool,
    is_sock: bool,
    is_blk: bool,
    is_chr: bool,
) -> String {
    let mut s = String::new();
    s.push(if is_dir {
        'd'
    } else if is_symlink {
        'l'
    } else if is_fifo {
        'p'
    } else if is_sock {
        's'
    } else if is_blk {
        'b'
    } else if is_chr {
        'c'
    } else {
        '-'
    });
    let rwx = [
        (0o400, 'r'),
        (0o200, 'w'),
        (0o100, 'x'),
        (0o040, 'r'),
        (0o020, 'w'),
        (0o010, 'x'),
        (0o004, 'r'),
        (0o002, 'w'),
        (0o001, 'x'),
    ];
    for (bit, ch) in rwx {
        s.push(if mode & bit != 0 { ch } else { '-' });
    }
    // setuid/setgid/sticky on exec bits
    let chars: Vec<char> = s.chars().collect();
    let mut out: Vec<char> = chars[..10].to_vec();
    if mode & 0o4000 != 0 {
        out[3] = if out[3] == 'x' { 's' } else { 'S' };
    }
    if mode & 0o2000 != 0 {
        out[6] = if out[6] == 'x' { 's' } else { 'S' };
    }
    if mode & 0o1000 != 0 {
        out[9] = if out[9] == 'x' { 't' } else { 'T' };
    }
    out.into_iter().collect()
}

/// Format size human-readable.
pub fn human_size(n: u64) -> String {
    const UNITS: [&str; 6] = ["", "K", "M", "G", "T", "P"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{n}")
    } else {
        format!("{:.1}{}", v, UNITS[i])
    }
}

/// Format a full stat report (GNU-ish layout).
pub fn report(path: &str, st: &FileStat) -> String {
    let mode = mode_string(
        st.mode,
        st.is_dir,
        st.is_symlink,
        st.is_fifo,
        st.is_socket,
        st.is_block,
        st.is_char,
    );
    let ftype = if st.is_dir {
        "directory"
    } else if st.is_symlink {
        "symbolic link"
    } else if st.is_fifo {
        "fifo"
    } else if st.is_socket {
        "socket"
    } else if st.is_block {
        "block special file"
    } else if st.is_char {
        "character special file"
    } else {
        "regular file"
    };
    format!("  File: {path}\n  Size: {size}\tBlocks: {blocks}\tIO Block: {blksize}\nDevice: {dev:#x}h/{dev}d\tInode: {ino}\tLinks: {nlink}\nAccess: ({octal})\t{mode}\nUid: ({uid})\tGid: ({gid})\nAccess: {atime}\nModify: {mtime}\nChange: {ctime}\n Birth: -\n  {ftype}",
        size = st.size, blocks = st.blocks, blksize = st.blksize, dev = st.dev,
        ino = st.ino, nlink = st.nlink, octal = octal_mode(st.mode), mode = mode,
        uid = st.uid, gid = st.gid, atime = fmt_time(st.atime),
        mtime = fmt_time(st.mtime), ctime = fmt_time(st.ctime))
}

fn octal_mode(mode: u32) -> String {
    format!("{:04o}", mode & 0o7777)
}

/// Format unix time as "YYYY-MM-DD HH:MM:SS.NNNNNNNNN +ZZZZ".
pub fn fmt_time(t: i64) -> String {
    let days = t.div_euclid(86400);
    let secs = t.rem_euclid(86400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}.000000000 +0000",
        secs / 3600,
        (secs % 3600) / 60,
        secs % 60
    )
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}
