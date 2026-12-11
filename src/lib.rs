//! stat — display file or filesystem status (GNU-compatible layout).
#![forbid(unsafe_code)]

use std::fs;
use std::path::Path;

/// Linux file-type bits from `st_mode`.
const S_IFMT: u32 = 0o170000;
const S_IFREG: u32 = 0o100000;
const S_IFDIR: u32 = 0o040000;
const S_IFLNK: u32 = 0o120000;
const S_IFIFO: u32 = 0o010000;
const S_IFSOCK: u32 = 0o140000;
const S_IFBLK: u32 = 0o060000;
const S_IFCHR: u32 = 0o020000;

/// File kind derived from `stx_mode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    Regular,
    Directory,
    Symlink,
    Fifo,
    Socket,
    Block,
    Char,
    Unknown,
}

impl FileKind {
    pub fn from_mode(mode: u32) -> Self {
        match mode & S_IFMT {
            S_IFREG => Self::Regular,
            S_IFDIR => Self::Directory,
            S_IFLNK => Self::Symlink,
            S_IFIFO => Self::Fifo,
            S_IFSOCK => Self::Socket,
            S_IFBLK => Self::Block,
            S_IFCHR => Self::Char,
            _ => Self::Unknown,
        }
    }

    /// GNU `%F` / trailing type description.
    pub fn describe(self, size: u64) -> &'static str {
        match self {
            Self::Regular => {
                if size == 0 {
                    "regular empty file"
                } else {
                    "regular file"
                }
            }
            Self::Directory => "directory",
            Self::Symlink => "symbolic link",
            Self::Fifo => "fifo",
            Self::Socket => "socket",
            Self::Block => "block special file",
            Self::Char => "character special file",
            Self::Unknown => "unknown",
        }
    }

    /// GNU `%F` (never the "empty" variant).
    pub fn type_name(self) -> &'static str {
        match self {
            Self::Regular => "regular file",
            Self::Directory => "directory",
            Self::Symlink => "symbolic link",
            Self::Fifo => "fifo",
            Self::Socket => "socket",
            Self::Block => "block special file",
            Self::Char => "character special file",
            Self::Unknown => "unknown",
        }
    }

    fn leading_char(self) -> char {
        match self {
            Self::Regular => '-',
            Self::Directory => 'd',
            Self::Symlink => 'l',
            Self::Fifo => 'p',
            Self::Socket => 's',
            Self::Block => 'b',
            Self::Char => 'c',
            Self::Unknown => '?',
        }
    }
}

/// A nanosecond timestamp.
#[derive(Debug, Clone, Copy)]
pub struct TimeStamp {
    pub sec: i64,
    pub nsec: u32,
}

/// Collected file metadata (via `statx`).
#[derive(Debug, Clone)]
pub struct FileStat {
    pub kind: FileKind,
    pub size: u64,
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    pub atime: TimeStamp,
    pub mtime: TimeStamp,
    pub ctime: TimeStamp,
    pub btime: Option<TimeStamp>,
    pub nlink: u64,
    pub rdev_major: u32,
    pub rdev_minor: u32,
    pub dev_major: u32,
    pub dev_minor: u32,
    pub blksize: u64,
    pub blocks: u64,
    pub ino: u64,
    /// Symlink target when `nofollow` and path is a symlink.
    pub link_target: Option<String>,
}

/// Stat a path. `nofollow` keeps symlinks un-dereferenced.
pub fn stat_path(path: &str, nofollow: bool) -> std::io::Result<FileStat> {
    use rustix::fs::{statx, AtFlags, StatxFlags, CWD};
    let flags = if nofollow {
        AtFlags::SYMLINK_NOFOLLOW
    } else {
        AtFlags::empty()
    };
    let mask = StatxFlags::BASIC_STATS | StatxFlags::BTIME;
    let sx = statx(CWD, path, flags, mask).map_err(std::io::Error::from)?;
    let mode = sx.stx_mode as u32;
    let kind = FileKind::from_mode(mode);
    let link_target = if nofollow && kind == FileKind::Symlink {
        fs::read_link(path)
            .ok()
            .map(|p| p.to_string_lossy().into_owned())
    } else {
        None
    };
    let has_btime = sx.stx_mask & StatxFlags::BTIME.bits() != 0;
    Ok(FileStat {
        kind,
        size: sx.stx_size,
        mode,
        uid: sx.stx_uid,
        gid: sx.stx_gid,
        atime: TimeStamp {
            sec: sx.stx_atime.tv_sec,
            nsec: sx.stx_atime.tv_nsec,
        },
        mtime: TimeStamp {
            sec: sx.stx_mtime.tv_sec,
            nsec: sx.stx_mtime.tv_nsec,
        },
        ctime: TimeStamp {
            sec: sx.stx_ctime.tv_sec,
            nsec: sx.stx_ctime.tv_nsec,
        },
        btime: has_btime.then_some(TimeStamp {
            sec: sx.stx_btime.tv_sec,
            nsec: sx.stx_btime.tv_nsec,
        }),
        nlink: sx.stx_nlink as u64,
        rdev_major: sx.stx_rdev_major,
        rdev_minor: sx.stx_rdev_minor,
        dev_major: sx.stx_dev_major,
        dev_minor: sx.stx_dev_minor,
        blksize: sx.stx_blksize as u64,
        blocks: sx.stx_blocks,
        ino: sx.stx_ino,
        link_target,
    })
}

/// Filesystem status (via `statfs`).
#[derive(Debug, Clone)]
pub struct FsStat {
    pub fs_type: i64,
    pub bsize: i64,
    pub frsize: i64,
    pub blocks: u64,
    pub bfree: u64,
    pub bavail: u64,
    pub files: u64,
    pub ffree: u64,
    pub fsid: String,
    pub namelen: i64,
}

/// Stat the filesystem containing `path`.
pub fn fs_stat(path: &str) -> std::io::Result<FsStat> {
    use rustix::fs::statfs;
    let s = statfs(Path::new(path)).map_err(std::io::Error::from)?;
    let fsid = format!("{:?}", s.f_fsid);
    // Fsid Debug renders as `Fsid { val: [a, b] }`; combine into u64 hex.
    let vals: Vec<i64> = fsid
        .split(|c: char| !(c.is_ascii_digit() || c == '-'))
        .filter_map(|t| t.parse::<i64>().ok())
        .collect();
    let fsid_hex = match vals.as_slice() {
        [a, b] => (*b as u32 as u64) | ((*a as u32 as u64) << 32),
        _ => 0,
    };
    Ok(FsStat {
        fs_type: s.f_type,
        bsize: s.f_bsize,
        frsize: s.f_frsize,
        blocks: s.f_blocks,
        bfree: s.f_bfree,
        bavail: s.f_bavail,
        files: s.f_files,
        ffree: s.f_ffree,
        fsid: format!("{fsid_hex:016x}"),
        namelen: s.f_namelen,
    })
}

/// Filesystem magic -> GNU `%T` name.
pub fn fs_type_name(fs_type: i64) -> &'static str {
    match fs_type as u64 {
        0xef53 => "ext2/ext3",
        0x1021994 => "tmpfs",
        0x58465342 => "xfs",
        0x9123683e => "btrfs",
        0x6969 => "nfs",
        0x696a => "nfs4",
        0x65735546 => "fuseblk",
        0x794c7630 => "overlay",
        0x4d44 => "vfat",
        0x2011bab0 => "exfat",
        0x5346544e => "ntfs",
        0x9660 => "iso9660",
        0x15013346 => "udf",
        0x2fc12fc1 => "zfs",
        0x1373a4ed => "cifs",
        _ => "unknown",
    }
}

/// Mode permission string like `-rw-rw-r--`.
pub fn mode_string(st: &FileStat) -> String {
    let mode = st.mode & 0o7777;
    let mut s = String::with_capacity(10);
    s.push(st.kind.leading_char());
    let bits = [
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
    for (i, (bit, ch)) in bits.iter().enumerate() {
        let mut c = if mode & bit != 0 { *ch } else { '-' };
        if (i == 2 && mode & 0o4000 != 0) || (i == 5 && mode & 0o2000 != 0) {
            c = if c == 'x' { 's' } else { 'S' };
        } else if i == 8 && mode & 0o1000 != 0 {
            c = if c == 'x' { 't' } else { 'T' };
        }
        s.push(c);
    }
    s
}

/// Look up a user name in /etc/passwd.
pub fn user_name(uid: u32) -> String {
    fs::read_to_string("/etc/passwd")
        .ok()
        .and_then(|t| {
            t.lines().find_map(|l| {
                let mut it = l.split(':');
                let name = it.next()?;
                let id: u32 = it.nth(1)?.parse().ok()?;
                (id == uid).then(|| name.to_string())
            })
        })
        .unwrap_or_else(|| "UNKNOWN".to_string())
}

/// Look up a group name in /etc/group.
pub fn group_name(gid: u32) -> String {
    fs::read_to_string("/etc/group")
        .ok()
        .and_then(|t| {
            t.lines().find_map(|l| {
                let mut it = l.split(':');
                let name = it.next()?;
                let id: u32 = it.nth(1)?.parse().ok()?;
                (id == gid).then(|| name.to_string())
            })
        })
        .unwrap_or_else(|| "UNKNOWN".to_string())
}

/// GNU shell-style single-quote quoting (always quotes).
pub fn shell_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for c in s.chars() {
        match c {
            '\'' => out.push_str("'\\''"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                out.push_str(&format!("\\{:03o}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('\'');
    out
}

/// Format a timestamp as `YYYY-MM-DD HH:MM:SS.NNNNNNNNN +ZZZZ` (local time).
pub fn fmt_time(ts: TimeStamp) -> String {
    let Some(dt) = chrono::DateTime::from_timestamp(ts.sec, ts.nsec) else {
        return String::new();
    };
    let dt = dt.with_timezone(&chrono::Local);
    format!(
        "{}.{:09} {}",
        dt.format("%Y-%m-%d %H:%M:%S"),
        ts.nsec,
        dt.format("%z")
    )
}

/// Mount point containing `path` (longest prefix in /proc/self/mountinfo).
pub fn mount_point(path: &str) -> String {
    let Ok(info) = fs::read_to_string("/proc/self/mountinfo") else {
        return String::new();
    };
    let abs = if path.starts_with('/') {
        path.to_string()
    } else {
        std::env::current_dir()
            .map(|d| format!("{}/{}", d.display(), path))
            .unwrap_or_else(|_| path.to_string())
    };
    let mut best = String::new();
    for line in info.lines() {
        // mountinfo: id parent maj:min root mount_point opts ...
        let mut fields = line.split_whitespace();
        let _id = fields.next();
        let _parent = fields.next();
        let _majmin = fields.next();
        let _root = fields.next();
        let Some(mp) = fields.next() else { continue };
        let mp = mp
            .replace("\\040", " ")
            .replace("\\011", "\t")
            .replace("\\012", "\n");
        let mp = mp.replace("\\134", "\\");
        let matches = if mp == "/" {
            true
        } else {
            abs == mp || abs.starts_with(&format!("{mp}/"))
        };
        if matches && (best.is_empty() || mp.len() > best.len()) {
            best = mp;
        }
    }
    best
}

/// Full GNU-style default report for one file.
pub fn report(path: &str, st: &FileStat) -> String {
    let perms = mode_string(st);
    let oct = format!("{:04o}", st.mode & 0o7777);
    let uname = user_name(st.uid);
    let gname = group_name(st.gid);
    let mut file_line = path.to_string();
    if let Some(t) = &st.link_target {
        file_line.push_str(" -> ");
        file_line.push_str(t);
    }
    let devtype = if st.kind == FileKind::Block || st.kind == FileKind::Char {
        format!("     Device type: {},{}", st.rdev_major, st.rdev_minor)
    } else {
        String::new()
    };
    let btime = st.btime.map(fmt_time).unwrap_or_else(|| "-".to_string());
    format!(
        "  File: {file_line}\n  Size: {size:<10}\tBlocks: {blocks:<10} IO Block: {blksize:<6} {desc}\nDevice: {dmaj},{dmin}\tInode: {ino:<11} Links: {nlink}{devtype}\nAccess: ({oct}/{perms})  Uid: ({uid:>5}/{uname:>8})   Gid: ({gid:>5}/{gname:>8})\nAccess: {at}\nModify: {mt}\nChange: {ct}\n Birth: {bt}",
        size = st.size,
        blocks = st.blocks,
        blksize = st.blksize,
        desc = st.kind.describe(st.size),
        dmaj = st.dev_major,
        dmin = st.dev_minor,
        ino = st.ino,
        nlink = st.nlink,
        uid = st.uid,
        gid = st.gid,
        at = fmt_time(st.atime),
        mt = fmt_time(st.mtime),
        ct = fmt_time(st.ctime),
        bt = btime,
    )
}

/// GNU `-f` quoting: double quotes with backslash escapes.
fn fs_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                out.push_str(&format!("\\{:03o}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// GNU-style default report for a filesystem.
pub fn fs_report(path: &str, fs: &FsStat) -> String {
    format!(
        "  File: {}\n    ID: {} Namelen: {}     Type: {}\nBlock size: {:<10} Fundamental block size: {}\nBlocks: Total: {}  Free: {}   Available: {}\nInodes: Total: {}   Free: {}",
        fs_quote(path),
        fs.fsid,
        fs.namelen,
        fs_type_name(fs.fs_type),
        fs.bsize,
        fs.frsize,
        fs.blocks,
        fs.bfree,
        fs.bavail,
        fs.files,
        fs.ffree,
    )
}

/// `%N`-style name: shell-quoted, plus ` -> 'target'` for symlinks.
pub fn quoted_name(path: &str, st: Option<&FileStat>) -> String {
    let mut s = shell_quote(path);
    if let Some(st) = st {
        if let Some(t) = &st.link_target {
            s.push_str(" -> ");
            s.push_str(&shell_quote(t));
        }
    }
    s
}

/// Expand one `%` directive for file mode. Returns None -> print `?`.
fn file_directive(c: char, path: &str, st: &FileStat) -> Option<String> {
    let perms = mode_string(st);
    Some(match c {
        'a' => format!("{:o}", st.mode & 0o7777),
        'A' => perms,
        'b' => st.blocks.to_string(),
        'B' => "512".to_string(),
        'C' => "?".to_string(),
        'd' => dev_dec(st.dev_major, st.dev_minor),
        'D' => format!("{:x}", dev_hex(st.dev_major, st.dev_minor)),
        'f' => format!("{:x}", st.mode),
        'F' => st.kind.type_name().to_string(),
        'g' => st.gid.to_string(),
        'G' => group_name(st.gid),
        'h' => st.nlink.to_string(),
        'i' => st.ino.to_string(),
        'm' => mount_point(path),
        'n' => path.to_string(),
        'N' => quoted_name(path, Some(st)),
        'o' => st.blksize.to_string(),
        's' => st.size.to_string(),
        't' => format!("{:x}", st.rdev_major),
        'T' => format!("{:x}", st.rdev_minor),
        'u' => st.uid.to_string(),
        'U' => user_name(st.uid),
        'w' => st.btime.map(fmt_time).unwrap_or_else(|| "-".into()),
        'W' => st
            .btime
            .map(|b| b.sec.to_string())
            .unwrap_or_else(|| "0".into()),
        'x' => fmt_time(st.atime),
        'X' => st.atime.sec.to_string(),
        'y' => fmt_time(st.mtime),
        'Y' => st.mtime.sec.to_string(),
        'z' => fmt_time(st.ctime),
        'Z' => st.ctime.sec.to_string(),
        '%' => "%".to_string(),
        _ => return None,
    })
}

/// Linux `makedev(3)`: pack major/minor into a `dev_t` value.
fn makedev(maj: u32, min: u32) -> u64 {
    (((maj as u64) & 0xfff) << 8)
        | ((min as u64) & 0xff)
        | (((min as u64) & !0xff) << 12)
        | (((maj as u64) & !0xfff) << 32)
}

fn dev_dec(maj: u32, min: u32) -> String {
    makedev(maj, min).to_string()
}

fn dev_hex(maj: u32, min: u32) -> u64 {
    makedev(maj, min)
}

/// Expand `--format`/`--printf`/`-c` for one file. `escapes` = --printf mode.
pub fn format_file(
    fmt: &str,
    path: &str,
    st: &FileStat,
    escapes: bool,
    trailing_nl: bool,
) -> String {
    let mut out = String::new();
    let mut chars = fmt.chars().peekable();
    while let Some(c) = chars.next() {
        if escapes && c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some('a') => out.push('\x07'),
                Some('b') => out.push('\x08'),
                Some('f') => out.push('\x0c'),
                Some('v') => out.push('\x0b'),
                Some('\\') => out.push('\\'),
                Some('0') => {
                    let mut v = 0u32;
                    for _ in 0..3 {
                        if let Some(&d) = chars.peek() {
                            if d.is_digit(8) {
                                v = v * 8 + d.to_digit(8).unwrap();
                                chars.next();
                            }
                        }
                    }
                    if let Some(ch) = char::from_u32(v) {
                        out.push(ch);
                    }
                }
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
            continue;
        }
        if c == '%' {
            match chars.next() {
                Some('%') => out.push('%'),
                Some(d) => match file_directive(d, path, st) {
                    Some(s) => out.push_str(&s),
                    None => out.push('?'),
                },
                None => out.push('%'),
            }
        } else {
            out.push(c);
        }
    }
    if trailing_nl {
        out.push('\n');
    }
    out
}

/// Expand format for filesystem mode (`-f`).
pub fn format_fs(fmt: &str, path: &str, fs: &FsStat, escapes: bool, trailing_nl: bool) -> String {
    let mut out = String::new();
    let mut chars = fmt.chars().peekable();
    while let Some(c) = chars.next() {
        if escapes && c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some('\\') => out.push('\\'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
            continue;
        }
        if c == '%' {
            match chars.next() {
                Some('%') => out.push('%'),
                Some(d) => {
                    let v = match d {
                        'a' => fs.bavail.to_string(),
                        'b' => fs.blocks.to_string(),
                        'c' => fs.files.to_string(),
                        'd' => fs.ffree.to_string(),
                        'f' => fs.bfree.to_string(),
                        'i' => fs.fsid.clone(),
                        'l' => fs.namelen.to_string(),
                        'n' => path.to_string(),
                        's' => fs.frsize.to_string(),
                        'S' => fs.bsize.to_string(),
                        't' => format!("{:x}", fs.fs_type as u64),
                        'T' => fs_type_name(fs.fs_type).to_string(),
                        _ => "?".to_string(),
                    };
                    out.push_str(&v);
                }
                None => out.push('%'),
            }
        } else {
            out.push(c);
        }
    }
    if trailing_nl {
        out.push('\n');
    }
    out
}

/// Terse one-line format for a file.
pub fn terse_file(path: &str, st: &FileStat) -> String {
    let btime = st.btime.map(|b| b.sec).unwrap_or(0);
    format!(
        "{} {} {} {:x} {} {} {:x} {} {} {:x} {:x} {} {} {} {} {}\n",
        path,
        st.size,
        st.blocks,
        st.mode,
        st.uid,
        st.gid,
        dev_hex(st.dev_major, st.dev_minor),
        st.ino,
        st.nlink,
        st.rdev_major,
        st.rdev_minor,
        st.atime.sec,
        st.mtime.sec,
        st.ctime.sec,
        btime,
        st.blksize,
    )
}

/// Terse one-line format for a filesystem: `%n %i %l %t %s %S %b %f %a %c %d`.
pub fn terse_fs(path: &str, fs: &FsStat) -> String {
    format!(
        "{} {} {} {:x} {} {} {} {} {} {} {}\n",
        path,
        fs.fsid,
        fs.namelen,
        fs.fs_type as u64,
        fs.frsize,
        fs.bsize,
        fs.blocks,
        fs.bfree,
        fs.bavail,
        fs.files,
        fs.ffree,
    )
}
