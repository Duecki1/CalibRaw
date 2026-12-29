use std::path::{Path, PathBuf};
use std::process::Command;

#[path = "build_support/lensfun_version.rs"]
mod lensfun_version;
#[path = "build_support/workspace_metadata.rs"]
mod workspace_metadata;

fn main() {
    let build_metadata = workspace_metadata::WorkspaceMetadata::load_from_manifest_dir()
        .unwrap_or_else(|error| panic!("invalid Cargo workspace build metadata: {error}"));
    build_metadata.emit_cargo_contract();
    configure_source_revision();

    for variable in [
        "PKG_CONFIG_PATH",
        "LIBRAW_NO_PKG_CONFIG",
        "CALIBRAW_LIBRAW_ROOT",
        "CALIBRAW_LENSFUN_ROOT",
        "CALIBRAW_ALLOW_NO_LIBRAW",
        "BINDGEN_EXTRA_CLANG_ARGS",
    ] {
        println!("cargo:rerun-if-env-changed={variable}");
    }
    println!("cargo:rustc-check-cfg=cfg(libraw_available)");
    println!("cargo:rustc-check-cfg=cfg(lensfun_available)");

    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os == "android" {
        configure_android_libraw(build_metadata.android_min_sdk);
        configure_android_lensfun();
    } else if target_os == "ios" {
        configure_ios_libraw();
        configure_ios_lensfun();
    } else {
        // Lensfun first: LibRaw's probe can add a system library folder to the
        // link search path, which would otherwise find a distribution Lensfun
        // before the pinned one.
        configure_desktop_lensfun();
        configure_desktop_libraw();
    }
}

fn allow_no_libraw() -> bool {
    std::env::var("CALIBRAW_ALLOW_NO_LIBRAW")
        .is_ok_and(|value| matches!(value.as_str(), "1" | "true"))
}

fn configure_source_revision() {
    for variable in [
        "CALIBRAW_REQUIRE_COMMITTED_SOURCE",
        "CALIBRAW_SOURCE_REVISION",
    ] {
        println!("cargo:rerun-if-env-changed={variable}");
    }

    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let workspace_root = manifest_dir.join("../..");
    let git_revision = command_output(Command::new("git").current_dir(&workspace_root).args([
        "rev-parse",
        "--verify",
        "HEAD",
    ]));
    watch_git_revision(&workspace_root);

    let configured_revision = std::env::var("CALIBRAW_SOURCE_REVISION").ok();
    let require_committed =
        std::env::var("CALIBRAW_REQUIRE_COMMITTED_SOURCE").as_deref() == Ok("1");

    if require_committed {
        // Reproducible release builds verify a clean working tree via
        // `git status`, so they must rerun when workspace sources change.
        for path in ["../../Cargo.lock", "../../crates"] {
            println!("cargo:rerun-if-changed={path}");
        }
        let revision = git_revision.as_deref().unwrap_or_else(|| {
            panic!("reproducible builds must run from a Git checkout with a committed revision")
        });
        let status = command_output(Command::new("git").current_dir(&workspace_root).args([
            "status",
            "--porcelain=v1",
            "--untracked-files=all",
        ]))
        .unwrap_or_else(|| panic!("could not inspect the Git source tree"));
        if !status.is_empty() {
            panic!("reproducible builds require a clean source tree:\n{status}");
        }
        if let Some(configured) = configured_revision.as_deref() {
            assert_eq!(
                configured, revision,
                "CALIBRAW_SOURCE_REVISION does not match the checked-out commit"
            );
        }
    }

    let revision = configured_revision
        .or(git_revision)
        .unwrap_or_else(|| "unknown".to_owned());
    println!("cargo:rustc-env=CALIBRAW_SOURCE_REVISION={revision}");
}

fn watch_git_revision(manifest_dir: &Path) {
    for git_path in ["HEAD", "packed-refs"] {
        if let Some(path) = command_output(Command::new("git").current_dir(manifest_dir).args([
            "rev-parse",
            "--git-path",
            git_path,
        ])) {
            println!(
                "cargo:rerun-if-changed={}",
                manifest_dir.join(path).display()
            );
        }
    }

    if let Some(reference) = command_output(Command::new("git").current_dir(manifest_dir).args([
        "symbolic-ref",
        "-q",
        "HEAD",
    ])) {
        if let Some(path) = command_output(Command::new("git").current_dir(manifest_dir).args([
            "rev-parse",
            "--git-path",
            &reference,
        ])) {
            println!(
                "cargo:rerun-if-changed={}",
                manifest_dir.join(path).display()
            );
        }
    }
}

fn command_output(command: &mut Command) -> Option<String> {
    let output = command.output().ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn configure_ios_libraw() {
    if let Some(root) = std::env::var_os("CALIBRAW_LIBRAW_ROOT").map(PathBuf::from) {
        let header = root.join("include/libraw/libraw.h");
        let library = root.join("lib/libraw_r.a");
        println!("cargo:rerun-if-changed={}", header.display());
        println!("cargo:rerun-if-changed={}", library.display());

        if header.is_file() && library.is_file() {
            println!(
                "cargo:rustc-link-search=native={}",
                root.join("lib").display()
            );
            println!("cargo:rustc-link-lib=static=raw_r");
            println!("cargo:rustc-link-lib=c++");
            println!("cargo:rustc-link-lib=z");
            generate_bindings(&header, &[root.join("include")], None);
            return;
        }
    }

    if allow_no_libraw() {
        println!(
            "cargo:warning=iOS LibRaw is not staged through CALIBRAW_LIBRAW_ROOT; RAW loading is disabled for this non-production check"
        );
        return;
    }

    panic!(
        "iOS LibRaw requires CALIBRAW_LIBRAW_ROOT with include/libraw/libraw.h and lib/libraw_r.a built for the selected simulator or device target. Stage the pinned source using scripts/build_libraw.sh with --enable-static --disable-shared and provide BINDGEN_EXTRA_CLANG_ARGS for the target SDK; set CALIBRAW_ALLOW_NO_LIBRAW=1 only for an intentional non-production check build."
    );
}

fn configure_ios_lensfun() {
    println!("cargo:rerun-if-env-changed=CALIBRAW_REQUIRE_LENSFUN");
    if std::env::var("CALIBRAW_REQUIRE_LENSFUN")
        .is_ok_and(|value| matches!(value.as_str(), "1" | "true"))
    {
        panic!("Lensfun is required for this build, but iOS Lensfun is not available");
    }
    println!(
        "cargo:warning=iOS Lensfun is not available; lens correction is disabled. Host pkg-config is not probed for iOS."
    );
}

fn configure_android_libraw(android_min_sdk: u32) {
    let target = std::env::var("TARGET").expect("Cargo did not set TARGET");
    let abi =
        android_abi(&target).unwrap_or_else(|| panic!("unsupported Android target: {target}"));
    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let root = std::env::var_os("CALIBRAW_LIBRAW_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| manifest_dir.join("../../android/native/libraw").join(abi));
    let header = root.join("include/libraw/libraw.h");
    let library = root.join("lib/libraw.a");
    // Native build flags can change the archive without changing any headers.
    println!("cargo:rerun-if-changed={}", library.display());

    if !header.is_file() || !library.is_file() {
        if allow_no_libraw() {
            println!(
                "cargo:warning=Android LibRaw is absent at {}; RAW loading is disabled for this check",
                root.display()
            );
            return;
        }
        panic!(
            "Android LibRaw is not staged at {}. Run `./gradlew :app:externalNativeBuildDebug -PcalibrawAbis={abi}` first, or use `cargo xtask build-android {abi}`.",
            root.display()
        );
    }

    println!(
        "cargo:rustc-link-search=native={}",
        root.join("lib").display()
    );
    println!("cargo:rustc-link-lib=static=raw");
    println!("cargo:rustc-link-lib=c++_shared");
    println!("cargo:rustc-link-lib=z");
    println!("cargo:rustc-link-lib=m");
    println!("cargo:rustc-link-lib=log");
    println!("cargo:rustc-link-lib=android");

    generate_bindings(&header, &[root.join("include")], Some(android_min_sdk));
}

fn configure_android_lensfun() {
    let target = std::env::var("TARGET").expect("Cargo did not set TARGET");
    let abi =
        android_abi(&target).unwrap_or_else(|| panic!("unsupported Android target: {target}"));
    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let root = std::env::var_os("CALIBRAW_LENSFUN_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| manifest_dir.join("../../android/native/lensfun").join(abi));
    let header = root.join("include/lensfun/lensfun.h");
    let library = root.join("lib/liblensfun.a");

    if !header.is_file() || !library.is_file() {
        panic!(
            "Android Lensfun is not staged at {}. Run `./gradlew :app:externalNativeBuildDebug -PcalibrawAbis={abi}` first, or use `cargo xtask build-android {abi}`.",
            root.display()
        );
    }

    println!(
        "cargo:rustc-link-search=native={}",
        root.join("lib").display()
    );
    for library in [
        "lensfun", "glib-2.0", "pcre2-8", "ffi", "z", "intl", "iconv", "charset",
    ] {
        println!("cargo:rustc-link-lib=static={library}");
    }

    let version = supported_lensfun_header_version(&header).unwrap_or_else(|error| {
        panic!("{error}. Restage it with `cargo xtask build-android-lensfun {abi}`.")
    });
    generate_lensfun_bindings(&header, &[root.join("include")]);
    println!("cargo:rustc-env=CALIBRAW_LENSFUN_BUILD_VERSION={version}");
    println!("cargo:rustc-cfg=lensfun_available");
}

const LENSFUN_BUILD_HINT: &str = "Build the pinned Lensfun with scripts/build_lensfun.sh and add its lib/pkgconfig to PKG_CONFIG_PATH to enable it.";

fn configure_desktop_lensfun() {
    for variable in [
        "CALIBRAW_REQUIRE_LENSFUN",
        "LENSFUN_NO_PKG_CONFIG",
        "PKG_CONFIG_PATH",
    ] {
        println!("cargo:rerun-if-env-changed={variable}");
    }
    println!("cargo:rerun-if-changed=build_support/lensfun_version.rs");

    let require_lensfun = std::env::var("CALIBRAW_REQUIRE_LENSFUN")
        .is_ok_and(|value| matches!(value.as_str(), "1" | "true"));
    let lensfun = match pkg_config::Config::new().probe("lensfun") {
        Ok(lensfun) => lensfun,
        Err(error) => {
            if require_lensfun {
                panic!(
                    "Lensfun is required for this production build, but pkg-config could not find it: {error}"
                );
            }
            println!(
                "cargo:warning=Lensfun was not found through pkg-config; lens correction will be disabled. {LENSFUN_BUILD_HINT}"
            );
            return;
        }
    };

    let version = match lensfun_version::validate_supported_lensfun_version(&lensfun.version) {
        Ok(version) => version,
        Err(error) if require_lensfun => panic!("{error}"),
        Err(error) => {
            println!(
                "cargo:warning={error}; lens correction will be disabled. {LENSFUN_BUILD_HINT}"
            );
            return;
        }
    };
    let header = find_lensfun_header(&lensfun.include_paths).unwrap_or_else(|| {
        panic!(
            "Lensfun {} was found, but lensfun.h was not present in the pkg-config include paths: {:?}",
            lensfun.version, lensfun.include_paths
        )
    });
    let header_version =
        supported_lensfun_header_version(&header).unwrap_or_else(|error| panic!("{error}"));
    if header_version != version {
        panic!(
            "Lensfun pkg-config reports {version}, but {} declares {header_version}; refusing to generate bindings from a mismatched ABI",
            header.display()
        );
    }
    generate_lensfun_bindings(&header, &lensfun.include_paths);
    println!("cargo:rustc-env=CALIBRAW_LENSFUN_BUILD_VERSION={version}");
    println!("cargo:rustc-cfg=lensfun_available");
}

fn supported_lensfun_header_version(
    header: &Path,
) -> Result<lensfun_version::LensfunVersion, String> {
    let source = std::fs::read_to_string(header)
        .map_err(|error| format!("could not read {}: {error}", header.display()))?;
    lensfun_version::parse_lensfun_header_version(&source)
        .and_then(|version| {
            lensfun_version::validate_supported_lensfun_version(&version.to_string())
        })
        .map_err(|error| format!("{}: {error}", header.display()))
}

fn find_lensfun_header(include_paths: &[PathBuf]) -> Option<PathBuf> {
    include_paths
        .iter()
        .flat_map(|path| [path.join("lensfun.h"), path.join("lensfun/lensfun.h")])
        .find(|path| path.is_file())
}

fn generate_lensfun_bindings(header: &Path, include_paths: &[PathBuf]) {
    let bindings = binding_builder(header, include_paths)
        .allowlist_function(
            "lf_(free|mlstr_get|db_create|db_destroy|db_load|db_load_path|db_find_cameras|db_find_cameras_ext|db_find_lenses|db_get_lenses|modifier_create|modifier_destroy|modifier_enable_distortion_correction|modifier_enable_tca_correction|modifier_enable_vignetting_correction|modifier_enable_scaling|modifier_get_auto_scale|modifier_apply_subpixel_geometry_distortion|modifier_apply_color_modification)",
        )
        .allowlist_type(
            "lf(Camera|Lens|Database|Modifier|LensType|PixelFormat|ComponentRole|Error)",
        )
        .allowlist_var("LF_(NO_ERROR|SEARCH_.*|PF_F32|MODIFY_.*|CR_.*|VERSION.*)")
        .prepend_enum_name(false)
        .layout_tests(true)
        .generate()
        .unwrap_or_else(|error| panic!("could not generate Lensfun bindings from {}: {error}", header.display()));
    write_bindings(bindings, "lensfun_bindings.rs", "Lensfun");
}

fn configure_desktop_libraw() {
    let target_is_macos = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos");
    let probe = |name| {
        let mut config = pkg_config::Config::new();
        config.cargo_metadata(!target_is_macos);
        config.probe(name)
    };
    let libraw = probe("libraw").or_else(|_| probe("libraw_r"));

    let Ok(libraw) = libraw else {
        allow_or_fail_without_desktop_libraw(
            "LibRaw was not found through pkg-config. Install libraw/libraw.pc to enable RAW decoding.",
        );
        return;
    };

    if target_is_macos {
        emit_macos_libraw_link_metadata(&libraw);
    }

    let Some(header) = find_libraw_header(&libraw.include_paths) else {
        allow_or_fail_without_desktop_libraw(
            "LibRaw pkg-config metadata was found, but libraw.h was absent from its include paths.",
        );
        return;
    };

    generate_bindings(&header, &libraw.include_paths, None);
}

fn emit_macos_libraw_link_metadata(libraw: &pkg_config::Library) {
    for path in &libraw.link_paths {
        println!("cargo:rustc-link-search=native={}", path.display());
    }
    for path in &libraw.framework_paths {
        println!("cargo:rustc-link-search=framework={}", path.display());
    }
    for library in &libraw.libs {
        let library = if library == "stdc++" { "c++" } else { library };
        println!("cargo:rustc-link-lib={library}");
    }
    for framework in &libraw.frameworks {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
}

fn allow_or_fail_without_desktop_libraw(reason: &str) {
    if allow_no_libraw() {
        println!(
            "cargo:warning={reason} CALIBRAW_ALLOW_NO_LIBRAW explicitly permits this non-production check build to use a disabled RAW loader."
        );
        return;
    }

    panic!(
        "{reason} CalibRaw desktop builds require LibRaw by default; set CALIBRAW_ALLOW_NO_LIBRAW=1 only for an intentional non-production check build."
    );
}

fn find_libraw_header(include_paths: &[PathBuf]) -> Option<PathBuf> {
    include_paths
        .iter()
        .flat_map(|path| [path.join("libraw.h"), path.join("libraw/libraw.h")])
        .find(|path| path.exists())
}

fn generate_bindings(header: &Path, include_paths: &[PathBuf], android_min_sdk: Option<u32>) {
    let mut builder = binding_builder(header, include_paths)
        .allowlist_function("libraw_.*")
        .allowlist_type("libraw_.*|LibRaw_colorspace")
        .allowlist_var("LIBRAW_.*")
        .layout_tests(false);

    if let Some(api) = android_min_sdk {
        builder = builder.clang_arg(format!("-D__ANDROID_MIN_SDK_VERSION__={api}"));
    }

    let bindings = builder.generate().unwrap_or_else(|error| {
        panic!(
            "could not generate LibRaw bindings from {}: {error}",
            header.display()
        )
    });
    write_bindings(bindings, "bindings.rs", "LibRaw");
    println!("cargo:rustc-cfg=libraw_available");
}

fn binding_builder(header: &Path, include_paths: &[PathBuf]) -> bindgen::Builder {
    bindgen::Builder::default()
        .header(header.to_string_lossy())
        .clang_args(
            include_paths
                .iter()
                .map(|path| format!("-I{}", path.to_string_lossy())),
        )
        .parse_callbacks(Box::new(bindgen::CargoCallbacks::new()))
}

fn write_bindings(bindings: bindgen::Bindings, file_name: &str, library_name: &str) {
    let output_dir = std::env::var("OUT_DIR")
        .unwrap_or_else(|error| panic!("Cargo did not set OUT_DIR: {error}"));
    let output = PathBuf::from(output_dir).join(file_name);
    let source = bindings.to_string();
    let mut normalized = String::with_capacity(source.len());
    for line in source.lines() {
        let indentation = &line[..line.len() - line.trim_start().len()];
        let content = line.trim_start();
        normalized.push_str(indentation);
        if let Some(content) = content.strip_prefix("pub ") {
            normalized.push_str("pub(super) ");
            normalized.push_str(content);
        } else {
            normalized.push_str(content);
        }
        normalized.push('\n');
    }
    if std::fs::read_to_string(&output).ok().as_deref() == Some(normalized.as_str()) {
        return;
    }
    std::fs::write(&output, normalized).unwrap_or_else(|error| {
        panic!(
            "could not write {library_name} bindings to {}: {error}",
            output.display()
        )
    });
}

fn android_abi(target: &str) -> Option<&'static str> {
    match target {
        "aarch64-linux-android" => Some("arm64-v8a"),
        _ => None,
    }
}
