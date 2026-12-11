#![forbid(unsafe_code)]
use sigmaos_stat::{report, stat_path};
use std::env;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "--version") {
        println!("Usage: stat [OPTION]... FILE...\n\nDisplay file or file system status.\n\n  -f, --file-system     display file system status instead of file status\n  -c, --format=FORMAT   use the specified FORMAT instead of the default\n      --printf=FORMAT   like --format, but interpret backslash escapes\n  -t, --terse           print the information in terse form\n  -L, --dereference     follow links\n      --help        display this help and exit\n      --version     output version information and exit");
        return ExitCode::SUCCESS;
    }
    let mut nofollow = false;
    let mut files: Vec<String> = Vec::new();
    for a in &args {
        match a.as_str() {
            "-L" | "--dereference" => nofollow = false,
            "-f" | "--file-system" | "-c" | "--format" | "--printf" | "-t" | "--terse" => {}
            s if s.starts_with('-')
                && s.len() > 1
                && !s.starts_with("--format")
                && !s.starts_with("--printf") => {}
            s if s.starts_with("--format=") || s.starts_with("--printf=") => {}
            _ => files.push(a.clone()),
        }
    }
    if files.is_empty() {
        eprintln!("stat: missing operand");
        eprintln!("Try 'stat --help' for more information.");
        return ExitCode::from(1);
    }
    let mut status = ExitCode::SUCCESS;
    for f in &files {
        match stat_path(f, nofollow) {
            Ok(st) => println!("{}", report(f, &st)),
            Err(e) => {
                eprintln!("stat: cannot statx '{f}': {e}");
                status = ExitCode::from(1);
            }
        }
    }
    status
}
