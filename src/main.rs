#![forbid(unsafe_code)]

use std::env;
use std::ffi::OsString;
use std::os::unix::ffi::OsStrExt;

fn main() {
    let raw: Vec<OsString> = env::args_os().collect();
    let argv0 = raw
        .first()
        .map(|s| s.as_bytes().to_vec())
        .unwrap_or_default();
    let prog = match argv0.iter().rposition(|&b| b == b'/') {
        Some(p) => argv0[p + 1..].to_vec(),
        None => argv0.clone(),
    };
    let args: Vec<Vec<u8>> = raw.iter().skip(1).map(|s| s.as_bytes().to_vec()).collect();
    sigmaos_stat::stat_run(&prog, &argv0, &args);
}
