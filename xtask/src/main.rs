//! `cargo xtask`: CalibRaw project diagnostics, verification and build helpers.
//!
//! Each command lives in its own module; this file only dispatches. The
//! commands and the checks they enforce are documented in
//! `docs/DEVELOPMENT.md`.

mod android;
mod android_bench;
mod arch;
mod baseline;
mod cfg_ratchet;
mod colorchecker;
mod error;
mod file_types;
mod icons;
mod jni_contract;
mod loc;
mod migrations;
mod process;
mod rust_source;
mod translations;
mod ui_lint;

pub(crate) use error::{Result, XtaskError};

use process::ensure_no_extra_args;
use std::env;
use std::ffi::OsString;
use std::process::ExitCode;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            if !error.message.is_empty() {
                eprintln!("error: {error}");
            }
            ExitCode::from(error.code.clamp(1, 255) as u8)
        }
    }
}

fn run() -> Result<()> {
    let mut args = env::args_os();
    let _program = args.next();
    let Some(command) = args.next() else {
        print_help();
        return Err(XtaskError::usage("missing command"));
    };
    let rest: Vec<OsString> = args.collect();

    match command.to_string_lossy().as_ref() {
        "arch-check" => {
            ensure_no_extra_args(&rest, "arch-check")?;
            arch::run()
        }
        "baseline-run" => baseline::run(rest),
        "cfg-ratchet" => cfg_ratchet::run(rest),
        "file-types" => file_types::run(rest),
        "baseline-compare" => baseline::compare(rest),
        "android-bench" => android_bench::run(rest),
        "android-bench-compare" => android_bench::compare(rest),
        "colorchecker-wb-validate" => colorchecker::run(rest),
        "icons" => {
            ensure_no_extra_args(&rest, "icons")?;
            icons::command_icons()
        }
        "jni-contract" => {
            ensure_no_extra_args(&rest, "jni-contract")?;
            jni_contract::run()
        }
        "loc" => loc::run(rest),
        "migrations" => {
            ensure_no_extra_args(&rest, "migrations")?;
            migrations::run()
        }
        "translations" => {
            ensure_no_extra_args(&rest, "translations")?;
            translations::run()
        }
        "ui-lint" => ui_lint::run(rest),
        "build-android" => android::build_android(rest),
        "build-android-libraw" => android::build_android_libraw(rest),
        "build-android-lensfun" => android::build_android_lensfun(rest),
        "verify-android-16kb" => android::verify_android_16kb(rest),
        "help" | "--help" | "-h" => {
            print_help();
            Ok(())
        }
        other => {
            print_help();
            Err(XtaskError::usage(format!("unknown command: {other}")))
        }
    }
}

pub(crate) fn print_help() {
    println!(
        "CalibRaw project-specific diagnostics and build helpers.\n\n\
         Usage: cargo xtask <command> [options]\n\n\
         Verification:\n\
           arch-check                       check crate dependency boundaries\n\
           cfg-ratchet [--update]           fail when target_os conditions spread\n\
           file-types [--update]            check the file types packages register\n\
           jni-contract                     check Rust JNI exports and calls against Java\n\
           loc [--json PATH] [REPO...]      count production, test and build lines\n\
           migrations                       list migrations of older files; fail when one is due\n\
           translations                     find interface text a language lacks\n\
           ui-lint [--suggest]              find bypasses of shared Moduwu controls\n\
           baseline-run LABEL [--filter F]  capture UI review screenshots into\n\
                                            $CALIBRAW_BASELINE_DIR/<date>-<rev>-LABEL\n\
           baseline-compare BEFORE AFTER    compare two capture runs pixel by pixel\n\
           android-bench LABEL [--scenario PATH] [--package NAME] [--apk PATH | --no-install]\n\
                                            play a gesture scenario on the connected Android\n\
                                            device into $CALIBRAW_BASELINE_DIR/<date>-<rev>-LABEL\n\
           android-bench-compare BEFORE AFTER\n\
                                            set two bench runs' figures side by side\n\
           colorchecker-wb-validate CSV [--json PATH]\n\n\
         Build and packaging:\n\
           icons\n\
           build-android [ABI] [PROFILE] [--features LIST]\n\
           build-android-libraw [ABI]\n\
           build-android-lensfun [ABI]\n\
           verify-android-16kb [APK] [--objdump PATH] [--zipalign PATH]"
    );
}
