# AGENTS.md — SigmaOS-stat

## Build & Test

```sh
cargo build
cargo test
cargo clippy -- -D warnings
cargo fmt --check
```

## Rules

- No unsafe code (`#![forbid(unsafe_code)]`).
- No hardcoded secrets — env vars or secret manager only.
- GPL-3.0-or-later. SigmaOS identity only; no upstream project references.
- Single `main` branch; tests follow AAA pattern.
- Component manifest: `COMPONENT.toml`. Interconnect: `tools-sigmaos.sh`.
- NO DEMO & NO STUB — real working code only.
- Fidelity target: byte-identical observable behaviour vs the reference
  tool where applicable.

## Component notes

- stat(1)-compatible file status reporter
- Faithful port of GNU coreutils stat.c: statx-based stat (mask computed
  from the format via format_to_mask, STATX_* flags), print_it directive
  engine (printf flags/width/precision filtering per-directive via
  make_format allowed-flags tables, H/L modifiers only valid before d/r,
  \x + octal escapes with warnings, invalid-directive fatal errors),
  out_epoch_sec trailing-width printf quirk, quotearg port (all 10
  QUOTING_STYLE values, getenv_quoting_style gated on literal "%N" in the
  format), %N two-phase make_format in-place rewrite (stray suffix bytes),
  %m mount-point via /proc/self/mountinfo bind-mount walk + parent chdir
  walk, human_time/human_access/file_type/human_fstype tables, default +
  terse + fs formats verbatim, getopt_long "c:fLt" glibc-permute port
  (POSIXLY_CORRECT REQUIRE_ORDER, "--" handling, clustered shorts),
  verbatim argv[0], GNU 9.4 help/version text.
- unsafe confined to src/lib.rs (libc FFI: localeconv, getpwuid/getgrgid,
  readlink, statfs-family, mountinfo parsing); main.rs is forbid(unsafe).
- Differential contract: stdout/stderr/exit byte-identical to GNU stat
  9.4 across format fuzz (~3600 cases), option-permutation fuzz, and
  POSIXLY_CORRECT suites; only atime-volatile lines excluded.

## Repository Skill

- Read `.agents/skills/sigmaos-stat-maintenance/SKILL.md` before changing code, tests, manifests, or documentation.
- Also load `~/.agents/skills/sigmaos-universal-component-maintenance/SKILL.md` (universal rules for all SigmaOS repos).
- Also load `~/.agents/skills/sigmaos-engineering-principles-extended/SKILL.md` (domain-specific rules).
- Also load `.agents/skills/sigmaos-debian-mint-parity/SKILL.md`, `.agents/skills/sigmaos-testing-and-verification/SKILL.md`, and `.agents/skills/sigmaos-docs-wiki-and-security/SKILL.md`.
