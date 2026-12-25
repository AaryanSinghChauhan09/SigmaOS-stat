//! Faithful port of GNU coreutils 9.4 stat(1): stat.c — statx/statfs
//! collection, print_it format engine (printf flags, H/L modifiers,
//! backslash escapes, warnings), quotearg (all QUOTING_STYLE values),
//! glibc getopt_long emulation, --cached argmatch.
#![allow(unsafe_code)]
// SAFETY: unsafe is confined to libc FFI (locale/errno/iswprint/fsid),
// matching the established SigmaOS port pattern.

use std::sync::OnceLock;

// ------------------------------------------------------------------
// Locale detection (gnulib gettext_quote / MB_CUR_MAX)
// ------------------------------------------------------------------

/// Whether the locale codeset is UTF-8 (single-byte locales get ''
/// quotes and per-byte isprint checks, like MB_CUR_MAX == 1).
pub fn is_utf8_locale() -> bool {
    static UTF8: OnceLock<bool> = OnceLock::new();
    *UTF8.get_or_init(|| {
        // SAFETY: one-time locale probe at first use.
        unsafe {
            libc::setlocale(libc::LC_ALL, c"".as_ptr());
            let cs = libc::nl_langinfo(libc::CODESET);
            if cs.is_null() {
                return false;
            }
            let v = std::ffi::CStr::from_ptr(cs).to_string_lossy();
            let u = v.to_ascii_uppercase();
            u.contains("UTF-8") || u.contains("UTF8")
        }
    })
}

fn unibyte_locale() -> bool {
    !is_utf8_locale()
}
// ------------------------------------------------------------------
// quotearg: faithful port of quotearg_buffer_restyled for the styles
// pathchk needs (shell_escape+colon, shell_escape_always, locale).
// ------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum QStyle {
    /// Resolved shell_always_quoting_style (all shell styles resolve
    /// to this inside quotearg_buffer_restyled).
    ShellAlways,
    /// c_quoting_style (single-quote restyle).
    CQuote,
    /// locale_quoting_style.
    Locale,
    /// clocale_quoting_style.
    Clocale,
    /// escape_quoting_style (backslash escapes, no quotes).
    Escape,
}

struct QState {
    out: Vec<u8>,
    elide: bool,
    style: QStyle,
    escaping: bool,
    pending_shell_escape_end: bool,
    encountered_single_quote: bool,
    all_compat: bool,
    unibyte: bool,
    qtt_colon: bool,
}

impl QState {
    #[inline]
    fn store(&mut self, c: u8) {
        self.out.push(c);
    }

    /// START_ESC — Err means C `goto force_outer_quoting_style`.
    fn start_esc(&mut self) -> Result<(), ()> {
        if self.elide {
            return Err(());
        }
        self.escaping = true;
        if self.style == QStyle::ShellAlways && !self.pending_shell_escape_end {
            self.store(b'\'');
            self.store(b'$');
            self.store(b'\'');
            self.pending_shell_escape_end = true;
        }
        self.store(b'\\');
        Ok(())
    }

    /// END_ESC — runs before every store_c.
    fn end_esc(&mut self) {
        if self.pending_shell_escape_end && !self.escaping {
            self.store(b'\'');
            self.store(b'\'');
            self.pending_shell_escape_end = false;
        }
    }
}

/// UTF-8 quote marks for locale/clocale_quoting_style
/// (gettext_quote fallback).
fn locale_quotes(style: QStyle) -> (&'static [u8], &'static [u8]) {
    if is_utf8_locale() {
        ("\u{2018}".as_bytes(), "\u{2019}".as_bytes())
    } else if style == QStyle::Clocale {
        (b"`", b"'")
    } else {
        (b"'", b"'")
    }
}

/// scan one char / multibyte sequence: (length, printable)
fn scan_mb(arg: &[u8], i: usize, unibyte: bool) -> (usize, bool) {
    if unibyte {
        let c = arg[i];
        return (1, (0x20..=0x7e).contains(&c));
    }
    let rest = &arg[i..];
    match std::str::from_utf8(rest) {
        Ok(s) => {
            let ch = s.chars().next().unwrap();
            (ch.len_utf8(), is_c32print(ch))
        }
        Err(e) => {
            let v = e.valid_up_to();
            if v > 0 {
                let ch = std::str::from_utf8(&rest[..v])
                    .unwrap()
                    .chars()
                    .next()
                    .unwrap();
                (ch.len_utf8(), is_c32print(ch))
            } else {
                (1, false)
            }
        }
    }
}

extern "C" {
    /// POSIX iswprint(3); wint_t is u32 on Linux.
    fn iswprint(wc: u32) -> i32;
}

/// gnulib c32isprint on glibc/Linux resolves to the system iswprint(3)
/// under the (already set) locale.
fn is_c32print(ch: char) -> bool {
    // SAFETY: iswprint is always safe to call; the locale was set by
    // is_utf8_locale() before any multibyte scan.
    unsafe { iswprint(ch as u32) != 0 }
}

/// Result of one quotearg_buffer_restyled pass: output bytes plus the
/// state variables that persist across C's `goto process_input`
/// re-run (pending_shell_escape_end, encountered_single_quote,
/// all_c_and_shell_quote_compat are declared before the label in
/// coreutils 9.4's quotearg.c and therefore carry over).
#[derive(Default)]
pub struct QResult {
    out: Vec<u8>,
    pending_end: bool,
    all_compat: bool,
    encountered_sq: bool,
}

/// One pass of quotearg_buffer_restyled.
/// `pending0` seeds pending_shell_escape_end (nonzero only on the
/// C-faithful re-run after the single-quote scan pass).
/// Err(()) == C `goto force_outer_quoting_style`.
fn quotearg_pass(
    arg: &[u8],
    elide: bool,
    style: QStyle,
    qtt_colon: bool,
    pending0: bool,
) -> Result<QResult, ()> {
    let n = arg.len();
    let (left_quote, right_quote) = if style == QStyle::Locale || style == QStyle::Clocale {
        locale_quotes(style)
    } else {
        (&b"'"[..], &b"'"[..])
    };
    // quote_string: c/shell styles use "'" (shell) or "\"" (c);
    // locale uses right_quote.
    let quote_string: &[u8] = match style {
        QStyle::CQuote => b"\"",
        QStyle::Locale | QStyle::Clocale => right_quote,
        QStyle::Escape => b"",
        _ => b"'",
    };
    // is_shell: C `quoting_style == shell_always_quoting_style` after
    // style resolution — true for both ShellAlways and CQuote? No:
    // CQuote is the literal c_quoting_style, not shell_always.
    let is_shell = style == QStyle::ShellAlways;

    let mut q = QState {
        out: Vec::new(),
        elide,
        style,
        escaping: false,
        pending_shell_escape_end: pending0,
        encountered_single_quote: false,
        all_compat: true,
        unibyte: unibyte_locale(),
        qtt_colon,
    };

    // ---- style-resolution switch ----
    match style {
        QStyle::CQuote => {
            if !elide {
                q.store(b'"');
            }
        }
        QStyle::Locale | QStyle::Clocale => {
            if !elide {
                for &b in left_quote {
                    q.store(b);
                }
            }
        }
        QStyle::Escape => {}
        QStyle::ShellAlways => {
            if !elide {
                q.store(b'\'');
            }
        }
    }

    let mut i = 0usize;
    while i < n {
        q.escaping = false;
        let mut is_right_quote = false;
        // backslash_escapes && style != shell_always && quote_string_len
        // && memeq(arg+i, quote_string)
        if style != QStyle::ShellAlways
            && !quote_string.is_empty()
            && arg[i..].starts_with(quote_string)
        {
            if elide {
                return Err(());
            }
            is_right_quote = true;
        }

        let c = arg[i];
        let mut compat = false;
        let mut esc: Option<u8> = None;
        let mut mb: Option<(usize, bool)> = None;
        let mut pre: Option<&'static [u8]> = None;

        match c {
            0 => {
                q.start_esc()?;
                if style != QStyle::ShellAlways && i + 1 < n && arg[i + 1].is_ascii_digit() {
                    q.store(b'0');
                    q.store(b'0');
                }
                // c = '0' → store_c stores '0' after the escape prefix
                q.end_esc();
                q.store(b'0');
                if !compat {
                    q.all_compat = false;
                }
                i += 1;
                continue;
            }
            b'?' => {
                // trigraph split only for c_quoting_style with
                // QA_SPLIT_TRIGRAPHS — never set for our callers.
                if is_shell && elide {
                    return Err(());
                }
            }
            0x07 => esc = Some(b'a'),
            0x08 => esc = Some(b'b'),
            0x0c => esc = Some(b'f'),
            b'\n' => {
                if is_shell && elide {
                    return Err(());
                }
                esc = Some(b'n');
            }
            b'\r' => {
                if is_shell && elide {
                    return Err(());
                }
                esc = Some(b'r');
            }
            b'\t' => {
                if is_shell && elide {
                    return Err(());
                }
                esc = Some(b't');
            }
            0x0b => esc = Some(b'v'),
            b'\\' => {
                if is_shell {
                    if elide {
                        return Err(());
                    }
                    // goto store_c: raw backslash
                } else {
                    esc = Some(b'\\');
                }
            }
            b'{' | b'}' => {
                if n == 1 {
                    // isolated → falls into #/~ group → i==0 →
                    // space/special group
                    compat = true;
                    if is_shell && elide {
                        return Err(());
                    }
                }
            }
            b'#' | b'~' => {
                if i == 0 {
                    compat = true;
                    if is_shell && elide {
                        return Err(());
                    }
                }
            }
            b' ' => {
                compat = true;
                if is_shell && elide {
                    return Err(());
                }
            }
            b'!' | b'"' | b'$' | b'&' | b'(' | b')' | b'*' | b';' | b'<' | b'=' | b'>' | b'['
            | b'^' | b'`' | b'|' => {
                if is_shell && elide {
                    return Err(());
                }
            }
            b'\'' => {
                q.encountered_single_quote = true;
                compat = true;
                if is_shell {
                    if elide {
                        return Err(());
                    }
                    pre = Some(b"'\\'");
                    q.pending_shell_escape_end = false;
                }
            }
            b'%'
            | b'+'
            | b','
            | b'-'
            | b'.'
            | b'/'
            | b'0'..=b'9'
            | b'A'..=b'Z'
            | b']'
            | b'_'
            | b'a'..=b'z'
            | b':' => {
                compat = true;
            }
            _ => {
                mb = Some(scan_mb(arg, i, q.unibyte));
            }
        }

        if let Some((m, printable)) = mb {
            compat = printable;
            if 1 < m || (!printable) {
                // multibyte sequence or unprintable unibyte char
                let ilim = i + m;
                let mut j = i;
                let mut cc = arg[j];
                loop {
                    if !printable {
                        q.start_esc()?;
                        q.store(b'0' + (cc >> 6));
                        q.store(b'0' + ((cc >> 3) & 7));
                        cc = b'0' + (cc & 7);
                    } else if is_right_quote {
                        q.store(b'\\');
                        is_right_quote = false;
                    }
                    if ilim <= j + 1 {
                        break;
                    }
                    q.end_esc();
                    q.store(cc);
                    j += 1;
                    cc = arg[j];
                }
                q.end_esc();
                q.store(cc);
                if !compat {
                    q.all_compat = false;
                }
                i = j + 1;
                continue;
            }
        }

        // quote_these_too escape: consulted when
        // ((backslash_escapes && style != shell_always) || elide)
        // && quote_these_too && bit(c).  backslash_escapes and
        // quote_string_len are always true for our styles; only ':'
        // is ever flagged.
        if !is_right_quote && (!is_shell || elide) && q.qtt_colon && c == b':' {
            q.start_esc()?;
            q.end_esc();
            q.store(b':');
            if !compat {
                q.all_compat = false;
            }
            i += 1;
            continue;
        }

        if let Some(p) = pre {
            for &b in p {
                q.store(b);
            }
        }
        if esc.is_some() {
            q.start_esc()?;
        }
        q.end_esc();
        q.store(esc.unwrap_or(c));
        if !compat {
            q.all_compat = false;
        }
        i += 1;
    }

    if q.out.is_empty() && is_shell && elide {
        return Err(());
    }

    // closing quote_string
    if !elide {
        for &b in quote_string {
            q.store(b);
        }
    }
    Ok(QResult {
        out: q.out,
        pending_end: q.pending_shell_escape_end,
        all_compat: q.all_compat,
        encountered_sq: q.encountered_single_quote,
    })
}

/// Non-elide shell_always pass with the C-faithful single-quote
/// handling: a scan pass detects whether every character is compatible
/// with both C and shell quoting; if so the result is restyled to
/// c_quoting_style, otherwise the pass re-runs with
/// pending_shell_escape_end carried over from the scan.
fn quotearg_shell_full(arg: &[u8], qtt_colon: bool) -> Vec<u8> {
    let r = quotearg_pass(arg, false, QStyle::ShellAlways, qtt_colon, false).unwrap_or_default();
    if !r.encountered_sq {
        return r.out;
    }
    if r.all_compat {
        return quotearg_pass(arg, false, QStyle::CQuote, qtt_colon, false)
            .map(|x| x.out)
            .unwrap_or_default();
    }
    quotearg_pass(arg, false, QStyle::ShellAlways, qtt_colon, r.pending_end)
        .map(|x| x.out)
        .unwrap_or_default()
}

/// quotef(): shell-escape quoting with ':' in quote_these_too.
/// Used for file-name diagnostics (coreutils quotef).
pub fn quotef(name: &[u8]) -> Vec<u8> {
    match quotearg_pass(name, true, QStyle::ShellAlways, true, false) {
        Ok(v) => v.out,
        Err(()) => quotearg_shell_full(name, false),
    }
}

/// quoteaf(): shell_escape_always_quoting_style — always '…' quoted,
/// restyled to "…" when a single quote is the only problem.
pub fn quoteaf(name: &[u8]) -> Vec<u8> {
    quotearg_shell_full(name, false)
}

/// quote(): locale_quoting_style — always quoted, C-style escapes.
pub fn quote_locale(name: &[u8]) -> Vec<u8> {
    quotearg_pass(name, false, QStyle::Locale, false, false)
        .map(|x| x.out)
        .unwrap_or_default()
}
/// Mirrors gnulib `emit_ancillary_info`: returns true when the
/// effective LC_MESSAGES locale name starts with "en_" (English
/// locales suppress the --help translation-bugs line). Applies
/// `setlocale(LC_ALL, "")` first, like `initialize_main`.
pub fn lc_messages_is_en() -> bool {
    // SAFETY: setlocale with valid category and ""/NULL pointers is
    // always safe; the returned pointer is a static C string.
    unsafe {
        libc::setlocale(libc::LC_ALL, c"".as_ptr());
        let p = libc::setlocale(libc::LC_MESSAGES, std::ptr::null());
        if p.is_null() {
            return false;
        }
        std::ffi::CStr::from_ptr(p).to_bytes().starts_with(b"en_")
    }
}

use std::ffi::CStr;
#[cfg(unix)]
#[allow(dead_code)]
fn errno() -> i32 {
    // SAFETY: __errno_location is always available on Linux/glibc.
    unsafe { *libc::__errno_location() }
}

/// strerror(3) text for `errno`, matching error(3) output.
pub fn errno_str(e: i32) -> Vec<u8> {
    // SAFETY: strerror returns a pointer to a static C string.
    unsafe {
        let p = libc::strerror(e);
        if p.is_null() {
            Vec::new()
        } else {
            CStr::from_ptr(p).to_bytes().to_vec()
        }
    }
}
fn stderr_write(b: &[u8]) {
    flush_stdout();
    // SAFETY: write stderr.
    unsafe {
        libc::write(libc::STDERR_FILENO, b.as_ptr() as *const _, b.len());
    }
}

thread_local! {
    static OUT_BUF: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
    static OUT_TTY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn out_tty() -> bool {
    OUT_TTY.with(|c| {
        let mut v = c.get();
        if !v {
            // SAFETY: isatty is always available.
            v = unsafe { libc::isatty(libc::STDOUT_FILENO) } == 1;
            c.set(v);
        }
        v
    })
}

fn stdout_write(b: &[u8]) {
    OUT_BUF.with(|o| o.borrow_mut().extend_from_slice(b));
    if out_tty() {
        // line-buffered: flush through the last newline
        let head: Vec<u8> = OUT_BUF.with(|o| {
            let mut o = o.borrow_mut();
            match o.iter().rposition(|&c| c == b'\n') {
                Some(nl) => o.drain(..=nl).collect(),
                None => Vec::new(),
            }
        });
        if !head.is_empty() {
            out_write_all(&head);
        }
    }
}

fn out_write_all(b: &[u8]) {
    // SAFETY: write stdout.
    unsafe {
        let mut off = 0usize;
        while off < b.len() {
            let n = libc::write(
                libc::STDOUT_FILENO,
                b[off..].as_ptr() as *const _,
                b.len() - off,
            );
            if n <= 0 {
                break;
            }
            off += n as usize;
        }
    }
}

fn flush_stdout() {
    let head: Vec<u8> = OUT_BUF.with(|o| std::mem::take(&mut *o.borrow_mut()));
    if !head.is_empty() {
        out_write_all(&head);
    }
}

/// exit(3) equivalent: flush stdio stdout first (atexit close_stdout).
fn xexit(code: i32) -> ! {
    flush_stdout();
    std::process::exit(code);
}

// ==================================================================
// sig2str.c / operand2sig.c — signal name machinery
// ==================================================================
// ==================================================================
// kill.c main() — faithful glibc getopt_long state machine
// (posix/getopt.c: exchange/advance/process_long_option ported)
// ==================================================================

const GETOPT_HELP_CHAR: i32 = -2;
const GETOPT_VERSION_CHAR: i32 = -3;

struct LongOpt {
    name: &'static [u8],
    has_arg: u8, // 0 none, 1 required
    val: i32,
}

/// One getopt result for kill's dispatch.
struct GOut {
    c: i32,
    /// attached/next-element argument bytes (required-arg opts, and
    /// optional-arg letters when rest-of-element exists)
    optarg: Option<Vec<u8>>,
}

enum GStep {
    Opt(GOut),
    Done,
}

/// Faithful port of glibc getopt state. `perm[k]` is the args index
/// sitting at argv position k+1 (argv[0]=prog is implicit).
struct GOpt {
    perm: Vec<usize>,
    argc: usize, // args.len() + 1
    optind: usize,
    first_nonopt: usize,
    last_nonopt: usize,
    /// (perm index, byte pos) of next unconsumed option char
    nextchar: Option<(usize, usize)>,
    posix: bool,
    longopts: &'static [LongOpt],
    optstring: &'static [u8],
}

impl GOpt {
    fn new(
        args: &[Vec<u8>],
        posix: bool,
        longopts: &'static [LongOpt],
        optstring: &'static [u8],
    ) -> Self {
        GOpt {
            perm: (0..args.len()).collect(),
            argc: args.len() + 1,
            optind: 1,
            first_nonopt: 1,
            last_nonopt: 1,
            nextchar: None,
            posix,
            longopts,
            optstring,
        }
    }

    /// glibc optstring class for short option `c`:
    /// 0=invalid, 1=optional arg (::), 2=no arg, 3=required arg (:)
    fn optclass(&self, c: u8) -> u8 {
        let s = self.optstring;
        let mut i = 0;
        // skip leading '+'/'-' ordering chars
        while i < s.len() && (s[i] == b'+' || s[i] == b'-') {
            i += 1;
        }
        while i < s.len() {
            if s[i] == c {
                if i + 1 < s.len() && s[i + 1] == b':' {
                    if i + 2 < s.len() && s[i + 2] == b':' {
                        return 1;
                    }
                    return 3;
                }
                return 2;
            }
            i += 1;
        }
        0
    }

    fn elem<'a>(&self, args: &'a [Vec<u8>], argv_idx: usize) -> &'a [u8] {
        &args[self.perm[argv_idx - 1]]
    }

    /// NONOPTION_P: doesn't start with '-' or is exactly "-".
    fn nonoption_p(&self, args: &[Vec<u8>], argv_idx: usize) -> bool {
        let e = self.elem(args, argv_idx);
        e.first() != Some(&b'-') || e.len() == 1
    }

    /// exchange(): swap nonopt block [first_nonopt,last_nonopt) with
    /// processed-option block [last_nonopt,optind), all argv indices.
    fn exchange(&mut self) {
        let (mut bottom, middle, mut top) =
            (self.first_nonopt - 1, self.last_nonopt - 1, self.optind - 1);
        while top > middle && middle > bottom {
            if top - middle > middle - bottom {
                let len = middle - bottom;
                for i in 0..len {
                    self.perm.swap(bottom + i, top - (middle - bottom) + i);
                }
                top -= len;
            } else {
                let len = top - middle;
                for i in 0..len {
                    self.perm.swap(bottom + i, middle + i);
                }
                bottom += len;
            }
        }
        self.first_nonopt += self.optind - self.last_nonopt;
        self.last_nonopt = self.optind;
    }

    /// The advance-to-next-element block of _getopt_internal_r.
    /// Returns: Some(step) when an option result/error/done is ready,
    /// None when nextchar was set for short-option processing.
    fn advance(&mut self, args: &[Vec<u8>], argv0: &[u8]) -> Result<Option<GStep>, ()> {
        if self.last_nonopt > self.optind {
            self.last_nonopt = self.optind;
        }
        if self.first_nonopt > self.optind {
            self.first_nonopt = self.optind;
        }

        if !self.posix {
            // PERMUTE
            if self.first_nonopt != self.last_nonopt && self.last_nonopt != self.optind {
                self.exchange();
            } else if self.last_nonopt != self.optind {
                self.first_nonopt = self.optind;
            }
            while self.optind < self.argc && self.nonoption_p(args, self.optind) {
                self.optind += 1;
            }
            self.last_nonopt = self.optind;
        }

        // "--" ends options: skip it, exchange with previous
        // non-options as if it were an option, skip the rest (all
        // orderings — glibc does this unconditionally).
        if self.optind != self.argc && self.elem(args, self.optind) == b"--" {
            self.optind += 1;
            if self.first_nonopt != self.last_nonopt && self.last_nonopt != self.optind {
                self.exchange();
            } else if self.first_nonopt == self.last_nonopt {
                self.first_nonopt = self.optind;
            }
            self.last_nonopt = self.argc;
            self.optind = self.argc;
        }

        if self.optind == self.argc {
            if self.first_nonopt != self.last_nonopt {
                self.optind = self.first_nonopt;
            }
            return Ok(Some(GStep::Done));
        }

        if self.nonoption_p(args, self.optind) {
            if self.posix {
                return Ok(Some(GStep::Done));
            }
            // RETURN_IN_ORDER unreachable for this optstring
            return Err(());
        }

        // option element found
        let e = self.elem(args, self.optind);
        if e.len() > 1 && e[1] == b'-' {
            // "--foo" is always a long option ("--" handled above)
            self.nextchar = Some((self.optind - 1, 2));
            return self.process_long(args, argv0).map(Some);
        }
        // short option cluster
        self.nextchar = Some((self.optind - 1, 1));
        Ok(None)
    }

    /// process_long_option: nextchar points at name start (after "--").
    fn process_long(&mut self, args: &[Vec<u8>], argv0: &[u8]) -> Result<GStep, ()> {
        let (pidx, cpos) = self.nextchar.take().unwrap();
        let aidx = self.perm[pidx];
        let elem = args[aidx].clone();
        // nameend: scan from cpos until '=' or end
        let mut nameend = cpos;
        while nameend < elem.len() && elem[nameend] != b'=' {
            nameend += 1;
        }
        let name = &elem[cpos..nameend];
        let namelen = name.len();
        let rest = &elem[cpos..]; // nextchar to NUL for messages

        // exact match
        let mut pfound: Option<&LongOpt> = None;
        for p in self.longopts {
            if p.name.len() == namelen && p.name[..namelen] == *name {
                pfound = Some(p);
                break;
            }
        }

        if pfound.is_none() {
            // abbreviations: first nonexact match + differing later ones
            let mut ambig_set = 0u8;
            let mut any_diff = false;
            let mut f: Option<&LongOpt> = None;
            for (idx, p) in self.longopts.iter().enumerate() {
                if p.name.len() >= namelen && p.name[..namelen] == *name {
                    match f {
                        None => {
                            f = Some(p);
                            ambig_set |= 1 << idx;
                        }
                        Some(first) if p.has_arg != first.has_arg || p.val != first.val => {
                            ambig_set |= 1 << idx;
                            any_diff = true;
                        }
                        _ => {}
                    }
                }
            }
            if any_diff {
                let mut msg = argv0.to_vec();
                msg.extend_from_slice(b": option '--");
                msg.extend_from_slice(rest);
                msg.extend_from_slice(b"' is ambiguous; possibilities:");
                for (idx, p) in self.longopts.iter().enumerate() {
                    if ambig_set & (1 << idx) != 0 {
                        msg.extend_from_slice(b" '--");
                        msg.extend_from_slice(p.name);
                        msg.push(b'\'');
                    }
                }
                msg.push(b'\n');
                stderr_write(&msg);
                self.optind += 1;
                return Err(());
            }
            pfound = f;
        }

        let p = match pfound {
            Some(p) => p,
            None => {
                let mut msg = argv0.to_vec();
                msg.extend_from_slice(b": unrecognized option '--");
                msg.extend_from_slice(rest);
                msg.push(b'\'');
                msg.push(b'\n');
                stderr_write(&msg);
                self.optind += 1;
                return Err(());
            }
        };

        // matched: consume element
        self.optind += 1;

        let optarg: Option<Vec<u8>>;
        if nameend < elem.len() {
            // '=' present
            if p.has_arg == 1 {
                optarg = Some(elem[nameend + 1..].to_vec());
            } else {
                let mut m = argv0.to_vec();
                m.extend_from_slice(b": option '--");
                m.extend_from_slice(p.name);
                m.extend_from_slice(b"' doesn't allow an argument\n");
                stderr_write(&m);
                return Err(());
            }
        } else if p.has_arg == 1 {
            if self.optind < self.argc {
                let naidx = self.perm[self.optind - 1];
                optarg = Some(args[naidx].clone());
                self.optind += 1;
            } else {
                let mut m = argv0.to_vec();
                m.extend_from_slice(b": option '--");
                m.extend_from_slice(p.name);
                m.extend_from_slice(b"' requires an argument\n");
                stderr_write(&m);
                return Err(());
            }
        } else {
            optarg = None;
        }

        Ok(GStep::Opt(GOut { c: p.val, optarg }))
    }

    /// One _getopt_internal_r step for short options.
    /// nextchar must be set (by advance).
    fn next_short(&mut self, args: &[Vec<u8>], argv0: &[u8]) -> Result<GStep, ()> {
        let (pidx, mut cpos) = self.nextchar.take().unwrap();
        let aidx = self.perm[pidx];
        let elem = args[aidx].clone();
        let c = elem[cpos];
        cpos += 1;
        self.nextchar = if cpos < elem.len() {
            Some((pidx, cpos))
        } else {
            None
        };
        // "Increment optind when we start to process its last character."
        if cpos >= elem.len() {
            self.optind += 1;
        }

        let cls = self.optclass(c);
        if cls == 0 {
            let mut msg = argv0.to_vec();
            msg.extend_from_slice(b": invalid option -- '");
            msg.push(c);
            msg.push(b'\'');
            msg.push(b'\n');
            stderr_write(&msg);
            return Err(());
        }

        match cls {
            1 => {
                // optional arg (::)
                let optarg = if cpos < elem.len() {
                    // rest of element is the arg; element consumed
                    self.optind += 1;
                    self.nextchar = None;
                    Some(elem[cpos..].to_vec())
                } else {
                    None
                };
                Ok(GStep::Opt(GOut {
                    c: c as i32,
                    optarg,
                }))
            }
            2 => Ok(GStep::Opt(GOut {
                c: c as i32,
                optarg: None,
            })),
            _ => {
                // required arg (:)
                let optarg = if cpos < elem.len() {
                    self.optind += 1;
                    self.nextchar = None;
                    elem[cpos..].to_vec()
                } else if self.optind < self.argc {
                    let naidx = self.perm[self.optind - 1];
                    let v = args[naidx].clone();
                    self.optind += 1;
                    v
                } else {
                    let mut msg = argv0.to_vec();
                    msg.extend_from_slice(b": option requires an argument -- '");
                    msg.push(c);
                    msg.push(b'\'');
                    msg.push(b'\n');
                    stderr_write(&msg);
                    return Err(());
                };
                Ok(GStep::Opt(GOut {
                    c: c as i32,
                    optarg: Some(optarg),
                }))
            }
        }
    }

    /// Remaining operands: argv[optind..argc] in permuted order
    /// (optind was reset to first_nonopt by the Done path when
    /// permutation moved non-options to the front).
    fn operands<'a>(&self, args: &'a [Vec<u8>]) -> Vec<&'a [u8]> {
        (self.optind..self.argc)
            .map(|i| self.elem(args, i))
            .collect()
    }

    /// One full getopt step.
    fn step(&mut self, args: &[Vec<u8>], argv0: &[u8]) -> Result<GStep, ()> {
        if self.nextchar.is_none() {
            if let Some(s) = self.advance(args, argv0)? {
                return Ok(s);
            }
            // nextchar now set → fall through to next_short
        }
        self.next_short(args, argv0)
    }
}
// ==================================================================
// stat.c — QUOTING_STYLE selection, print_it format engine,
// do_stat/do_statfs, and stat_run (faithful GNU coreutils 9.4 port)
// ==================================================================

/// quoting_style_args/vals from quotearg.c, in declaration order.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum QSel {
    Literal,
    Shell,
    ShellAlways,
    ShellEscape,
    ShellEscapeAlways,
    C,
    CMaybe,
    Escape,
    Locale,
    Clocale,
}

const QS_ARGS: &[(&[u8], QSel)] = &[
    (b"literal", QSel::Literal),
    (b"shell", QSel::Shell),
    (b"shell-always", QSel::ShellAlways),
    (b"shell-escape", QSel::ShellEscape),
    (b"shell-escape-always", QSel::ShellEscapeAlways),
    (b"c", QSel::C),
    (b"c-maybe", QSel::CMaybe),
    (b"escape", QSel::Escape),
    (b"locale", QSel::Locale),
    (b"clocale", QSel::Clocale),
];

/// argmatch() over quoting_style_args: exact match, else unique
/// prefix; ambiguous or absent -> None.
fn quoting_style_argmatch(s: &[u8]) -> Option<QSel> {
    for (n, sel) in QS_ARGS {
        if *n == s {
            return Some(*sel);
        }
    }
    let mut found: Option<QSel> = None;
    let mut ambig = false;
    for (n, sel) in QS_ARGS {
        if n.len() >= s.len() && n.starts_with(s) {
            match found {
                None => found = Some(*sel),
                Some(f) if f != *sel => ambig = true,
                _ => {}
            }
        }
    }
    if ambig {
        None
    } else {
        found
    }
}

/// stat.c getenv_quoting_style(): QUOTING_STYLE env -> quoting style;
/// invalid value warns (locale-quoted) and falls back to
/// shell_escape_always; unset also yields shell_escape_always.
fn getenv_quoting_style(prog: &[u8]) -> QSel {
    let q = std::env::var_os("QUOTING_STYLE");
    match q {
        None => QSel::ShellEscapeAlways,
        Some(v) => {
            let b = os_bytes(&v);
            match quoting_style_argmatch(&b) {
                Some(sel) => sel,
                None => {
                    let mut m = prog.to_vec();
                    m.extend_from_slice(
                        b": ignoring invalid value of environment variable QUOTING_STYLE: ",
                    );
                    m.extend_from_slice(&quote_locale(&b));
                    m.push(b'\n');
                    stderr_write(&m);
                    QSel::ShellEscapeAlways
                }
            }
        }
    }
}

/// quotearg_style(get_quoting_style(nullptr), arg) for %N.
pub fn quote_sel(arg: &[u8], sel: QSel) -> Vec<u8> {
    if sel == QSel::Literal {
        return arg.to_vec();
    }
    // Resolve style -> (elide_outer_quotes, resolved QStyle), per the
    // quotearg_buffer_restyled dispatch switch.
    let (mut elide, style) = match sel {
        QSel::Shell => (true, QStyle::ShellAlways),
        QSel::ShellAlways => (false, QStyle::ShellAlways),
        QSel::ShellEscape => (true, QStyle::ShellAlways),
        QSel::ShellEscapeAlways => (false, QStyle::ShellAlways),
        QSel::C => (false, QStyle::CQuote),
        QSel::CMaybe => (true, QStyle::CQuote),
        QSel::Escape => (false, QStyle::Escape),
        QSel::Locale => (false, QStyle::Locale),
        QSel::Clocale => (false, QStyle::Clocale),
        QSel::Literal => unreachable!(),
    };
    // force_outer_quoting_style re-runs with elide cleared; for
    // shell_always+backslash_escapes it upgrades to
    // shell_escape_always — a distinction the pass engine does not
    // observe (backslash_escapes only gates checks already keyed on
    // the resolved style), so a plain elide=false retry is faithful.
    loop {
        match quotearg_pass(arg, elide, style, false, false) {
            Ok(r) => {
                if style == QStyle::ShellAlways && !elide && r.encountered_sq {
                    if r.all_compat {
                        return quotearg_pass(arg, false, QStyle::CQuote, false, false)
                            .map(|x| x.out)
                            .unwrap_or_default();
                    }
                    return quotearg_pass(arg, false, QStyle::ShellAlways, false, r.pending_end)
                        .map(|x| x.out)
                        .unwrap_or_default();
                }
                return r.out;
            }
            Err(()) => {
                elide = false;
            }
        }
    }
}

/// OsStr -> raw bytes (unix).
fn os_bytes(s: &std::ffi::OsStr) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    s.as_bytes().to_vec()
}

// ------------------------------------------------------------------
// mini-printf: make_format + out_* helpers from stat.c
// ------------------------------------------------------------------

const PRINTF_FLAGS: &[u8] = b"'-+ #0I";

/// format_code_offset(): offset of the directive char after '%'.
fn format_code_offset(fmt: &[u8], i: usize) -> usize {
    let mut p = i + 1;
    while p < fmt.len() && PRINTF_FLAGS.contains(&fmt[p]) {
        p += 1;
    }
    while p < fmt.len() && fmt[p].is_ascii_digit() {
        p += 1;
    }
    if p < fmt.len() && fmt[p] == b'.' {
        p += 1;
        while p < fmt.len() && fmt[p].is_ascii_digit() {
            p += 1;
        }
    }
    p - i
}

#[derive(Default, Clone)]
struct FSpec {
    minus: bool,
    plus: bool,
    space: bool,
    hash: bool,
    zero: bool,
    apos: bool,
    width: i64,
    prec: Option<i64>,
}

/// make_format(): keep only allowed flag chars, then the verbatim
/// width/precision tail; parse the result into FSpec.
fn parse_spec(prefix: &[u8], allowed: &[u8]) -> FSpec {
    let mut s = FSpec::default();
    let mut i = 0;
    while i < prefix.len() && PRINTF_FLAGS.contains(&prefix[i]) {
        let f = prefix[i];
        if allowed.contains(&f) {
            match f {
                b'-' => s.minus = true,
                b'+' => s.plus = true,
                b' ' => s.space = true,
                b'#' => s.hash = true,
                b'0' => s.zero = true,
                b'\'' => s.apos = true,
                _ => {}
            }
        }
        i += 1;
    }
    let mut w: i64 = 0;
    while i < prefix.len() && prefix[i].is_ascii_digit() {
        w = w
            .saturating_mul(10)
            .saturating_add((prefix[i] - b'0') as i64);
        i += 1;
    }
    s.width = w;
    if i < prefix.len() && prefix[i] == b'.' {
        i += 1;
        let mut pr: i64 = 0;
        while i < prefix.len() && prefix[i].is_ascii_digit() {
            pr = pr
                .saturating_mul(10)
                .saturating_add((prefix[i] - b'0') as i64);
            i += 1;
        }
        s.prec = Some(pr);
    }
    s
}

/// localeconv() thousands_sep + grouping, cached.
fn thousands() -> (&'static [u8], Vec<i64>) {
    use std::sync::OnceLock;
    static T: OnceLock<(Vec<u8>, Vec<i64>)> = OnceLock::new();
    let (sep, grp) = T.get_or_init(|| {
        // SAFETY: localeconv returns a pointer to a static struct.
        unsafe {
            libc::setlocale(libc::LC_ALL, c"".as_ptr());
            let lc = libc::localeconv();
            if lc.is_null() {
                return (Vec::new(), Vec::new());
            }
            let sep = if (*lc).thousands_sep.is_null() {
                Vec::new()
            } else {
                std::ffi::CStr::from_ptr((*lc).thousands_sep)
                    .to_bytes()
                    .to_vec()
            };
            let grouping = if (*lc).grouping.is_null() {
                Vec::new()
            } else {
                let p = (*lc).grouping;
                let mut v = Vec::new();
                let mut i = 0;
                loop {
                    let c = *p.add(i);
                    if c == 0 {
                        break;
                    }
                    v.push(c as i8 as i64);
                    i += 1;
                }
                v
            };
            (sep, grouping)
        }
    });
    (sep, grp.clone())
}

/// Insert thousands separators into an ASCII digit string per the
/// locale grouping (POSIX: grouping consumed from the least
/// significant group; CHAR_MAX/-1 repeats the previous size; when the
/// list is exhausted the last size repeats).
fn group_digits(digits: &[u8]) -> Vec<u8> {
    let (sep, grp) = thousands();
    if sep.is_empty() || grp.is_empty() || digits.len() <= 1 {
        return digits.to_vec();
    }
    let mut sizes: Vec<i64> = Vec::new();
    for &g in &grp {
        if g == 0 {
            break;
        } else if g < 0 || g == i64::from(i8::MAX) {
            // CHAR_MAX (or -1 on some libcs): repeat the previous size
            let last = *sizes.last().unwrap_or(&3);
            sizes.push(last);
        } else {
            sizes.push(g);
        }
    }
    if sizes.is_empty() {
        return digits.to_vec();
    }
    let n = digits.len();
    let mut groups: Vec<&[u8]> = Vec::new();
    let mut pos = n;
    let mut si = 0usize;
    let mut cnt = 0i64;
    while pos > 0 {
        if cnt == 0 {
            if si >= sizes.len() {
                si = sizes.len() - 1;
            }
            cnt = sizes[si];
            si += 1;
            if cnt <= 0 {
                cnt = *sizes.last().unwrap();
            }
        }
        let take = (cnt as usize).min(pos);
        pos -= take;
        cnt -= take as i64;
        groups.push(&digits[pos..pos + take]);
    }
    let mut out = Vec::new();
    for (k, g) in groups.iter().rev().enumerate() {
        if k > 0 {
            out.extend_from_slice(sep);
        }
        out.extend_from_slice(g);
    }
    out
}

fn pad_width(body: &[u8], spec: &FSpec, zero_ok: bool) -> Vec<u8> {
    let w = spec.width.max(0) as usize;
    if body.len() >= w {
        return body.to_vec();
    }
    let pad = w - body.len();
    let mut out = Vec::with_capacity(w);
    if spec.minus {
        out.extend_from_slice(body);
        out.resize(w, b' ');
    } else {
        out.resize(pad, b' ');
        out.extend_from_slice(body);
    }
    let _ = zero_ok;
    out
}

/// Core integer formatter for d/u/o/x conversions.
/// `neg`/`mag` describe the value; `base` 8/10/16; `signed_prefix`
/// enables +/space signs (d only). Returns printed bytes.
fn fmt_int(spec: &FSpec, neg: bool, mag: u64, base: u32, signed: bool) -> Vec<u8> {
    let digits_char = match base {
        8 => format!("{:o}", mag),
        16 => format!("{:x}", mag),
        _ => format!("{}", mag),
    };
    // ' flag groups the significant digits only; precision and zero
    // padding prepend ungrouped zeros before the grouped string.
    let mut digits: Vec<u8> = if spec.apos {
        group_digits(digits_char.as_bytes())
    } else {
        digits_char.into_bytes()
    };
    // precision: minimum DIGIT count (commas excluded); precision 0 +
    // value 0 -> ""
    if let Some(p) = spec.prec {
        let p = p.max(0) as usize;
        // hex digits a-f count too (',' never appears: ' is stripped
        // for o/x conversions, so alnum == digit count for all bases)
        let digcount = digits.iter().filter(|c| c.is_ascii_alphanumeric()).count();
        if mag == 0 && p == 0 {
            digits.clear();
        } else if digcount < p {
            let mut nd = vec![b'0'; p - digcount];
            nd.extend_from_slice(&digits);
            digits = nd;
        }
    }
    // '#' prefix
    let mut prefix: Vec<u8> = Vec::new();
    if spec.hash {
        if base == 8 {
            if !digits.starts_with(b"0") {
                prefix.push(b'0');
            }
        } else if base == 16 && mag != 0 {
            prefix.extend_from_slice(b"0x");
        }
    }
    // sign
    let mut sign: Vec<u8> = Vec::new();
    if signed {
        if neg {
            sign.push(b'-');
        } else if spec.plus {
            sign.push(b'+');
        } else if spec.space {
            sign.push(b' ');
        }
    }
    let body_len = sign.len() + prefix.len() + digits.len();
    let w = spec.width.max(0) as usize;
    let zero_pad = spec.zero && !spec.minus && spec.prec.is_none();
    let mut out = Vec::new();
    if !spec.minus && body_len < w {
        let pad = w - body_len;
        if zero_pad {
            out.extend_from_slice(&sign);
            out.extend_from_slice(&prefix);
            out.resize(out.len() + pad, b'0');
            out.extend_from_slice(&digits);
            return out;
        }
        out.resize(pad, b' ');
    }
    out.extend_from_slice(&sign);
    out.extend_from_slice(&prefix);
    if spec.minus && body_len < w {
        // left-justify: pad after digits
        out.extend_from_slice(&digits);
        out.resize(w, b' ');
        return out;
    }
    out.extend_from_slice(&digits);
    out
}

/// out_string(): allowed flags "-", conversion 's'.
fn fmt_string(spec: &FSpec, s: &[u8]) -> Vec<u8> {
    let mut v = s.to_vec();
    if let Some(p) = spec.prec {
        let p = p.max(0) as usize;
        v.truncate(p);
    }
    pad_width(&v, spec, false)
}

/// out_minus_zero(): printf %.0f of -0.25 -> "-0" (with width/flags).
fn fmt_minus_zero(spec: &FSpec) -> Vec<u8> {
    // printf "%.0f" of -0.25 rounds to "-0"; model as int -0 with the
    // same field spec (precision cleared so the '0' digit survives).
    let mut s2 = spec.clone();
    s2.prec = None;
    fmt_int(&s2, true, 0, 10, true)
}

/// decimal_point from localeconv (usually ".").
fn decimal_point() -> &'static [u8] {
    use std::sync::OnceLock;
    static DP: OnceLock<Vec<u8>> = OnceLock::new();
    DP.get_or_init(|| unsafe {
        libc::setlocale(libc::LC_ALL, c"".as_ptr());
        let lc = libc::localeconv();
        if lc.is_null() || (*lc).decimal_point.is_null() {
            return b".".to_vec();
        }
        std::ffi::CStr::from_ptr((*lc).decimal_point)
            .to_bytes()
            .to_vec()
    })
}

/// out_epoch_sec(): seconds since Epoch, optional .precision fraction.
/// `prefix` is the "%<flags><width>[.<prec>]" slice starting at '%';
/// `prefix_len` its length. Returns bytes written.
fn fmt_epoch_sec(prefix: &[u8], ts_sec: i64, ts_nsec: i64) -> Vec<u8> {
    // Faithful port operating on an owned copy of pformat so the
    // in-place width rewrite of out_epoch_sec is preserved.
    let mut pf = prefix.to_vec(); // pf[0] == '%'
    let plen = pf.len();
    let mut sec_prefix_len = plen;
    let mut width: i64 = 0;
    let mut precision: i64 = 0;
    let mut frac_left_adjust = false;

    if let Some(d) = pf[..plen].iter().position(|&c| c == b'.') {
        sec_prefix_len = d;
        let after = &pf[d + 1..plen];
        if after.first().is_some_and(|c| c.is_ascii_digit()) {
            let mut lprec: i64 = 0;
            for &c in after {
                if c.is_ascii_digit() {
                    lprec = lprec.saturating_mul(10).saturating_add((c - b'0') as i64);
                } else {
                    break;
                }
            }
            precision = lprec.min(i64::from(i32::MAX));
        } else {
            precision = 9;
        }

        // width = digits immediately before the '.'
        let before = &pf[..d];
        if precision != 0 && before.len() >= 2 && before[before.len() - 1].is_ascii_digit() {
            let mut p = d;
            while p > 0 && pf[p - 1].is_ascii_digit() {
                p -= 1;
            }
            let mut lwidth: i64 = 0;
            for &c in &pf[p..d] {
                lwidth = lwidth.saturating_mul(10).saturating_add((c - b'0') as i64);
            }
            width = lwidth.min(i64::from(i32::MAX));
            if 1 < width {
                let mut pp = p;
                if pf[pp] == b'0' {
                    pp += 1;
                }
                sec_prefix_len = pp;
                let dplen = decimal_point().len() as i64;
                let w_d = if dplen < width { width - dplen } else { 0 };
                if 1 < w_d {
                    let w = w_d - precision;
                    if 1 < w {
                        // rewrite pf[0..pp): drop '-' flag chars, then
                        // append decimal w when not frac_left_adjust
                        let mut dst: Vec<u8> = Vec::new();
                        for &c in &pf[..pp] {
                            if c == b'-' {
                                frac_left_adjust = true;
                            } else {
                                dst.push(c);
                            }
                        }
                        if !frac_left_adjust {
                            dst.extend_from_slice(w.to_string().as_bytes());
                        }
                        sec_prefix_len = dst.len();
                        let tail = pf[pp..].to_vec();
                        pf = dst;
                        pf.extend_from_slice(&tail);
                    }
                }
            }
        }
    }

    // divisor = 10^(9-precision)
    let mut divisor: i64 = 1;
    for _ in precision..9 {
        divisor *= 10;
    }
    let mut frac_sec = ts_nsec / divisor;
    let mut sec = ts_sec;
    let mut minus_zero = false;
    // TYPE_SIGNED(time_t) is true on Linux
    if sec < 0 && ts_nsec != 0 {
        let frac_mod = 1_000_000_000i64 / divisor;
        frac_sec = frac_mod - frac_sec - i64::from(ts_nsec % divisor != 0);
        sec += i64::from(frac_sec != 0);
        minus_zero = sec == 0;
    }

    let mut out = Vec::new();
    let spec = parse_spec(&pf[1..sec_prefix_len], b"'-+ 0");
    let int_len = if minus_zero {
        let b = fmt_minus_zero(&spec);
        let l = b.len();
        out.extend_from_slice(&b);
        l
    } else {
        let b = fmt_int(&spec, sec < 0, sec.unsigned_abs(), 10, true);
        let l = b.len();
        out.extend_from_slice(&b);
        l
    };

    if precision != 0 {
        let prec = precision.min(9);
        let trailing_prec = precision - prec;
        let ilen = int_len as i64;
        let dplen = decimal_point().len() as i64;
        let trailing_width = if ilen < width && dplen < width - ilen {
            width - ilen - dplen - prec
        } else {
            0
        };
        out.extend_from_slice(decimal_point());
        let fd = format!("{:0width$}", frac_sec, width = prec as usize);
        out.extend_from_slice(fd.as_bytes());
        // printf "%-*.*d", trailing_width, trailing_prec, 0:
        // a negative * width means '-' flag + abs(width); the value is
        // 0 so precision 0 prints "" (spaces still pad to |width|).
        if trailing_width != 0 || trailing_prec != 0 {
            let field = vec![b'0'; trailing_prec.max(0) as usize];
            let w = trailing_width.unsigned_abs() as usize;
            out.extend_from_slice(&field);
            if field.len() < w {
                out.resize(out.len() + (w - field.len()), b' ');
            }
        }
    }
    out
}

// ------------------------------------------------------------------
// print_it + directives
// ------------------------------------------------------------------

struct FmtCtx<'a> {
    prog: &'a [u8],
    filename: &'a [u8],
    st: Option<&'a FileStat>,
    fs: Option<&'a FsStat>,
    follow: bool,
    qsel: QSel,
    fail: bool,
}

/// error(0,...) equivalent mid-format: flush pending stdout first
/// (error() does fflush(stdout)), then write "prog: msg" to stderr.
fn diag(prog: &[u8], out: &mut Vec<u8>, msg: &[u8]) {
    stdout_write(out);
    out.clear();
    let mut m = prog.to_vec();
    m.extend_from_slice(b": ");
    m.extend_from_slice(msg);
    m.push(b'\n');
    stderr_write(&m);
}

/// stat.c make_format(): rewrite the dest buffer in place — keep '%',
/// compact the allowed flag chars, copy the rest verbatim, append
/// suffix. `region` models GNU's dest: [0..prefix_len) holds the
/// memcpy'd prefix; unwritten positions keep their previous bytes.
/// Reads past region.len() yield NUL, which strchr treats as both a
/// flag char and an allowed char (terminator match).
fn make_format(region: &mut Vec<u8>, prefix_len: usize, allowed: &[u8], suffix: &[u8]) {
    let at = |r: &Vec<u8>, i: usize| r.get(i).copied().unwrap_or(0);
    let put = |r: &mut Vec<u8>, i: usize, c: u8| {
        if i >= r.len() {
            r.push(0);
        }
        r[i] = c;
    };
    let mut dst = 1usize;
    let mut src = 1usize;
    while src < prefix_len {
        let c = at(region, src);
        if c != 0 && !PRINTF_FLAGS.contains(&c) {
            break;
        }
        if c == 0 || allowed.contains(&c) {
            put(region, dst, c);
            dst += 1;
        }
        src += 1;
    }
    while src < prefix_len {
        let c = at(region, src);
        put(region, dst, c);
        dst += 1;
        src += 1;
    }
    for &c in suffix {
        put(region, dst, c);
        dst += 1;
    }
    put(region, dst, 0);
}

/// Interpret a dest buffer as a C format string (up to first NUL) for
/// a single %s conversion plus literal tail — the only shape
/// make_format can produce for out_string.
fn interpret_cfmt(region: &[u8], arg: &[u8]) -> Vec<u8> {
    let end = region.iter().position(|&c| c == 0).unwrap_or(region.len());
    let s = &region[..end];
    if s.len() < 2 || s[0] != b'%' {
        return s.to_vec();
    }
    let mut i = 1;
    while i < s.len() && PRINTF_FLAGS.contains(&s[i]) {
        i += 1;
    }
    while i < s.len() && s[i].is_ascii_digit() {
        i += 1;
    }
    if i < s.len() && s[i] == b'.' {
        i += 1;
        while i < s.len() && s[i].is_ascii_digit() {
            i += 1;
        }
    }
    if i >= s.len() {
        return s.to_vec();
    }
    let conv = s[i];
    let spec = parse_spec(&s[1..i], b"-");
    let mut v = if conv == b's' {
        fmt_string(&spec, arg)
    } else {
        Vec::new()
    };
    v.extend_from_slice(&s[i + 1..]);
    v
}

/// One directive's output. Returns bytes; sets ctx.fail on soft
/// failures. `prefix` = "%<flags><width>[.<prec>]" slice, `modc` =
/// 'H'/'L' or 0, `m` = directive char.
fn file_directive(ctx: &mut FmtCtx, prefix: &[u8], modc: u8, m: u8, out: &mut Vec<u8>) {
    let st = ctx.st.unwrap();
    let path = ctx.filename;
    // out_string -> "-", out_uint -> "'-0", out_uint_o/x -> "-#0",
    // epoch directives bypass the spec (handled in fmt_epoch_sec).
    let allowed: &[u8] = match m {
        b'n' | b'N' | b'A' | b'F' | b'U' | b'G' | b'm' | b'w' | b'x' | b'y' | b'z' | b'C' => b"-",
        b'D' | b'f' | b'a' | b'R' | b't' | b'T' => b"-#0",
        b'W' | b'X' | b'Y' | b'Z' => b"",
        _ => b"'-0",
    };
    let spec = parse_spec(&prefix[1..], allowed);
    macro_rules! os {
        ($s:expr) => {{
            out.extend_from_slice(&fmt_string(&spec, $s));
        }};
    }
    macro_rules! ou {
        ($v:expr) => {{
            out.extend_from_slice(&fmt_int(&spec, false, $v as u64, 10, false));
        }};
    }
    macro_rules! oo {
        ($v:expr) => {{
            out.extend_from_slice(&fmt_int(&spec, false, $v as u64, 8, false));
        }};
    }
    macro_rules! ox {
        ($v:expr) => {{
            out.extend_from_slice(&fmt_int(&spec, false, $v as u64, 16, false));
        }};
    }
    match m {
        b'n' => os!(path),
        b'N' => {
            // GNU reuses one dest buffer for both out_string calls and
            // make_format rewrites it in place, so the linkname call
            // sees the mutated format (stray suffix bytes included).
            let mut region = prefix.to_vec();
            region.resize(prefix.len() + 16, 0);
            let plen = prefix.len();
            let q = quote_sel(path, ctx.qsel);
            make_format(&mut region, plen, b"-", b"s");
            out.extend_from_slice(&interpret_cfmt(&region, &q));
            if st.kind == FileKind::Symlink {
                if let Some(t) = &st.link_target {
                    out.extend_from_slice(b" -> ");
                    make_format(&mut region, plen, b"-", b"s");
                    let qt = quote_sel(t, ctx.qsel);
                    out.extend_from_slice(&interpret_cfmt(&region, &qt));
                } else if st.link_broken {
                    let mut msg = b"cannot read symbolic link ".to_vec();
                    msg.extend_from_slice(&quoteaf(path));
                    msg.extend_from_slice(b": ");
                    msg.extend_from_slice(&errno_str(st.link_errno));
                    diag(ctx.prog, out, &msg);
                    ctx.fail = true;
                }
            }
        }
        b'd' => match modc {
            b'H' => ou!(st.dev_major),
            b'L' => ou!(st.dev_minor),
            _ => ou!(dev_dec_i64(st.dev_major, st.dev_minor) as u64),
        },
        b'D' => ox!(dev_dec_i64(st.dev_major, st.dev_minor) as u64),
        b'i' => ou!(st.ino),
        b'a' => oo!(st.mode & 0o7777),
        b'A' => os!(mode_string(st).as_bytes()),
        b'f' => ox!(st.mode as u64),
        b'F' => os!(st.kind.describe(st.size).as_bytes()),
        b'h' => ou!(st.nlink),
        b'u' => ou!(st.uid),
        b'U' => os!(&user_name(st.uid)),
        b'g' => ou!(st.gid),
        b'G' => os!(&group_name(st.gid)),
        b'm' => {
            // flush partial output before possible diagnostics
            stdout_write(out);
            out.clear();
            out_mount_point(ctx, out, &spec);
        }
        b's' => ou!(st.size),
        b'r' => match modc {
            b'H' => ou!(st.rdev_major),
            b'L' => ou!(st.rdev_minor),
            _ => ou!(dev_dec_i64(st.rdev_major, st.rdev_minor) as u64),
        },
        b'R' => ox!(dev_dec_i64(st.rdev_major, st.rdev_minor) as u64),
        b't' => ox!(st.rdev_major as u64),
        b'T' => ox!(st.rdev_minor as u64),
        b'B' => ou!(512u64),
        b'b' => ou!(st.blocks),
        b'o' => {
            // ST_BLKSIZE: st_blksize if sane else DEV_BSIZE (512).
            let bs = if st.blksize != 0 && st.blksize <= u64::MAX / 8 + 1 {
                st.blksize
            } else {
                512
            };
            ou!(bs)
        }
        b'w' => {
            let s = st.btime.map(fmt_time).unwrap_or_else(|| "-".into());
            os!(s.as_bytes());
        }
        b'W' => {
            let sec = st.btime.map(|b| b.sec).unwrap_or(0);
            let nsec = st.btime.map(|b| b.nsec as i64).unwrap_or(0);
            out.extend_from_slice(&fmt_epoch_sec(prefix, sec, nsec));
        }
        b'x' => {
            let s = fmt_time(st.atime);
            os!(s.as_bytes());
        }
        b'X' => out.extend_from_slice(&fmt_epoch_sec(prefix, st.atime.sec, st.atime.nsec as i64)),
        b'y' => {
            let s = fmt_time(st.mtime);
            os!(s.as_bytes());
        }
        b'Y' => out.extend_from_slice(&fmt_epoch_sec(prefix, st.mtime.sec, st.mtime.nsec as i64)),
        b'z' => {
            let s = fmt_time(st.ctime);
            os!(s.as_bytes());
        }
        b'Z' => out.extend_from_slice(&fmt_epoch_sec(prefix, st.ctime.sec, st.ctime.nsec as i64)),
        b'C' => {
            // getfilecon(3)/lgetfilecon(3) via libselinux is unavailable;
            // on a non-SELinux host it fails with ENOTSUP, matching the
            // reference behaviour observed on this platform.
            let mut msg = b"failed to get security context of ".to_vec();
            msg.extend_from_slice(&quoteaf(path));
            msg.extend_from_slice(b": ");
            msg.extend_from_slice(&errno_str(libc::ENOTSUP));
            diag(ctx.prog, out, &msg);
            os!(b"?");
            ctx.fail = true;
        }
        _ => out.push(b'?'),
    }
}

fn fs_directive(ctx: &mut FmtCtx, prefix: &[u8], m: u8, out: &mut Vec<u8>) {
    let fs = ctx.fs.unwrap();
    let allowed: &[u8] = match m {
        b'n' | b'T' => b"-",
        b'i' | b't' => b"-#0",
        b'l' | b's' | b'S' | b'c' => b"'-0",
        b'b' | b'f' | b'a' | b'd' => b"'-+ 0",
        _ => b"",
    };
    let spec = parse_spec(&prefix[1..], allowed);
    macro_rules! os {
        ($s:expr) => {{
            out.extend_from_slice(&fmt_string(&spec, $s));
        }};
    }
    match m {
        b'n' => os!(ctx.filename),
        b'i' => out.extend_from_slice(&fmt_int(&spec, false, fs.fsid, 16, false)),
        b'l' => out.extend_from_slice(&fmt_int(&spec, false, fs.namelen as u64, 10, false)),
        b't' => out.extend_from_slice(&fmt_int(&spec, false, fs.fs_type, 16, false)),
        b'T' => os!(fs_type_name(fs.fs_type).as_bytes()),
        b'b' => out.extend_from_slice(&fmt_int(
            &spec,
            fs.blocks < 0,
            fs.blocks.unsigned_abs(),
            10,
            true,
        )),
        b'f' => out.extend_from_slice(&fmt_int(
            &spec,
            fs.bfree < 0,
            fs.bfree.unsigned_abs(),
            10,
            true,
        )),
        b'a' => out.extend_from_slice(&fmt_int(
            &spec,
            fs.bavail < 0,
            fs.bavail.unsigned_abs(),
            10,
            true,
        )),
        b's' => out.extend_from_slice(&fmt_int(&spec, false, fs.bsize as u64, 10, false)),
        b'S' => {
            let fr = if fs.frsize != 0 { fs.frsize } else { fs.bsize };
            out.extend_from_slice(&fmt_int(&spec, false, fr as u64, 10, false));
        }
        b'c' => out.extend_from_slice(&fmt_int(&spec, false, fs.files, 10, false)),
        b'd' => out.extend_from_slice(&fmt_int(
            &spec,
            fs.ffree < 0,
            fs.ffree.unsigned_abs(),
            10,
            true,
        )),
        _ => out.push(b'?'),
    }
}

/// Linux `makedev(3)`: pack major/minor into a `dev_t` value.
fn makedev(maj: u32, min: u32) -> u64 {
    (((maj as u64) & 0xfff) << 8)
        | ((min as u64) & 0xff)
        | (((min as u64) & !0xff) << 12)
        | (((maj as u64) & !0xfff) << 32)
}

fn dev_dec_i64(maj: u32, min: u32) -> i64 {
    makedev(maj, min) as i64
}

/// print_it(): expand format directives; returns (stdout, fail).
/// Fatal errors (invalid directive) write stderr and return Err.
#[allow(clippy::too_many_arguments)]
fn print_it(
    prog: &[u8],
    fmt: &[u8],
    filename: &[u8],
    st: Option<&FileStat>,
    fs: Option<&FsStat>,
    is_fs: bool,
    follow: bool,
    interpret_escapes: bool,
    trailing_delim: &[u8],
    qsel: QSel,
) -> Result<(Vec<u8>, bool), ()> {
    let mut ctx = FmtCtx {
        prog,
        filename,
        st,
        fs,
        follow,
        qsel,
        fail: false,
    };
    let mut out: Vec<u8> = Vec::new();
    let mut i = 0usize;
    while i < fmt.len() {
        let b = fmt[i];
        if b == b'%' {
            let len = format_code_offset(fmt, i);
            let fmt_char_pos = i + len;
            let fmt_char = if fmt_char_pos < fmt.len() {
                fmt[fmt_char_pos]
            } else {
                0
            };
            let prefix = &fmt[i..fmt_char_pos.min(fmt.len())];
            match fmt_char {
                0 | b'%' => {
                    if len > 1 {
                        // invalid directive: "PROG: '<code>': invalid directive"
                        // (code = "%<prefix>" + fmt_char when present)
                        let mut code = prefix.to_vec();
                        if fmt_char != 0 {
                            code.push(fmt_char);
                        }
                        let mut m = prog.to_vec();
                        m.extend_from_slice(b": ");
                        m.extend_from_slice(&quote_locale(&code));
                        m.extend_from_slice(b": invalid directive\n");
                        // error(EXIT_FAILURE): error() flushes stdout
                        // first, so pending output precedes the message.
                        stdout_write(&out);
                        stderr_write(&m);
                        return Err(());
                    }
                    out.push(b'%');
                    i = fmt_char_pos + 1;
                }
                b'H' | b'L' => {
                    let modc = fmt_char;
                    let next = if fmt_char_pos + 1 < fmt.len() {
                        fmt[fmt_char_pos + 1]
                    } else {
                        0
                    };
                    if !is_fs && (next == b'd' || next == b'r') {
                        // valid modifier: directive is next char
                        let dpos = fmt_char_pos + 1;
                        let dpre = &fmt[i..dpos]; // includes H/L? no:
                                                  // prefix for the directive excludes the modifier;
                                                  // C passes dest=b[0..len] where len covered up to
                                                  // the modifier; the modifier char itself is at
                                                  // fmt_char_pos and is NOT part of prefix.
                        let _ = dpre;
                        if is_fs {
                            unreachable!()
                        } else {
                            file_directive(&mut ctx, prefix, modc, next, &mut out);
                        }
                        i = dpos + 1;
                    } else {
                        // modifier not applicable: '?' for the H/L char,
                        // following char processed as literal next round
                        out.push(b'?');
                        i = fmt_char_pos + 1;
                    }
                }
                _ => {
                    if is_fs {
                        fs_directive(&mut ctx, prefix, fmt_char, &mut out);
                    } else {
                        file_directive(&mut ctx, prefix, 0, fmt_char, &mut out);
                    }
                    i = fmt_char_pos + 1;
                }
            }
        } else if b == b'\\' {
            if !interpret_escapes {
                out.push(b'\\');
                i += 1;
                continue;
            }
            i += 1;
            if i >= fmt.len() {
                diag(ctx.prog, &mut out, b"warning: backslash at end of format");
                out.push(b'\\');
                break;
            }
            let c = fmt[i];
            if (b'0'..=b'7').contains(&c) {
                let mut val = (c - b'0') as i32;
                let mut cnt = 1;
                while cnt < 3 && i + 1 < fmt.len() && (b'0'..=b'7').contains(&fmt[i + 1]) {
                    i += 1;
                    val = val * 8 + (fmt[i] - b'0') as i32;
                    cnt += 1;
                }
                out.push((val & 0xff) as u8);
                i += 1;
            } else if c == b'x' && i + 1 < fmt.len() && fmt[i + 1].is_ascii_hexdigit() {
                let mut val = hexval(fmt[i + 1]);
                i += 1;
                if i + 1 < fmt.len() && fmt[i + 1].is_ascii_hexdigit() {
                    i += 1;
                    val = val * 16 + hexval(fmt[i]);
                }
                out.push(val as u8);
                i += 1;
            } else {
                match c {
                    b'a' => out.push(0x07),
                    b'b' => out.push(0x08),
                    b'e' => out.push(0x1b),
                    b'f' => out.push(0x0c),
                    b'n' => out.push(b'\n'),
                    b'r' => out.push(b'\r'),
                    b't' => out.push(b'\t'),
                    b'v' => out.push(0x0b),
                    b'"' => out.push(b'"'),
                    b'\\' => out.push(b'\\'),
                    _ => {
                        let mut m = b"warning: unrecognized escape '\\".to_vec();
                        m.push(c);
                        m.push(b'\'');
                        diag(ctx.prog, &mut out, &m);
                        out.push(c);
                    }
                }
                i += 1;
            }
        } else {
            out.push(b);
            i += 1;
        }
    }
    out.extend_from_slice(trailing_delim);
    Ok((out, ctx.fail))
}

fn hexval(c: u8) -> i32 {
    match c {
        b'0'..=b'9' => (c - b'0') as i32,
        b'a'..=b'f' => (c - b'a' + 10) as i32,
        b'A'..=b'F' => (c - b'A' + 10) as i32,
        _ => 0,
    }
}

// ------------------------------------------------------------------
// stat collection (statx / statfs) — extended from the original port
// ------------------------------------------------------------------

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

    /// GNU `%F` / trailing type description (c_file_type).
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
            Self::Unknown => "weird file",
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
    pub link_target: Option<Vec<u8>>,
    /// read_link failed on a symlink (%N error path).
    pub link_broken: bool,
    /// errno from the failed read_link.
    pub link_errno: i32,
}

fn statx_to_filestat(sx: &rustix::fs::Statx, path: &[u8], nofollow: bool) -> FileStat {
    let mode = sx.stx_mode as u32;
    let kind = FileKind::from_mode(mode);
    let (link_target, link_broken, link_errno) = if nofollow && kind == FileKind::Symlink {
        match std::fs::read_link(std::ffi::OsStr::from_bytes(path)) {
            Ok(p) => (Some(os_bytes(p.as_os_str())), false, 0),
            Err(e) => (None, true, e.raw_os_error().unwrap_or(0)),
        }
    } else {
        (None, false, 0)
    };
    let has_btime = sx.stx_mask & rustix::fs::StatxFlags::BTIME.bits() != 0;
    FileStat {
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
        link_broken,
        link_errno,
    }
}

use std::os::unix::ffi::OsStrExt;

/// Stat a path (or fd 0 for "-") via statx.
pub fn stat_path(
    path: &[u8],
    nofollow: bool,
    stdin_fd: bool,
    dont_sync: bool,
    force_sync: bool,
) -> Result<FileStat, i32> {
    use rustix::fs::{statx, AtFlags, StatxFlags};
    let mut flags = AtFlags::empty();
    if stdin_fd {
        flags |= AtFlags::EMPTY_PATH;
    } else if nofollow {
        flags |= AtFlags::SYMLINK_NOFOLLOW;
    }
    if dont_sync {
        flags |= AtFlags::STATX_DONT_SYNC;
    } else if force_sync {
        flags |= AtFlags::STATX_FORCE_SYNC;
    }
    if !force_sync {
        flags |= AtFlags::NO_AUTOMOUNT;
    }
    let mask = StatxFlags::BASIC_STATS | StatxFlags::BTIME;
    let res = if stdin_fd {
        let stdin = std::io::stdin();
        statx(&stdin, "", flags, mask)
    } else {
        statx(rustix::fs::CWD, path, flags, mask)
    };
    match res {
        Ok(sx) => Ok(statx_to_filestat(&sx, path, nofollow)),
        Err(e) => Err(e.raw_os_error()),
    }
}

/// Filesystem status (via `statfs`).
#[derive(Debug, Clone)]
pub struct FsStat {
    pub fs_type: u64,
    pub bsize: i64,
    pub frsize: i64,
    pub blocks: i64,
    pub bfree: i64,
    pub bavail: i64,
    pub files: u64,
    pub ffree: i64,
    pub fsid: u64,
    pub namelen: i64,
}

/// Stat the filesystem containing `path`.
pub fn fs_stat(path: &[u8]) -> Result<FsStat, i32> {
    use rustix::fs::statfs;
    let s = statfs(std::ffi::OsStr::from_bytes(path)).map_err(|e| e.raw_os_error())?;
    // f_fsid: two i32 words; GNU combines little-endian words as
    // fsid = p[1] | (p[0] << 32) with unsigned words.
    let fsid: u64 = {
        let bytes = unsafe {
            std::slice::from_raw_parts(
                &s.f_fsid as *const _ as *const u8,
                std::mem::size_of_val(&s.f_fsid),
            )
        };
        let mut v: u64 = 0;
        let words = bytes.len() / 4;
        for i in 0..words.min(8) {
            let w = u32::from_ne_bytes([
                bytes[i * 4],
                bytes[i * 4 + 1],
                bytes[i * 4 + 2],
                bytes[i * 4 + 3],
            ]);
            v |= (w as u64) << (i * 32);
        }
        // GNU reads words in reverse: p[words-1-i] << (i*32)
        let mut v2: u64 = 0;
        for i in 0..words.min(2) {
            let off = (words - 1 - i) * 4;
            let w =
                u32::from_ne_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]]);
            v2 |= (w as u64) << (i * 32);
        }
        let _ = v;
        v2
    };
    Ok(FsStat {
        fs_type: s.f_type as u64,
        bsize: s.f_bsize,
        frsize: s.f_frsize,
        blocks: s.f_blocks as i64,
        bfree: s.f_bfree as i64,
        bavail: s.f_bavail as i64,
        files: s.f_files,
        ffree: s.f_ffree as i64,
        fsid,
        namelen: s.f_namelen,
    })
}

// Filesystem magic -> GNU `%T` name (human_fstype table + UNKNOWN).
include!("fstab.inc");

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

/// getpwuid(3) name for `uid`, "UNKNOWN" when absent (raw bytes).
pub fn user_name(uid: u32) -> Vec<u8> {
    // SAFETY: getpwuid returns a static passwd struct or null.
    unsafe {
        let pw = libc::getpwuid(uid);
        if pw.is_null() || (*pw).pw_name.is_null() {
            return b"UNKNOWN".to_vec();
        }
        std::ffi::CStr::from_ptr((*pw).pw_name).to_bytes().to_vec()
    }
}

/// getgrgid(3) name for `gid`, "UNKNOWN" when absent (raw bytes).
pub fn group_name(gid: u32) -> Vec<u8> {
    // SAFETY: getgrgid returns a static group struct or null.
    unsafe {
        let gw = libc::getgrgid(gid);
        if gw.is_null() || (*gw).gr_name.is_null() {
            return b"UNKNOWN".to_vec();
        }
        std::ffi::CStr::from_ptr((*gw).gr_name).to_bytes().to_vec()
    }
}

/// Format a timestamp as `YYYY-MM-DD HH:MM:SS.NNNNNNNNN +ZZZZ`
/// (human_time/nstrftime "%Y-%m-%d %H:%M:%S.%N %z" via localtime_r,
/// which honors the TZ environment variable like GNU localtime_rz).
pub fn fmt_time(ts: TimeStamp) -> String {
    // SAFETY: localtime_r writes into the provided struct.
    unsafe {
        let t = ts.sec as libc::time_t;
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&t, &mut tm).is_null() {
            return String::new();
        }
        let year = tm.tm_year + 1900;
        // %z: +HHMM from tm_gmtoff (glibc extension, always present).
        let off = tm.tm_gmtoff;
        let sign = if off < 0 { '-' } else { '+' };
        let a = off.abs();
        let zh = a / 3600;
        let zm = (a % 3600) / 60;
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:09} {}{:02}{:02}",
            year,
            tm.tm_mon + 1,
            tm.tm_mday,
            tm.tm_hour,
            tm.tm_min,
            tm.tm_sec,
            ts.nsec,
            sign,
            zh,
            zm
        )
    }
}

/// Mount table entry parsed from /proc/self/mountinfo (mountlist.c).
struct MountEnt {
    devname: Vec<u8>,
    mountdir: Vec<u8>,
    dummy: bool,
}

/// mountlist.c ME_DUMMY_0 types + "none" (Bind=false for mountinfo).
fn mount_type_is_dummy(fstype: &[u8]) -> bool {
    matches!(
        fstype,
        b"autofs"
            | b"proc"
            | b"subfs"
            | b"debugfs"
            | b"devpts"
            | b"fusectl"
            | b"fuse.portal"
            | b"mqueue"
            | b"rpc_pipefs"
            | b"sysfs"
            | b"devfs"
            | b"kernfs"
            | b"ignore"
            | b"none"
    )
}

/// unescape_tab(): \NNN octal escapes (3 digits, first 0-3).
fn unescape_octal(b: &mut Vec<u8>) {
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\'
            && i + 4 <= b.len() // i+3 < len  <=>  i+4 <= len
            && (b'0'..=b'3').contains(&b[i + 1])
            && (b'0'..=b'7').contains(&b[i + 2])
            && (b'0'..=b'7').contains(&b[i + 3])
        {
            out.push((b[i + 1] - b'0') * 64 + (b[i + 2] - b'0') * 8 + (b[i + 3] - b'0'));
            i += 4;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    *b = out;
}

/// read_file_system_list(false) over /proc/self/mountinfo, cached.
fn mount_table() -> &'static [MountEnt] {
    use std::sync::OnceLock;
    static T: OnceLock<Vec<MountEnt>> = OnceLock::new();
    T.get_or_init(|| {
        let mut ents = Vec::new();
        let data = match std::fs::read("/proc/self/mountinfo") {
            Ok(d) => d,
            Err(e) => {
                // fopen/getline failure path: error(0, errno, ...) once.
                let mut m = b"cannot read table of mounted file systems: ".to_vec();
                m.extend_from_slice(&errno_str(e.raw_os_error().unwrap_or(0)));
                m.push(b'\n');
                stderr_write(&m);
                return ents;
            }
        };
        for line in data.split(|&c| c == b'\n') {
            if line.is_empty() {
                continue;
            }
            // fields are space-separated; escaped spaces stay inside fields
            let fields: Vec<&[u8]> = line.split(|&c| c == b' ').collect();
            // id parent maj:min root target [opts...] - fstype source opts
            if fields.len() < 7 {
                continue;
            }
            let dash = fields.iter().position(|f| *f == b"-");
            let Some(d) = dash else { continue };
            if d + 2 >= fields.len() {
                continue;
            }
            let fstype = fields[d + 1];
            let source = fields[d + 2];
            let mut target = fields[4].to_vec();
            let mut src = source.to_vec();
            unescape_octal(&mut target);
            unescape_octal(&mut src);
            ents.push(MountEnt {
                devname: src,
                mountdir: target,
                dummy: mount_type_is_dummy(fstype),
            });
        }
        ents
    })
}

fn stat_dev_ino(path: &[u8]) -> Option<(u64, u64)> {
    let cs = std::ffi::CString::new(path).ok()?;
    // SAFETY: stat into a zeroed struct.
    unsafe {
        let mut st: libc::stat = std::mem::zeroed();
        if libc::stat(cs.as_ptr(), &mut st) != 0 {
            return None;
        }
        Some((st.st_dev, st.st_ino))
    }
}

/// find_bind_mount(): first mountinfo entry that is a dummy type, has an
/// absolute source, matches `name` as mountdir, and stats to the same
/// inode as `name`.
fn find_bind_mount(name: &[u8]) -> Option<Vec<u8>> {
    let (d0, i0) = stat_dev_ino(name)?;
    for me in mount_table() {
        if me.dummy && me.devname.first() == Some(&b'/') && me.mountdir == name {
            if let Some((d1, i1)) = stat_dev_ino(&me.devname) {
                if d0 == d1 && i0 == i1 {
                    return Some(me.devname.clone());
                }
            }
        }
    }
    None
}

/// canonicalize_file_name(3) equivalent: absolute, symlink-resolved.
fn canonicalize_file_name(path: &[u8]) -> Result<Vec<u8>, i32> {
    let cs = std::ffi::CString::new(path).map_err(|_| libc::ENOENT)?;
    // SAFETY: realpath writes into the provided buffer.
    unsafe {
        let mut buf = vec![0u8; libc::PATH_MAX as usize];
        if libc::realpath(cs.as_ptr(), buf.as_mut_ptr() as *mut libc::c_char).is_null() {
            return Err(errno());
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Ok(buf[..len].to_vec())
    }
}

/// find-mount-point.c: walk parents via chdir("..") until the device
/// changes or the inode repeats; return the cwd (xgetcwd) at that point.
fn find_mount_point(
    prog: &[u8],
    file: &[u8],
    file_dev: u64,
    file_ino: u64,
    file_is_dir: bool,
) -> Option<Vec<u8>> {
    // save_cwd: open "." so we can fchdir back.
    // SAFETY: open/fchdir/chdir/stat/getcwd FFI.
    unsafe {
        let cwd_fd = libc::open(
            c".".as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        );
        if cwd_fd < 0 {
            let mut m = prog.to_vec();
            m.extend_from_slice(b": cannot get current directory: ");
            m.extend_from_slice(&errno_str(errno()));
            m.push(b'\n');
            stderr_write(&m);
            return None;
        }

        let mut last_dev: u64;
        let mut last_ino: u64;

        if file_is_dir {
            last_dev = file_dev;
            last_ino = file_ino;
            let cs = match std::ffi::CString::new(file) {
                Ok(c) => c,
                Err(_) => {
                    libc::fchdir(cwd_fd);
                    libc::close(cwd_fd);
                    return None;
                }
            };
            if libc::chdir(cs.as_ptr()) != 0 {
                let mut m = prog.to_vec();
                m.extend_from_slice(b": cannot change to directory ");
                m.extend_from_slice(&quoteaf(file));
                m.extend_from_slice(b": ");
                m.extend_from_slice(&errno_str(errno()));
                m.push(b'\n');
                stderr_write(&m);
                libc::fchdir(cwd_fd);
                libc::close(cwd_fd);
                return None;
            }
        } else {
            // dir_name(file): everything up to the last '/'
            let dir: Vec<u8> = match file.iter().rposition(|&c| c == b'/') {
                Some(0) => b"/".to_vec(),
                Some(p) => file[..p].to_vec(),
                None => b".".to_vec(),
            };
            let cs = match std::ffi::CString::new(dir.clone()) {
                Ok(c) => c,
                Err(_) => {
                    libc::fchdir(cwd_fd);
                    libc::close(cwd_fd);
                    return None;
                }
            };
            if libc::chdir(cs.as_ptr()) != 0 {
                let mut m = prog.to_vec();
                m.extend_from_slice(b": cannot change to directory ");
                m.extend_from_slice(&quoteaf(&dir));
                m.extend_from_slice(b": ");
                m.extend_from_slice(&errno_str(errno()));
                m.push(b'\n');
                stderr_write(&m);
                libc::fchdir(cwd_fd);
                libc::close(cwd_fd);
                return None;
            }
            let mut st: libc::stat = std::mem::zeroed();
            if libc::stat(c".".as_ptr(), &mut st) != 0 {
                let mut m = prog.to_vec();
                m.extend_from_slice(b": cannot stat current directory (now ");
                m.extend_from_slice(&quoteaf(&dir));
                m.extend_from_slice(b"): ");
                m.extend_from_slice(&errno_str(errno()));
                m.push(b'\n');
                stderr_write(&m);
                libc::fchdir(cwd_fd);
                libc::close(cwd_fd);
                return None;
            }
            last_dev = st.st_dev;
            last_ino = st.st_ino;
        }

        // Walk up until device change or same inode (mount point).
        // On error GNU does `goto done` with mp still nullptr.
        let mut walk_failed = false;
        loop {
            let mut st: libc::stat = std::mem::zeroed();
            if libc::stat(c"..".as_ptr(), &mut st) != 0 {
                let mut m = prog.to_vec();
                m.extend_from_slice(b": cannot stat ");
                m.extend_from_slice(&quoteaf(b".."));
                m.extend_from_slice(b": ");
                m.extend_from_slice(&errno_str(errno()));
                m.push(b'\n');
                stderr_write(&m);
                walk_failed = true;
                break;
            }
            if st.st_dev != last_dev || st.st_ino == last_ino {
                break;
            }
            if libc::chdir(c"..".as_ptr()) != 0 {
                let mut m = prog.to_vec();
                m.extend_from_slice(b": cannot change to directory ");
                m.extend_from_slice(&quoteaf(b".."));
                m.extend_from_slice(b": ");
                m.extend_from_slice(&errno_str(errno()));
                m.push(b'\n');
                stderr_write(&m);
                walk_failed = true;
                break;
            }
            last_dev = st.st_dev;
            last_ino = st.st_ino;
        }

        // xgetcwd(): getcwd into a PATH_MAX buffer.
        let mut buf = vec![0u8; libc::PATH_MAX as usize];
        let mp = if walk_failed
            || libc::getcwd(buf.as_mut_ptr() as *mut libc::c_char, buf.len()).is_null()
        {
            None
        } else {
            let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            Some(buf[..len].to_vec())
        };

        if libc::fchdir(cwd_fd) != 0 {
            let mut m = prog.to_vec();
            m.extend_from_slice(b": failed to return to initial working directory: ");
            m.extend_from_slice(&errno_str(errno()));
            m.push(b'\n');
            stderr_write(&m);
            libc::close(cwd_fd);
            xexit(1);
        }
        libc::close(cwd_fd);
        mp
    }
}

/// out_mount_point(): bind-mount alias or nearest mount point; prints
/// the chosen name and reports whether it failed ("?").
fn out_mount_point(ctx: &mut FmtCtx, out: &mut Vec<u8>, spec: &FSpec) {
    let st = ctx.st.unwrap();
    let filename = ctx.filename;
    let prog = ctx.prog;
    let file_dev = dev_dec_i64(st.dev_major, st.dev_minor) as u64;
    let mut bp: Option<Vec<u8>> = None;
    let mut mp: Option<Vec<u8>> = None;
    let mut fail = true;

    if ctx.follow || st.kind != FileKind::Symlink {
        match canonicalize_file_name(filename) {
            Err(en) => {
                let mut m = prog.to_vec();
                m.extend_from_slice(b": failed to canonicalize ");
                m.extend_from_slice(&quoteaf(filename));
                m.extend_from_slice(b": ");
                m.extend_from_slice(&errno_str(en));
                m.push(b'\n');
                stderr_write(&m);
                // goto print_mount_point: skip the mount walk entirely.
                out.extend_from_slice(&fmt_string(spec, b"?"));
                ctx.fail = true;
                return;
            }
            Ok(resolved) => {
                bp = find_bind_mount(&resolved);
                if bp.is_some() {
                    fail = false;
                }
            }
        }
    }

    if bp.is_none() {
        if let Some(m) = find_mount_point(
            prog,
            filename,
            file_dev,
            st.ino,
            st.kind == FileKind::Directory,
        ) {
            // A bind mount may alias this mount point too.
            bp = find_bind_mount(&m);
            mp = Some(m);
            fail = false;
        }
    }

    let chosen = bp.as_deref().or(mp.as_deref()).unwrap_or(b"?");
    out.extend_from_slice(&fmt_string(spec, chosen));
    ctx.fail |= fail;
}

// ------------------------------------------------------------------
// default formats + do_stat/do_statfs + stat_run
// ------------------------------------------------------------------

const FMT_FILE: &[u8] = b"  File: %N\n  Size: %-10s\tBlocks: %-10b IO Block: %-6o %F\nDevice: %Hd,%Ld\tInode: %-10i  Links: %h\nAccess: (%04a/%10.10A)  Uid: (%5u/%8U)   Gid: (%5g/%8G)\nAccess: %x\nModify: %y\nChange: %z\n Birth: %w\n";
const FMT_FILE_DEVICE: &[u8] = b"  File: %N\n  Size: %-10s\tBlocks: %-10b IO Block: %-6o %F\nDevice: %Hd,%Ld\tInode: %-10i  Links: %-5h Device type: %Hr,%Lr\nAccess: (%04a/%10.10A)  Uid: (%5u/%8U)   Gid: (%5g/%8G)\nAccess: %x\nModify: %y\nChange: %z\n Birth: %w\n";
const FMT_FS: &[u8] = b"  File: \"%n\"\n    ID: %-8i Namelen: %-7l Type: %T\nBlock size: %-10s Fundamental block size: %S\nBlocks: Total: %-10b Free: %-10f Available: %a\nInodes: Total: %-10c Free: %d\n";
const FMT_TERSE_FILE: &[u8] = b"%n %s %b %f %u %g %D %i %h %t %T %X %Y %Z %W %o\n";
const FMT_TERSE_FILE_SELINUX: &[u8] = b"%n %s %b %f %u %g %D %i %h %t %T %X %Y %Z %W %o %C\n";
const FMT_TERSE_FS: &[u8] = b"%n %i %l %t %s %S %b %f %a %c %d\n";

const STAT_HELP: &[u8] = include_bytes!("stat_help.txt");
const STAT_VERSION: &[u8] = b"stat (GNU coreutils) 9.4\nCopyright (C) 2023 Free Software Foundation, Inc.\nLicense GPLv3+: GNU GPL version 3 or later <https://gnu.org/licenses/gpl.html>.\nThis is free software: you are free to change and redistribute it.\nThere is NO WARRANTY, to the extent permitted by law.\n\nWritten by Michael Meskes.\n";

fn is_selinux_enabled() -> bool {
    std::path::Path::new("/sys/fs/selinux/enforce").exists()
}

/// do_statfs(): statfs + print_it. Returns ok (true = success).
/// `escapes`/`delim` come from --printf/--format (defaults false/"\n"
/// are passed by callers for the built-in formats).
fn do_statfs(
    prog: &[u8],
    filename: &[u8],
    format: &[u8],
    qsel: QSel,
    escapes: bool,
    delim: &[u8],
) -> Result<bool, ()> {
    if filename == b"-" {
        let mut m = prog.to_vec();
        m.extend_from_slice(b": using ");
        m.extend_from_slice(&quoteaf(filename));
        m.extend_from_slice(b" to denote standard input does not work in file system mode\n");
        stderr_write(&m);
        return Ok(false);
    }
    let fs = match fs_stat(filename) {
        Ok(f) => f,
        Err(en) => {
            let mut m = prog.to_vec();
            m.extend_from_slice(b": cannot read file system information for ");
            m.extend_from_slice(&quoteaf(filename));
            m.extend_from_slice(b": ");
            m.extend_from_slice(&errno_str(en));
            m.push(b'\n');
            stderr_write(&m);
            return Ok(false);
        }
    };
    let (out, fail) = print_it(
        prog,
        format,
        filename,
        None,
        Some(&fs),
        true,
        false,
        escapes,
        delim,
        qsel,
    )?;
    stdout_write(&out);
    Ok(!fail)
}

/// do_stat(): statx + print_it (with format2 device switch).
#[allow(clippy::too_many_arguments)]
fn do_stat(
    prog: &[u8],
    filename: &[u8],
    format: &[u8],
    format2: &[u8],
    follow: bool,
    dont_sync: bool,
    force_sync: bool,
    qsel: QSel,
    escapes: bool,
    delim: &[u8],
) -> Result<bool, ()> {
    let stdin_fd = filename == b"-";
    let st = match stat_path(filename, !follow, stdin_fd, dont_sync, force_sync) {
        Ok(s) => s,
        Err(en) => {
            let mut m = prog.to_vec();
            m.extend_from_slice(b": ");
            if stdin_fd {
                m.extend_from_slice(b"cannot stat standard input: ");
            } else {
                m.extend_from_slice(b"cannot statx ");
                m.extend_from_slice(&quoteaf(filename));
                m.extend_from_slice(b": ");
            }
            m.extend_from_slice(&errno_str(en));
            m.push(b'\n');
            stderr_write(&m);
            return Ok(false);
        }
    };
    let fmt = if st.kind == FileKind::Block || st.kind == FileKind::Char {
        format2
    } else {
        format
    };
    let (out, fail) = print_it(
        prog,
        fmt,
        filename,
        Some(&st),
        None,
        false,
        follow,
        escapes,
        delim,
        qsel,
    )?;
    stdout_write(&out);
    Ok(!fail)
}

// ------------------------------------------------------------------
// getopt long options + argmatch for --cached
// ------------------------------------------------------------------

const PRINTF_OPTION: i32 = 256;

const LONGOPTS: &[LongOpt] = &[
    LongOpt {
        name: b"dereference",
        has_arg: 0,
        val: b'L' as i32,
    },
    LongOpt {
        name: b"file-system",
        has_arg: 0,
        val: b'f' as i32,
    },
    LongOpt {
        name: b"format",
        has_arg: 1,
        val: b'c' as i32,
    },
    LongOpt {
        name: b"printf",
        has_arg: 1,
        val: PRINTF_OPTION,
    },
    LongOpt {
        name: b"terse",
        has_arg: 0,
        val: b't' as i32,
    },
    LongOpt {
        name: b"cached",
        has_arg: 1,
        val: 0,
    },
    LongOpt {
        name: b"help",
        has_arg: 0,
        val: GETOPT_HELP_CHAR,
    },
    LongOpt {
        name: b"version",
        has_arg: 0,
        val: GETOPT_VERSION_CHAR,
    },
];

const CACHED_ARGS: &[&[u8]] = &[b"default", b"never", b"always"];

/// argmatch() for --cached: exact or unique-prefix; on failure prints
/// "invalid/ambiguous argument" + "Valid arguments are:" list.
/// Returns the matched index or None (caller then usage(EXIT_FAILURE)).
fn cached_argmatch(prog: &[u8], arg: &[u8]) -> Option<usize> {
    for (i, a) in CACHED_ARGS.iter().enumerate() {
        if *a == arg {
            return Some(i);
        }
    }
    let mut found: Option<usize> = None;
    let mut ambig = false;
    for (i, a) in CACHED_ARGS.iter().enumerate() {
        if a.len() >= arg.len() && a.starts_with(arg) {
            match found {
                None => found = Some(i),
                Some(_) => ambig = true,
            }
        }
    }
    if !ambig {
        if let Some(i) = found {
            return Some(i);
        }
    }
    let mut m = prog.to_vec();
    m.extend_from_slice(b": ");
    m.extend_from_slice(if ambig {
        b"ambiguous argument "
    } else {
        b"invalid argument "
    });
    m.extend_from_slice(&quote_locale(arg));
    m.extend_from_slice(b" for ");
    m.extend_from_slice(&quote_locale(b"--cached"));
    m.push(b'\n');
    m.extend_from_slice(b"Valid arguments are:\n");
    for a in CACHED_ARGS {
        m.extend_from_slice(b"  - ");
        m.extend_from_slice(&quote_locale(a));
        m.push(b'\n');
    }
    stderr_write(&m);
    None
}

fn usage_fail(prog: &[u8]) -> ! {
    // gnulib emit_try_help(): no program-name prefix on this line.
    let mut m = b"Try '".to_vec();
    m.extend_from_slice(prog);
    m.extend_from_slice(b" --help' for more information.\n");
    stderr_write(&m);
    xexit(1);
}

/// stat_run(): faithful stat.c main().
pub fn stat_run(_prog: &[u8], argv0: &[u8], args: &[Vec<u8>]) -> ! {
    let prog = argv0; // GNU uses argv[0] verbatim for program_name
    let posix = std::env::var_os("POSIXLY_CORRECT").is_some();
    let mut g = GOpt::new(args, posix, LONGOPTS, b"c:fLt");

    let mut fs = false;
    let mut terse = false;
    let mut follow = false;
    let mut dont_sync = false;
    let mut force_sync = false;
    // user format: (bytes, interpret_escapes, trailing_delim)
    let mut user_format: Option<(Vec<u8>, bool, Vec<u8>)> = None;

    loop {
        match g.step(args, prog) {
            Ok(GStep::Done) => break,
            Ok(GStep::Opt(o)) => match o.c {
                c if c == b'L' as i32 => follow = true,
                c if c == b'f' as i32 => fs = true,
                c if c == b't' as i32 => terse = true,
                c if c == b'c' as i32 => {
                    user_format = Some((o.optarg.unwrap_or_default(), false, b"\n".to_vec()));
                }
                c if c == PRINTF_OPTION => {
                    user_format = Some((o.optarg.unwrap_or_default(), true, Vec::new()));
                }
                0 => {
                    let arg = o.optarg.unwrap_or_default();
                    match cached_argmatch(prog, &arg) {
                        Some(0) => {
                            force_sync = false;
                            dont_sync = false;
                        }
                        Some(1) => {
                            force_sync = true;
                            dont_sync = false;
                        }
                        Some(_) => {
                            force_sync = false;
                            dont_sync = true;
                        }
                        None => usage_fail(prog),
                    }
                }
                c if c == GETOPT_HELP_CHAR => {
                    // Usage line carries argv[0] verbatim.
                    let mut h = b"Usage: ".to_vec();
                    h.extend_from_slice(prog);
                    h.extend_from_slice(&STAT_HELP[b"Usage: stat".len()..]);
                    stdout_write(&h);
                    xexit(0);
                }
                c if c == GETOPT_VERSION_CHAR => {
                    stdout_write(STAT_VERSION);
                    xexit(0);
                }
                _ => usage_fail(prog),
            },
            Err(()) => usage_fail(prog),
        }
    }

    let operands: Vec<Vec<u8>> = g.operands(args).into_iter().map(|e| e.to_vec()).collect();
    if operands.is_empty() {
        let mut m = prog.to_vec();
        m.extend_from_slice(b": missing operand\n");
        stderr_write(&m);
        usage_fail(prog);
    }

    // Resolve format + quoting style like stat.c main().
    let (format, format2, escapes, delim): (Vec<u8>, Vec<u8>, bool, Vec<u8>) = match &user_format {
        Some((f, e, d)) => {
            // strstr(format, "%N") -> getenv_quoting_style()
            if contains_subslice(f, b"%N") {
                QSEL.with(|q| *q.borrow_mut() = getenv_quoting_style(prog));
            }
            (f.clone(), f.clone(), *e, d.clone())
        }
        None => {
            if fs {
                let f = if terse { FMT_TERSE_FS } else { FMT_FS };
                (f.to_vec(), f.to_vec(), false, Vec::new())
            } else if terse {
                let f = if is_selinux_enabled() {
                    FMT_TERSE_FILE_SELINUX
                } else {
                    FMT_TERSE_FILE
                };
                (f.to_vec(), f.to_vec(), false, Vec::new())
            } else {
                (
                    FMT_FILE.to_vec(),
                    FMT_FILE_DEVICE.to_vec(),
                    false,
                    Vec::new(),
                )
            }
        }
    };
    let qsel = QSEL.with(|q| *q.borrow());

    let mut ok = true;
    for f in &operands {
        let r = if fs {
            do_statfs(prog, f, &format, qsel, escapes, &delim)
        } else {
            do_stat(
                prog, f, &format, &format2, follow, dont_sync, force_sync, qsel, escapes, &delim,
            )
        };
        match r {
            Ok(v) => ok &= v,
            Err(()) => {
                // fatal invalid directive: error(EXIT_FAILURE)
                xexit(1);
            }
        }
    }
    xexit(if ok { 0 } else { 1 });
}

thread_local! {
    static QSEL: std::cell::RefCell<QSel> =
        const { std::cell::RefCell::new(QSel::Literal) };
}

fn contains_subslice(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}
