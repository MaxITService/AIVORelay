fn main() {
    validate_app_edition();
    build_xiph_opus();

    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    build_apple_intelligence_bridge();

    generate_tray_translations();

    // Linux ships transcribe-cpp as a shared libtranscribe plus loadable ggml
    // backend modules (the `dynamic-backends` posture in Cargo.toml). Bake an
    // $ORIGIN-relative rpath into the binary so it finds them next to it in the
    // package: deb/rpm install into the app-private `/usr/lib/AivoRelay` (the
    // directory Tauri already uses for resources, which keeps the libraries out
    // of the ldconfig-scanned `/usr/lib`), while the AppImage keeps them in
    // `usr/lib` (linuxdeploy's layout), hence both entries.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        println!("cargo:rustc-link-arg=-Wl,-rpath,$ORIGIN/../lib/AivoRelay:$ORIGIN/../lib");
    }
    stage_transcribe_runtime_libs();

    reset_windows_runtime_staging_dir();
    stage_transcribe_runtime_dlls();
    stage_vc_runtime_dlls();
    let build_attributes = configure_windows_manifest();

    tauri_build::try_build(build_attributes).expect("failed to run Tauri build script")
}

fn validate_app_edition() {
    println!("cargo:rerun-if-changed=app-edition");
    println!("cargo:rerun-if-changed=tauri.conf.json");
    let edition = std::fs::read_to_string("app-edition").expect("Missing app-edition build input");
    assert!(matches!(edition.trim(), "standard" | "store"), "Invalid app-edition build input");
    if edition.trim() == "store" {
        let config: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string("tauri.conf.json").expect("Missing Tauri config"),
        ).expect("Invalid Tauri config");
        assert_eq!(config["bundle"]["createUpdaterArtifacts"], false,
            "Store edition must disable updater artifacts");
        assert!(config["plugins"]["updater"]["endpoints"].as_array().is_some_and(|values| values.is_empty()),
            "Store edition must have no updater endpoints");
    }
}

/// Verify, unpack, and statically build the exact official Xiph libopus release.
///
/// The archive is intentionally vendored so normal and release builds never
/// download executable code or depend on a system-installed Opus library.
fn build_xiph_opus() {
    use sha2::{Digest, Sha256};
    use std::fs;
    use std::path::PathBuf;

    const ARCHIVE_SHA256: &str = "65c1d2f78b9f2fb20082c38cbe47c951ad5839345876e46941612ee87f9a7ce1";

    let manifest_dir =
        PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR not set"));
    let archive_path = manifest_dir.join("vendor/xiph/opus-1.5.2.tar.gz");
    println!("cargo:rerun-if-changed={}", archive_path.display());

    let archive_bytes = fs::read(&archive_path)
        .unwrap_or_else(|error| panic!("read {}: {error}", archive_path.display()));
    let actual_sha256 = format!("{:x}", Sha256::digest(&archive_bytes));
    assert_eq!(
        actual_sha256,
        ARCHIVE_SHA256,
        "{} does not match the official Xiph libopus 1.5.2 SHA-256",
        archive_path.display()
    );

    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR not set"));
    let source_parent = out_dir.join("xiph-opus-source");
    let stamp_path = source_parent.join(".archive-sha256");
    let stamp_matches = fs::read_to_string(&stamp_path)
        .map(|stamp| stamp == ARCHIVE_SHA256)
        .unwrap_or(false);

    if !stamp_matches {
        if source_parent.exists() {
            fs::remove_dir_all(&source_parent)
                .unwrap_or_else(|error| panic!("remove {}: {error}", source_parent.display()));
        }
        fs::create_dir_all(&source_parent)
            .unwrap_or_else(|error| panic!("create {}: {error}", source_parent.display()));

        let decoder = flate2::read::GzDecoder::new(archive_bytes.as_slice());
        let mut archive = tar::Archive::new(decoder);
        archive
            .unpack(&source_parent)
            .unwrap_or_else(|error| panic!("extract {}: {error}", archive_path.display()));
        fs::write(&stamp_path, ARCHIVE_SHA256)
            .unwrap_or_else(|error| panic!("write {}: {error}", stamp_path.display()));
    }

    let source_dir = source_parent.join("opus-1.5.2");
    if !source_dir.join("CMakeLists.txt").is_file() {
        panic!(
            "{} is missing after extracting the verified libopus archive",
            source_dir.display()
        );
    }

    let mut config = cmake::Config::new(&source_dir);
    config
        // Rust's MSVC targets use the release CRT in every Cargo profile.
        // Building this codec as CMake Debug would pull in MSVCRTD and fail to
        // link test/dev executables; optimized codec code is preferable there too.
        .profile("Release")
        .define("BUILD_SHARED_LIBS", "OFF")
        .define("BUILD_TESTING", "OFF")
        .define("CMAKE_INSTALL_LIBDIR", "lib")
        .define("OPUS_BUILD_PROGRAMS", "OFF")
        .define("OPUS_BUILD_SHARED_LIBRARY", "OFF")
        .define("OPUS_BUILD_TESTING", "OFF")
        .define("OPUS_INSTALL_CMAKE_CONFIG_MODULE", "OFF")
        .define("OPUS_INSTALL_PKG_CONFIG_MODULE", "OFF");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        config.define("OPUS_STATIC_RUNTIME", "OFF");
        if std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("aarch64") {
            // Windows ARM64 builds with clang-cl, which defines _MSC_VER without
            // MSVC's __emit (breaking celt/arm/armcpu.c). Disabling only runtime
            // detection while aarch64 presumes NEON leaves celt_inner_prod_neon
            // undeclared in opus 1.5.2 CMake, so build plain C on Windows ARM64.
            config.define("OPUS_DISABLE_INTRINSICS", "ON");
        }
    }

    let install_dir = config.build();
    println!(
        "cargo:rustc-link-search=native={}",
        install_dir.join("lib").display()
    );
    println!("cargo:rustc-link-lib=static=opus");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        println!("cargo:rustc-link-lib=m");
    }
}

/// Embed one Common Controls v6 manifest in every Windows executable target.
///
/// Tauri normally compiles this manifest into the GUI binary's resource file,
/// which leaves Rust unit-test harnesses without it. The linker-level manifest
/// follows Tauri's own test workaround: it covers both targets while disabling
/// Tauri's duplicate manifest resource.
fn configure_windows_manifest() -> tauri_build::Attributes {
    let mut attributes = tauri_build::Attributes::new();
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return attributes;
    }

    let manifest = std::path::PathBuf::from(
        std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR not set"),
    )
    .join("windows-app-manifest.xml");
    println!("cargo:rerun-if-changed={}", manifest.display());
    println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg=/MANIFESTINPUT:{}", manifest.display());
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        // Match the 8 MiB main-thread stack reserve used on Linux and macOS.
        // Windows defaults to 1 MiB, which unoptimized debug builds can exhaust
        // across Tauri's invoke handler and AppSettings deserialization.
        println!("cargo:rustc-link-arg=/STACK:8388608");
    }
    attributes =
        attributes.windows_attributes(tauri_build::WindowsAttributes::new_without_app_manifest());
    attributes
}

/// Start every Windows build with an architecture-clean app-local DLL directory.
/// This prevents an ARM64 build from packaging stale x64 backend modules, or vice versa.
fn reset_windows_runtime_staging_dir() {
    use std::path::PathBuf;

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let dest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("transcribe-libs");
    let _ = std::fs::remove_dir_all(&dest);
    std::fs::create_dir_all(&dest).expect("create transcribe-libs staging dir");
}

/// Stage transcribe.cpp's shared runtime and loadable ggml backend modules.
/// Static builds (including Windows ARM64) expose no runtime directory and no-op.
fn stage_transcribe_runtime_dlls() {
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::PathBuf;

    println!("cargo:rerun-if-env-changed=DEP_TRANSCRIBE_CPP_RUNTIME_DIR");
    println!("cargo:rerun-if-env-changed=DEP_TRANSCRIBE_CPP_MODULE_DIR");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let Some(runtime_dir) = std::env::var_os("DEP_TRANSCRIBE_CPP_RUNTIME_DIR") else {
        return;
    };

    let mut dirs = BTreeSet::new();
    dirs.insert(PathBuf::from(runtime_dir));
    if let Some(module_dir) = std::env::var_os("DEP_TRANSCRIBE_CPP_MODULE_DIR") {
        dirs.insert(PathBuf::from(module_dir));
    }

    let mut dlls = BTreeMap::<String, PathBuf>::new();
    for dir in &dirs {
        println!("cargo:rerun-if-changed={}", dir.display());
        for entry in std::fs::read_dir(dir)
            .unwrap_or_else(|e| panic!("read {}: {e}", dir.display()))
            .flatten()
        {
            let src = entry.path();
            let name = src
                .file_name()
                .and_then(|value| value.to_str())
                .unwrap_or("");
            if name.to_ascii_lowercase().ends_with(".dll") {
                dlls.insert(name.to_string(), src);
            }
        }
    }

    if dlls.is_empty() {
        panic!(
            "no transcribe.cpp runtime DLLs found under {dirs:?}; a dynamic-backends build must ship them"
        );
    }

    let dest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("transcribe-libs");
    for (name, src) in &dlls {
        std::fs::copy(src, dest.join(name))
            .unwrap_or_else(|e| panic!("copy {}: {e}", src.display()));
    }

    if std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("x86_64") {
        let names: Vec<String> = dlls.keys().map(|name| name.to_ascii_lowercase()).collect();
        if !names.iter().any(|name| name.contains("transcribe")) {
            panic!("transcribe.cpp staging is missing its core runtime DLL");
        }
        if !names.iter().any(|name| name.contains("ggml")) {
            panic!("transcribe.cpp staging is missing its dynamic ggml backend modules");
        }
    }

    println!(
        "cargo:warning=Staged {} transcribe.cpp runtime DLL(s)",
        dlls.len()
    );
}

/// Stage MSVC runtime DLLs into `transcribe-libs/` for app-local Windows deployment.
///
/// `HANDY_VC_REDIST_DIRS` is set by CI from the same Visual Studio install that
/// compiled the app. Local builds no-op unless the variable is present.
fn stage_vc_runtime_dlls() {
    use std::path::PathBuf;

    println!("cargo:rerun-if-env-changed=HANDY_VC_REDIST_DIRS");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let dest =
            PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("transcribe-libs");
        std::fs::create_dir_all(&dest).expect("create transcribe-libs staging dir");
    }

    let Some(redist_dirs) = std::env::var_os("HANDY_VC_REDIST_DIRS") else {
        return;
    };
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let dest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("transcribe-libs");

    let mut copied = Vec::<String>::new();
    for dir in std::env::split_paths(&redist_dirs) {
        for entry in std::fs::read_dir(&dir)
            .unwrap_or_else(|e| panic!("HANDY_VC_REDIST_DIRS: read {}: {e}", dir.display()))
            .flatten()
        {
            let src = entry.path();
            let name = src
                .file_name()
                .and_then(|value| value.to_str())
                .unwrap_or("")
                .to_string();
            let lower = name.to_lowercase();
            let wanted = lower.ends_with(".dll")
                && (lower.starts_with("msvcp140")
                    || lower.starts_with("vcruntime140")
                    || lower.starts_with("vcomp140"));
            if wanted {
                std::fs::copy(&src, dest.join(&name))
                    .unwrap_or_else(|e| panic!("copy {}: {e}", src.display()));
                copied.push(lower);
            }
        }
    }

    for required in ["msvcp140.dll", "vcruntime140.dll"] {
        if !copied.iter().any(|name| name == required) {
            panic!("HANDY_VC_REDIST_DIRS is set but {required} was not found in it");
        }
    }
    if std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("x86_64")
        && !copied.iter().any(|name| name == "vcomp140.dll")
    {
        panic!("HANDY_VC_REDIST_DIRS is set but vcomp140.dll was not found in it");
    }

    println!(
        "cargo:warning=Staged {} VC++ runtime DLL(s) for app-local deployment",
        copied.len()
    );
}

/// Stage transcribe.cpp's shared libraries and loadable ggml backend modules for
/// Linux packaging. Static builds expose no runtime directory and no-op; Windows
/// stages its DLLs separately.
fn stage_transcribe_runtime_libs() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("linux") {
        return;
    }

    use std::collections::BTreeSet;
    use std::path::PathBuf;

    println!("cargo:rerun-if-env-changed=DEP_TRANSCRIBE_CPP_RUNTIME_DIR");
    println!("cargo:rerun-if-env-changed=DEP_TRANSCRIBE_CPP_MODULE_DIR");

    // Present only in a shared posture. A static build has nothing to ship.
    let Some(runtime_dir) = std::env::var_os("DEP_TRANSCRIBE_CPP_RUNTIME_DIR") else {
        return;
    };

    // transcribe-cpp publishes its runtime layout in up to two directories:
    //   RUNTIME_DIR : the shared libs to load (transcribe + core ggml / ggml-base)
    //   MODULE_DIR  : the dlopen'd ggml backend modules (the per-ISA ggml-cpu-*
    //                 and ggml-vulkan), dynamic-backends only. Often — but not
    //                 always — the SAME directory as RUNTIME_DIR (it is on Linux).
    // BOTH must sit next to the executable, or init_backends_default() finds the
    // core libs but zero loadable compute backends and registers no devices.
    let mut dirs = BTreeSet::new();
    dirs.insert(PathBuf::from(runtime_dir));
    if let Some(module_dir) = std::env::var_os("DEP_TRANSCRIBE_CPP_MODULE_DIR") {
        dirs.insert(PathBuf::from(module_dir));
    }

    let dest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("transcribe-libs");
    // Recreate clean so a renamed or dropped ggml module can never linger in the
    // package from a previous build.
    let _ = std::fs::remove_dir_all(&dest);
    std::fs::create_dir_all(&dest).expect("create transcribe-libs staging dir");

    // Collect every candidate library name first (across both dirs) so the
    // pruning below can see each lib's whole symlink family at once.
    let mut libs: std::collections::BTreeMap<String, PathBuf> = Default::default();
    for dir in &dirs {
        println!("cargo:rerun-if-changed={}", dir.display());
        for entry in std::fs::read_dir(dir)
            .unwrap_or_else(|e| panic!("read {}: {e}", dir.display()))
            .flatten()
        {
            let src = entry.path();
            let name = src.file_name().and_then(|s| s.to_str()).unwrap_or("");
            // Match by NAME, not extension: Linux versions its libs
            // (libtranscribe.so.0, .so.0.2.0) and the loader needs the SONAME, so
            // an extension-only filter would miss the versioned names entirely.
            let is_lib = name.ends_with(".dll")
                || name.ends_with(".dylib")
                || name.ends_with(".so")
                || name.contains(".so.");
            if is_lib {
                libs.insert(name.to_string(), src);
            }
        }
    }

    // A Linux install dir carries each lib as a symlink chain (for example,
    // libfoo.so -> libfoo.so.0.2 -> libfoo.so.0.2.0), and tauri's deb/rpm
    // bundlers flatten symlinks into real files. Staging every name would
    // triplicate each lib and draw "not a symbolic link" warnings from ldconfig
    // (issue #1639). Only one name per lib is needed at runtime: the shortest
    // versioned name is the SONAME for linked core libs, while a dlopen'd ggml
    // backend module generally has only its bare unversioned name. Stage that
    // name; `fs::copy` dereferences the symlink so the staged file is real.
    let mut best: std::collections::BTreeMap<&str, (&str, &PathBuf, usize)> = Default::default();
    for (name, src) in &libs {
        let (stem, rank) = match split_versioned_so(name) {
            // Windows/macOS names (.dll/.dylib) are unversioned: keep as-is.
            None => (name.as_str(), 0),
            // Prefer the shortest versioned name (`.so.0`, `.so.0.2`, etc.),
            // then the bare `.so`; a full version is only the fallback when the
            // install tree did not provide its SONAME symlink.
            Some((stem, 0)) => (stem, usize::MAX),
            Some((stem, depth)) => (stem, depth - 1),
        };
        match best.get(stem) {
            Some(&(_, _, existing)) if existing <= rank => {}
            _ => {
                best.insert(stem, (name, src, rank));
            }
        }
    }

    let mut copied = 0usize;
    for &(name, src, _) in best.values() {
        std::fs::copy(src, dest.join(name))
            .unwrap_or_else(|e| panic!("copy {}: {e}", src.display()));
        copied += 1;
    }
    if copied == 0 {
        panic!(
            "no transcribe-cpp runtime libraries found under {dirs:?}; a shared / \
             dynamic-backends build must ship them or the app registers zero \
             compute devices"
        );
    }
    println!("cargo:warning=Staged {copied} transcribe-cpp runtime library file(s)");
}

/// Split a versioned ELF shared-library name into (stem, version depth):
/// `libfoo.so` -> ("libfoo", 0), `libfoo.so.0` -> ("libfoo", 1),
/// `libfoo.so.0.2.0` -> ("libfoo", 3). Returns None for names that aren't a
/// `.so` optionally followed by dot-separated numeric components.
fn split_versioned_so(name: &str) -> Option<(&str, usize)> {
    let idx = name.find(".so")?;
    let (stem, rest) = (&name[..idx], &name[idx + 3..]);
    if rest.is_empty() {
        return Some((stem, 0));
    }
    let comps: Vec<&str> = rest.strip_prefix('.')?.split('.').collect();
    comps
        .iter()
        .all(|c| !c.is_empty() && c.bytes().all(|b| b.is_ascii_digit()))
        .then_some((stem, comps.len()))
}

/// Generate tray menu translations from frontend locale files.
///
/// Source of truth: src/i18n/locales/*/translation.json
/// The English "tray" section defines the struct fields.
fn generate_tray_translations() {
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::Path;

    let out_dir = std::env::var("OUT_DIR").unwrap();
    let locales_dir = Path::new("../src/i18n/locales");

    println!("cargo:rerun-if-changed=../src/i18n/locales");

    // Collect all locale translations
    let mut translations: BTreeMap<String, serde_json::Value> = BTreeMap::new();
    let mut overlay = BTreeMap::new();

    for entry in fs::read_dir(locales_dir).unwrap().flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }

        let lang = path.file_name().unwrap().to_str().unwrap().to_string();
        let json_path = path.join("translation.json");

        println!("cargo:rerun-if-changed={}", json_path.display());

        let content = fs::read_to_string(&json_path).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&content).unwrap();

        if let Some(tray) = parsed.get("tray").cloned() {
            translations.insert(lang.clone(), tray);
        }
        // Only short titles are needed by the native overlay. Keep them as
        // static strings, without growing every heap-allocated tray menu.
        let mut titles = BTreeMap::new();
        if let Some(errors) = parsed.pointer("/overlay/errors").and_then(|v| v.as_object()) {
            for (category, copy) in errors {
                if let Some(fields) = copy.as_object() {
                    for (field, value) in fields {
                        if field == "title" || field.ends_with("Title") {
                            titles.insert(format!("{category}.{field}"), value.clone());
                        }
                    }
                }
            }
        }
        for path in [
            "/modelSelector/recordingBlockedDownloadTitle",
            "/settings/spokenLanguage/blockedDownloadingTitle",
            "/settings/spokenLanguage/blockedMissingTitle",
            "/overlay/astraFallback", "/overlay/microphoneChanged",
            "/overlay/geminiLiveCompletion/partial", "/overlay/geminiLiveCompletion/complete",
        ] {
            if let Some(value) = parsed.pointer(path) {
                titles.insert(path.rsplit('/').next().unwrap().to_string(), value.clone());
            }
        }
        if let Some(cli) = parsed.pointer("/errors/cli").and_then(|v| v.as_object()) {
            for (field, value) in cli {
                titles.insert(format!("errors.cli.{field}"), value.clone());
            }
        }
        if let Some(errors) = parsed.pointer("/errors").and_then(|v| v.as_object()) {
            for (field, value) in errors.iter().filter(|(field, _)| field.starts_with("repaste")) {
                titles.insert(format!("errors.{field}"), value.clone());
            }
        }
        for (key, path) in [
            ("errors.postProcessNoticeTitle", "/errors/postProcessNoticeTitle"),
            ("errors.noModelSelectedTitle", "/errors/noModelSelectedTitle"),
            ("errors.fileTranscriptionFailedTitle", "/errors/fileTranscriptionFailedTitle"),
            ("errors.fileTranscriptionSaveFailedTitle", "/errors/fileTranscriptionSaveFailedTitle"),
            ("errors.microphoneStoppedTitle", "/errors/microphoneStoppedTitle"),
            ("errors.microphoneSilentTitle", "/errors/microphoneSilentTitle"),
            ("errors.modelLoadFailedTitle", "/errors/modelLoadFailedTitle"),
            ("errors.pasteFailedTitle", "/errors/pasteFailedTitle"),
            ("errors.elevatedClipboardTitle", "/errors/elevatedClipboardTitle"),
            ("errors.elevationBlockedTitle", "/errors/elevationBlockedTitle"),
            ("errors.screenshotFailedTitle", "/errors/screenshotFailedTitle"),
            ("errors.voiceCommandFailedTitle", "/errors/voiceCommandFailedTitle"),
            ("errors.ttsFailedTitle", "/errors/ttsFailedTitle"),
            ("errors.ttsHistoryFailedTitle", "/errors/ttsHistoryFailedTitle"),
            ("errors.profileLanguageFailedTitle", "/errors/profileLanguageFailedTitle"),
            ("errors.connectorAuthFailedTitle", "/errors/connectorAuthFailedTitle"),
            ("errors.modelDownloadFailedTitle", "/errors/modelDownloadFailedTitle"),
            ("errors.noInputDeviceTitle", "/errors/noInputDeviceTitle"),
            ("errors.microphonePermissionDeniedTitle", "/errors/microphonePermissionDeniedTitle"),
            ("notices.duplicateShortcutRemovedTitle", "/notices/duplicateShortcutRemovedTitle"),
            ("notices.watchedFileRestarted", "/notices/watchedFileRestarted"),
        ] {
            if let Some(value) = parsed.pointer(path) {
                titles.insert(key.to_string(), value.clone());
            }
        }
        overlay.insert(lang, titles);
    }

    // English defines the schema
    let english = translations.get("en").unwrap().as_object().unwrap();
    let fields: Vec<_> = english
        .keys()
        .map(|k| (camel_to_snake(k), k.clone()))
        .collect();

    // Generate code
    let mut out = String::from(
        "// Auto-generated from src/i18n/locales/*/translation.json - do not edit\n\n",
    );

    // Struct
    out.push_str("#[derive(Debug, Clone)]\npub struct TrayStrings {\n");
    for (rust_field, _) in &fields {
        out.push_str(&format!("    pub {rust_field}: String,\n"));
    }
    out.push_str("}\n\n");

    // Static map
    out.push_str(
        "pub static TRANSLATIONS: Lazy<HashMap<&'static str, TrayStrings>> = Lazy::new(|| {\n",
    );
    out.push_str("    let mut m = HashMap::new();\n");

    for (lang, tray) in &translations {
        out.push_str(&format!("    m.insert(\"{lang}\", TrayStrings {{\n"));
        for (rust_field, json_key) in &fields {
            let val = tray.get(json_key).and_then(|v| v.as_str()).unwrap_or("");
            out.push_str(&format!(
                "        {rust_field}: \"{}\".to_string(),\n",
                escape_string(val)
            ));
        }
        out.push_str("    });\n");
    }

    out.push_str("    m\n});\n");

    out.push_str("\n#[cfg(windows)]\npub fn overlay_text(locale: &str, key: &str) -> &'static str {\n    match key {\n");
    for (key, english) in &overlay["en"] {
        let english = english.as_str().unwrap();
        out.push_str(&format!("        {key:?} => match get_language_code(locale) {{\n"));
        for (lang, titles) in &overlay {
            if let Some(value) = titles.get(key).and_then(|v| v.as_str()) {
                if !value.is_empty() && value != english {
                    out.push_str(&format!("            {lang:?} => {value:?},\n"));
                }
            }
        }
        out.push_str(&format!("            _ => {english:?},\n        }},\n"));
    }
    out.push_str("        _ => \"\",\n    }\n}\n");

    let out_path = Path::new(&out_dir).join("tray_translations.rs");
    let existing = fs::read_to_string(&out_path).ok();
    let changed = existing.as_deref() != Some(out.as_str());

    if changed {
        fs::write(&out_path, out).unwrap();

        println!(
            "cargo:warning=Generated tray translations: {} languages, {} fields",
            translations.len(),
            fields.len()
        );
    }
}

fn camel_to_snake(s: &str) -> String {
    s.chars()
        .enumerate()
        .fold(String::new(), |mut acc, (i, c)| {
            if c.is_uppercase() && i > 0 {
                acc.push('_');
            }
            acc.push(c.to_lowercase().next().unwrap());
            acc
        })
}

fn escape_string(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t")
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn build_apple_intelligence_bridge() {
    use std::env;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    const REAL_SWIFT_FILE: &str = "swift/apple_intelligence.swift";
    const STUB_SWIFT_FILE: &str = "swift/apple_intelligence_stub.swift";
    const BRIDGE_HEADER: &str = "swift/apple_intelligence_bridge.h";

    println!("cargo:rerun-if-changed={REAL_SWIFT_FILE}");
    println!("cargo:rerun-if-changed={STUB_SWIFT_FILE}");
    println!("cargo:rerun-if-changed={BRIDGE_HEADER}");

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR not set"));
    let object_path = out_dir.join("apple_intelligence.o");
    let static_lib_path = out_dir.join("libapple_intelligence.a");

    let sdk_path = String::from_utf8(
        Command::new("xcrun")
            .args(["--sdk", "macosx", "--show-sdk-path"])
            .output()
            .expect("Failed to locate macOS SDK")
            .stdout,
    )
    .expect("SDK path is not valid UTF-8")
    .trim()
    .to_string();

    // Check if the SDK supports FoundationModels (required for Apple Intelligence)
    let framework_path =
        Path::new(&sdk_path).join("System/Library/Frameworks/FoundationModels.framework");
    // AIVORELAY_FORCE_AI_STUB=1 forces the stub even when the toolchain could
    // build the real path (for example to skip the Swift compile).
    let force_stub = env::var("AIVORELAY_FORCE_AI_STUB").as_deref() == Ok("1");

    // A Command-Line-Tools-only toolchain ships FoundationModels.framework in its
    // SDK, but its `swiftc` has no FoundationModelsMacros plugin (full Xcode
    // only), so the real Swift path cannot compile. Skipped when SWIFTC is
    // overridden: that signals a custom toolchain whose capabilities cannot be
    // inferred from `xcode-select`.
    let command_line_tools_only = env::var("SWIFTC").is_err() && is_command_line_tools_only();
    if command_line_tools_only && !force_stub {
        println!(
            "cargo:warning=Command Line Tools-only toolchain detected; Apple Intelligence \
             (FoundationModels) needs full Xcode. Falling back to stubs. Install Xcode and run \
             `sudo xcode-select -s /Applications/Xcode.app`, or set AIVORELAY_FORCE_AI_STUB=1 to \
             silence this message."
        );
    }

    let has_foundation_models = framework_path.exists() && !force_stub && !command_line_tools_only;

    let source_file = if has_foundation_models {
        println!("cargo:warning=Building with Apple Intelligence support.");
        REAL_SWIFT_FILE
    } else {
        // Missing SDK support is only one reason for stubs; CLT-only detection and
        // AIVORELAY_FORCE_AI_STUB also land here with the framework present.
        if framework_path.exists() {
            println!("cargo:warning=Building Apple Intelligence with stubs.");
        } else {
            println!("cargo:warning=Apple Intelligence SDK not found. Building with stubs.");
        }
        STUB_SWIFT_FILE
    };

    if !Path::new(source_file).exists() {
        panic!("Source file {} is missing!", source_file);
    }

    let swiftc_path = String::from_utf8(
        Command::new("xcrun")
            .args(["--find", "swiftc"])
            .output()
            .expect("Failed to locate swiftc")
            .stdout,
    )
    .expect("swiftc path is not valid UTF-8")
    .trim()
    .to_string();

    let toolchain_swift_lib = Path::new(&swiftc_path)
        .parent()
        .and_then(|p| p.parent())
        .map(|root| root.join("lib/swift/macosx"))
        .expect("Unable to determine Swift toolchain lib directory");
    let sdk_swift_lib = Path::new(&sdk_path).join("usr/lib/swift");

    // Use macOS 11.0 as deployment target for compatibility
    // The @available(macOS 26.0, *) checks in Swift handle runtime availability
    // Weak linking for FoundationModels is handled via cargo:rustc-link-arg below
    let status = Command::new("xcrun")
        .args([
            "swiftc",
            "-target",
            "arm64-apple-macosx11.0",
            "-sdk",
            &sdk_path,
            "-O",
            "-import-objc-header",
            BRIDGE_HEADER,
            "-c",
            source_file,
            "-o",
            object_path
                .to_str()
                .expect("Failed to convert object path to string"),
        ])
        .status()
        .expect("Failed to invoke swiftc for Apple Intelligence bridge");

    if !status.success() {
        panic!("swiftc failed to compile {source_file}");
    }

    let status = Command::new("libtool")
        .args([
            "-static",
            "-o",
            static_lib_path
                .to_str()
                .expect("Failed to convert static lib path to string"),
            object_path
                .to_str()
                .expect("Failed to convert object path to string"),
        ])
        .status()
        .expect("Failed to create static library for Apple Intelligence bridge");

    if !status.success() {
        panic!("libtool failed for Apple Intelligence bridge");
    }

    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-lib=static=apple_intelligence");
    println!(
        "cargo:rustc-link-search=native={}",
        toolchain_swift_lib.display()
    );
    println!("cargo:rustc-link-search=native={}", sdk_swift_lib.display());
    println!("cargo:rustc-link-lib=framework=Foundation");

    if has_foundation_models {
        // Use weak linking so the app can launch on systems without FoundationModels
        println!("cargo:rustc-link-arg=-weak_framework");
        println!("cargo:rustc-link-arg=FoundationModels");
    }

    println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
}

/// Returns true when the active developer directory is the standalone Command
/// Line Tools rather than a full Xcode install. On any error this returns false
/// so the SDK-presence check decides.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn is_command_line_tools_only() -> bool {
    use std::process::Command;

    Command::new("xcode-select")
        .arg("-p")
        .output()
        .ok()
        .filter(|out| out.status.success())
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .map(|path| path.trim().ends_with("CommandLineTools"))
        .unwrap_or(false)
}
