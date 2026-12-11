#![forbid(unsafe_code)]
use sigmaos_stat::{
    format_file, format_fs, fs_report, fs_stat, report, stat_path, terse_file, terse_fs,
};
use std::env;
use std::ffi::OsString;
use std::process::ExitCode;

fn usage() {
    println!("Usage: stat [OPTION]... FILE...\n\nDisplay file or file system status.\n\n  -f, --file-system     display file system status instead of file status\n  -c, --format=FORMAT   use the specified FORMAT instead of the default\n      --printf=FORMAT   like --format, but interpret backslash escapes\n  -t, --terse           print the information in terse form\n  -L, --dereference     follow links\n      --help        display this help and exit\n      --version     output version information and exit");
}

struct Opts {
    fs: bool,
    deref: bool,
    terse: bool,
    /// (format, interpret_escapes, trailing_newline)
    format: Option<(String, bool, bool)>,
    files: Vec<OsString>,
}

fn parse_args(args: &[OsString]) -> Result<Opts, String> {
    let mut o = Opts {
        fs: false,
        deref: false,
        terse: false,
        format: None,
        files: Vec::new(),
    };
    let mut i = 0;
    let mut end_opts = false;
    while i < args.len() {
        let a = args[i].to_string_lossy().into_owned();
        if end_opts {
            o.files.push(args[i].clone());
            i += 1;
            continue;
        }
        match a.as_str() {
            "--" => end_opts = true,
            "-f" | "--file-system" => o.fs = true,
            "-L" | "--dereference" => o.deref = true,
            "-t" | "--terse" => o.terse = true,
            "-c" | "--format" => {
                i += 1;
                if i >= args.len() {
                    return Err("option requires an argument -- 'c'".into());
                }
                o.format = Some((args[i].to_string_lossy().into_owned(), false, true));
            }
            "--printf" => {
                i += 1;
                if i >= args.len() {
                    return Err("option '--printf' requires an argument".into());
                }
                o.format = Some((args[i].to_string_lossy().into_owned(), true, false));
            }
            s if s.starts_with("--format=") => {
                o.format = Some((s[9..].to_string(), false, true));
            }
            s if s.starts_with("--printf=") => {
                o.format = Some((s[9..].to_string(), true, false));
            }
            s if s.starts_with("-c") && s.len() > 2 => {
                o.format = Some((s[2..].to_string(), false, true));
            }
            s if s.starts_with('-') && s.len() > 1 => {
                return Err(format!("invalid option -- '{}'", &s[1..2]));
            }
            _ => o.files.push(args[i].clone()),
        }
        i += 1;
    }
    Ok(o)
}

fn lossy(p: &OsString) -> String {
    p.to_string_lossy().into_owned()
}

fn main() -> ExitCode {
    let args: Vec<OsString> = env::args_os().skip(1).collect();
    if args.iter().any(|a| a == "--help") {
        usage();
        return ExitCode::SUCCESS;
    }
    if args.iter().any(|a| a == "--version") {
        println!("stat (SigmaOS) 0.1.0");
        return ExitCode::SUCCESS;
    }
    let opts = match parse_args(&args) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("stat: {e}");
            eprintln!("Try 'stat --help' for more information.");
            return ExitCode::from(1);
        }
    };
    if opts.files.is_empty() {
        eprintln!("stat: missing operand");
        eprintln!("Try 'stat --help' for more information.");
        return ExitCode::from(1);
    }
    let nofollow = !opts.deref;
    let mut status = ExitCode::SUCCESS;
    for f in &opts.files {
        let path = lossy(f);
        if opts.fs {
            match fs_stat(&path) {
                Ok(fs) => {
                    if let Some((fmt, esc, nl)) = &opts.format {
                        print!("{}", format_fs(fmt, &path, &fs, *esc, *nl));
                    } else if opts.terse {
                        print!("{}", terse_fs(&path, &fs));
                    } else {
                        println!("{}", fs_report(&path, &fs));
                    }
                }
                Err(e) => {
                    eprintln!("stat: cannot statx '{path}': {e}");
                    status = ExitCode::from(1);
                }
            }
        } else {
            match stat_path(&path, nofollow) {
                Ok(st) => {
                    if let Some((fmt, esc, nl)) = &opts.format {
                        print!("{}", format_file(fmt, &path, &st, *esc, *nl));
                    } else if opts.terse {
                        print!("{}", terse_file(&path, &st));
                    } else {
                        println!("{}", report(&path, &st));
                    }
                }
                Err(e) => {
                    eprintln!("stat: cannot statx '{path}': {e}");
                    status = ExitCode::from(1);
                }
            }
        }
    }
    status
}
