use std::fmt::Write as _;
use std::path::{Path, PathBuf};

// The room scripts compile with the crate's own compiler.
#[path = "src/budget.rs"]
#[allow(dead_code)]
mod budget;
#[path = "build/games.rs"]
mod games;
#[path = "build/scd/mod.rs"]
mod scd;
// `game/flags.lua` is generated from `inc/flags.akinc`.
#[path = "src/flag_names/generate.rs"]
mod flag_names_generate;

/// The crate root, read at build-script run time.
///
/// Cargo sets `CARGO_MANIFEST_DIR` for the build script's process. Reading it
/// with `env!` would bake the path of whichever checkout compiled the build
/// script into the binary: a target directory reused by a worktree can then
/// run the old script against a path that no longer exists, silently emitting
/// empty tables. Runtime lookup keeps the generated pack entries tied to the
/// crate being built.
fn manifest_dir() -> PathBuf {
    PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR")
            .expect("cargo sets CARGO_MANIFEST_DIR for build scripts"),
    )
}

fn main() {
    println!("cargo:rerun-if-env-changed=SDL3_DIR");
    // Watch the vendor directory only when it exists: cargo treats a missing
    // `rerun-if-changed` path as always stale, which would rerun this script
    // (and so rebuild the crate) on every cargo invocation, even with nothing
    // changed. Creating the directory later needs a `cargo clean -p arklay`.
    if Path::new("../vendor/sdl3").exists() {
        println!("cargo:rerun-if-changed=../vendor/sdl3");
    }

    // Prefer an explicit SDL3_DIR, then the workspace vendor directory
    // (<workspace>/vendor/sdl3, one level above this crate). When neither
    // exists, sdl3-sys falls back to the system SDL3.
    let dir = std::env::var_os("SDL3_DIR")
        .map(PathBuf::from)
        .filter(|p| p.join("lib").is_dir())
        .or_else(|| {
            let vendor = PathBuf::from("../vendor/sdl3");
            vendor.join("lib").is_dir().then_some(vendor)
        });

    if let Some(dir) = dir {
        // Absolute paths keep the link search and rpath valid no matter where
        // the binary is run from.
        let dir = std::fs::canonicalize(&dir).unwrap_or(dir);
        let lib = dir.join("lib");
        println!("cargo:rustc-link-search=native={}", lib.display());
        println!("cargo:rustc-link-lib=dylib=SDL3");
        if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
            println!("cargo:rustc-link-arg=-Wl,-rpath,{}", lib.display());
        }
    } else if let Some(out_dir) = std::env::var_os("DEP_SDL3_OUT_DIR") {
        // sdl3-sys built SDL3 from source (`build-from-source`) into its
        // OUT_DIR and copies the shared library to the profile directory for
        // runtime lookup. That copy is a loose file, so tooling such as
        // rust-cache prunes it while keeping the build output, leaving a
        // cached binary unable to load libSDL3.so.0. Point the binary straight
        // at the build output so the libraries the engine links against are
        // always found.
        if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
            let lib = PathBuf::from(out_dir).join("lib");
            if lib.join("libSDL3.so.0").is_file() {
                println!("cargo:rustc-link-arg=-Wl,-rpath,{}", lib.display());
            }
        }
    }

    // The enemy scripts carry the shared top-level `lib/` modules they require,
    // and the interactive screens that run in the same VM.
    emit_scripts(
        &["enemy", "interactive", "lib"],
        "ENEMY_SCRIPTS",
        "enemy_scripts.rs",
        &[],
    );
    emit_scripts(&["ui"], "UI_SCRIPTS", "ui_scripts.rs", &[]);
    let flags = emit_flag_names();
    emit_scripts(&["game"], "GAME_SCRIPTS", "game_scripts.rs", &[flags]);
    emit_language_files();
    emit_item_files();
    emit_room_scripts();
    emit_room_files();
    emit_biorand_files();
    emit_core_pack();
    emit_build_source();
}

/// The checkout's files a build is made from, each a folder or file at its
/// root, but for `games`, whose folders are listed one by one
/// ([`GAMES`]). A change to any of them reruns this script, so the ids
/// [`emit_build_source`] records are those of the sources compiled.
const BUILD_INPUTS: &[&str] = &[
    ".cargo",
    "Cargo.lock",
    "Cargo.toml",
    "build",
    "build.rs",
    "crates",
    "games/core",
    "games/re1",
    "games/re2",
    "lua-types",
    "mods",
    "rust-toolchain.toml",
    "src",
];

/// The folder whose entries [`BUILD_INPUTS`] lists each on its own: a tool
/// can then tell a build that differs from a commit only in `games/re2`,
/// whose files a run may take from the checkout instead
/// (`ARKLAY_RE2_SOURCES`), from one that differs elsewhere.
const GAMES: &str = "games";

/// Every entry of [`GAMES`] must be one of [`BUILD_INPUTS`], or a build
/// would take files that no recorded id stands for. The launcher's own files
/// are no build input ([`games::is_launcher_file`]).
fn check_games_listed(root: &Path) {
    println!("cargo:rerun-if-changed={GAMES}");
    let folder = root.join(GAMES);
    let entries = std::fs::read_dir(&folder)
        .unwrap_or_else(|err| panic!("cannot read {}: {err}", folder.display()));
    for entry in entries {
        let entry = entry.unwrap_or_else(|err| panic!("cannot read {}: {err}", folder.display()));
        let name = entry.file_name().to_string_lossy().into_owned();
        if games::is_launcher_file(&name, entry.path().is_dir()) {
            continue;
        }
        let input = format!("{GAMES}/{name}");
        assert!(
            BUILD_INPUTS.contains(&input.as_str()),
            "{input} is not in build.rs's BUILD_INPUTS: list it there"
        );
    }
}

/// `ARKLAY_BUILD_SOURCE` and its fellows, which `arklay --version` prints:
/// the git object id
/// of each of [`BUILD_INPUTS`] as the working tree holds it when this script
/// runs (committed or not), then (`ARKLAY_BUILD_PROFILE`, `_RUSTC`,
/// `_TARGET`, `_FEATURES`, `_CONFIG`) the profile, compiler, target,
/// features and the rest of the build's settings.
/// A tool that keeps results per commit compares the ids with the commit's
/// own (`git rev-parse HEAD:src`, ...) to know the binary was built from it.
/// `unknown` where git can't say (no checkout, no git).
fn emit_build_source() {
    let root = manifest_dir();
    check_games_listed(&root);
    let mut inputs = Vec::new();
    for input in BUILD_INPUTS {
        // A missing path would rerun this script on every build.
        if root.join(input).exists() {
            println!("cargo:rerun-if-changed={input}");
            inputs.push(*input);
        }
    }
    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"));
    let source = source_ids(&root, &out_dir, &inputs).unwrap_or_else(|| "unknown".to_owned());
    // OUT_DIR is under `<target>/<profile>/build/`: the profile's folder
    // names it, where PROFILE says only `debug` or `release`.
    let profile = out_dir
        .ancestors()
        .find(|dir| dir.file_name().is_some_and(|name| name == "build"))
        .and_then(Path::parent)
        .and_then(Path::file_name)
        .map_or_else(
            || "unknown".to_owned(),
            |name| name.to_string_lossy().into_owned(),
        );
    let rustc = std::env::var_os("RUSTC")
        .and_then(|rustc| std::process::Command::new(rustc).arg("-V").output().ok())
        .filter(|output| output.status.success())
        .map_or_else(
            || "unknown".to_owned(),
            |output| String::from_utf8_lossy(&output.stdout).trim().to_owned(),
        );
    let target = std::env::var("TARGET").unwrap_or_default();
    // What else makes this build's code: the profile's settings as cargo
    // resolved them, the flags, and where SDL comes from (a dependency's
    // features aren't this script's to see, but its source build is).
    let env = |name: &str| std::env::var(name).unwrap_or_default();
    let sdl = if std::env::var_os("SDL3_DIR").is_some() {
        "SDL3_DIR"
    } else if Path::new("../vendor/sdl3/lib").is_dir() {
        "vendor"
    } else if std::env::var_os("DEP_SDL3_OUT_DIR").is_some() {
        "source"
    } else {
        "system"
    };
    let config = format!(
        "opt-level={} debug={} debug-assertions={} rustflags={:?} sdl={sdl} cargo-config={}",
        env("OPT_LEVEL"),
        env("DEBUG"),
        std::env::var_os("CARGO_CFG_DEBUG_ASSERTIONS").is_some(),
        env("CARGO_ENCODED_RUSTFLAGS"),
        cargo_config(&root),
    );
    let mut features: Vec<String> = std::env::vars()
        .filter_map(|(key, _)| key.strip_prefix("CARGO_FEATURE_").map(str::to_lowercase))
        .collect();
    features.sort();
    // One line each: a directive ends at its line's end.
    for (name, value) in [
        ("SOURCE", source),
        ("PROFILE", profile),
        ("RUSTC", rustc),
        ("TARGET", target),
        ("FEATURES", features.join(",")),
        ("CONFIG", config),
    ] {
        println!("cargo:rustc-env=ARKLAY_BUILD_{name}={value}");
    }
}

/// A digest of the Cargo configuration files outside the checkout that apply
/// to this build (in the folders above it, and in CARGO_HOME), which can
/// patch dependencies or change flags; `none` without any. The checkout's
/// own `.cargo` is one of [`BUILD_INPUTS`]. Contents only, so two checkouts
/// under the same configuration agree.
fn cargo_config(root: &Path) -> String {
    use std::hash::{Hash, Hasher};
    let mut files: Vec<PathBuf> = root
        .ancestors()
        .skip(1)
        .flat_map(|dir| [dir.join(".cargo/config.toml"), dir.join(".cargo/config")])
        .collect();
    let home = std::env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cargo")));
    if let Some(home) = home {
        files.extend([home.join("config.toml"), home.join("config")]);
    }
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    let mut any = false;
    for file in files {
        if let Ok(bytes) = std::fs::read(&file) {
            println!("cargo:rerun-if-changed={}", file.display());
            bytes.hash(&mut hasher);
            any = true;
        }
    }
    if any {
        format!("{:016x}", hasher.finish())
    } else {
        "none".to_owned()
    }
}

/// `name=id` for each of `inputs`, from a tree of the working tree's files
/// written through a copy of the index (the real one is left alone).
fn source_ids(root: &Path, out_dir: &Path, inputs: &[&str]) -> Option<String> {
    let git = |index: Option<&Path>, args: &[&str]| -> Option<String> {
        let mut command = std::process::Command::new("git");
        command.current_dir(root).args(args);
        if let Some(index) = index {
            command.env("GIT_INDEX_FILE", index);
        }
        let output = command.output().ok()?;
        output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
    };
    // Only this crate's own checkout: a copy of the sources unpacked inside
    // another checkout would otherwise report that one's ids.
    let top = PathBuf::from(git(None, &["rev-parse", "--show-toplevel"])?);
    if std::fs::canonicalize(top).ok()? != std::fs::canonicalize(root).ok()? {
        return None;
    }
    // A file git ignores is in no tree, yet the build may take it (a folder
    // the build reads whole): with one among the inputs no id says what was
    // built.
    let mut ignored = vec!["status", "--porcelain", "--ignored=matching", "--"];
    ignored.extend_from_slice(inputs);
    if git(None, &ignored)?
        .lines()
        .any(|line| line.starts_with("!!"))
    {
        return None;
    }
    // Nor does one marked assume-unchanged (a lower-case tag) or
    // skip-worktree (`S`): git may keep its committed blob for an edited file.
    let mut flagged = vec!["ls-files", "-v", "--"];
    flagged.extend_from_slice(inputs);
    if git(None, &flagged)?
        .lines()
        .any(|line| line.starts_with(|tag: char| tag.is_ascii_lowercase() || tag == 'S'))
    {
        return None;
    }
    let real = PathBuf::from(git(
        None,
        &["rev-parse", "--path-format=absolute", "--git-path", "index"],
    )?);
    let index = out_dir.join("build-source.index");
    // A copy keeps the real index's stat data, so only changed files are read.
    if std::fs::copy(&real, &index).is_err() {
        let _ = std::fs::remove_file(&index);
    }
    let mut add = vec!["add", "--all", "--"];
    add.extend_from_slice(inputs);
    git(Some(&index), &add)?;
    let tree = git(Some(&index), &["write-tree"])?;
    let mut ids = Vec::new();
    for input in inputs {
        let id = git(None, &["rev-parse", &format!("{tree}:{input}")])?;
        ids.push(format!("{input}={id}"));
    }
    Some(ids.join(" "))
}

/// Generate the pack-entry table for the checked-in map-wide BioRand files
/// under `games/re1/biorand/`, so `pack convert game` packs them beside the rooms'
/// `random.xml` files and the randomizer reads them from the pack.
fn emit_biorand_files() {
    let root = manifest_dir().join("games/re1/biorand");
    println!("cargo:rerun-if-changed=games/re1/biorand");

    let mut entries: Vec<(String, PathBuf)> = Vec::new();
    let read = std::fs::read_dir(&root)
        .unwrap_or_else(|err| panic!("cannot read BioRand directory {}: {err}", root.display()));
    for entry in read.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let path = entry.path();
        let is_xml = path.extension().is_some_and(|ext| ext == "xml");
        if name.starts_with('.') || !is_xml || !path.is_file() {
            continue;
        }
        println!("cargo:rerun-if-changed={}", path.display());
        entries.push((format!("biorand/{name}"), path));
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    assert!(
        !entries.is_empty(),
        "no map files found under {}; the build would ship an empty BIORAND_FILES",
        root.display()
    );

    let mut out = String::from(
        "// @generated by build.rs from games/re1/biorand: the pack entries for\n\
         // the checked-in map-wide BioRand files.\n\
         pub static BIORAND_FILES: &[(&str, &str)] = &[\n",
    );
    for (entry, path) in &entries {
        writeln!(
            out,
            "    ({entry:?}, include_str!({:?})),",
            path.to_string_lossy()
        )
        .expect("writing to a String cannot fail");
    }
    out.push_str("];\n");

    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"));
    std::fs::write(out_dir.join("biorand_files.rs"), out)
        .expect("failed to write the generated BioRand file table");
}

/// Generate the pack-entry table for the checked-in Lua scripts under each
/// `games/re1/{dir}/` of `dirs`, so `pack convert game` packs exactly the scripts in
/// the tree without a hand-maintained list. `generated` adds scripts this
/// build wrote, as `(entry, path)`.
fn emit_scripts(dirs: &[&str], table: &str, file: &str, generated: &[(String, PathBuf)]) {
    let mut entries: Vec<(String, PathBuf)> = Vec::new();
    for dir in dirs {
        let root = manifest_dir().join(format!("games/re1/{dir}"));
        println!("cargo:rerun-if-changed=games/re1/{dir}");
        let before = entries.len();
        collect_lua(&root, dir, &mut entries);
        assert!(
            entries.len() > before,
            "no Lua scripts found under {}; the build would ship an incomplete {table}",
            root.display()
        );
    }
    for (entry, path) in generated {
        assert!(
            entries
                .iter()
                .all(|(other, _)| !other.eq_ignore_ascii_case(entry)),
            "{entry} is generated; remove the checked-in copy"
        );
        entries.push((entry.clone(), path.clone()));
    }
    entries.sort_by_key(|(entry, _)| entry.to_ascii_lowercase());

    let sources = dirs
        .iter()
        .map(|dir| format!("games/re1/{dir}"))
        .collect::<Vec<_>>()
        .join(", ");
    let mut out = format!(
        "// @generated by build.rs from {sources}: the pack entries for\n\
         // the checked-in scripts.\n\
         pub static {table}: &[(&str, &str)] = &[\n"
    );
    for (entry, path) in &entries {
        writeln!(
            out,
            "    ({entry:?}, include_str!({:?})),",
            path.to_string_lossy()
        )
        .expect("writing to a String cannot fail");
    }
    out.push_str("];\n");

    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"));
    std::fs::write(out_dir.join(file), out).expect("failed to write a generated script table");
}

/// Write `game/flags.lua`, the game banks' flag names, from
/// `games/re1/inc/flags.akinc`; returns its `(entry, path)`.
fn emit_flag_names() -> (String, PathBuf) {
    const SOURCE: &str = "games/re1/inc/flags.akinc";
    println!("cargo:rerun-if-changed={SOURCE}");
    println!("cargo:rerun-if-changed=src/flag_names/generate.rs");
    let akinc = std::fs::read_to_string(manifest_dir().join(SOURCE))
        .unwrap_or_else(|err| panic!("cannot read {SOURCE}: {err}"));
    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"));
    let path = out_dir.join("flags.lua");
    std::fs::write(&path, flag_names_generate::flags_lua(&akinc, SOURCE))
        .expect("failed to write the generated game/flags.lua");
    ("game/flags.lua".to_string(), path)
}

/// Recursively collect every `.lua` file under `dir`, naming each pack entry
/// with the `prefix` path in `/` separators.
fn collect_lua(dir: &PathBuf, prefix: &str, entries: &mut Vec<(String, PathBuf)>) {
    let read = std::fs::read_dir(dir)
        .unwrap_or_else(|err| panic!("cannot read Lua script directory {}: {err}", dir.display()));
    for entry in read.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') {
            continue;
        }
        if path.is_dir() {
            collect_lua(&path, &format!("{prefix}/{name}"), entries);
        } else if name.to_ascii_lowercase().ends_with(".lua") {
            entries.push((format!("{prefix}/{name}"), path));
        }
    }
}

/// Generate the pack-entry table for the checked-in item definitions under
/// `games/re1/item/<id>/item.xml`, so `pack convert game` packs exactly the items
/// in the tree and the engine has them without a pack.
fn emit_item_files() {
    let root = manifest_dir().join("games/re1/item");
    println!("cargo:rerun-if-changed=games/re1/item");

    let mut entries: Vec<(String, PathBuf)> = Vec::new();
    let read = std::fs::read_dir(&root)
        .unwrap_or_else(|err| panic!("cannot read item directory {}: {err}", root.display()));
    for entry in read.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let path = entry.path().join("item.xml");
        if name.starts_with('.') || !path.is_file() {
            continue;
        }
        println!("cargo:rerun-if-changed={}", path.display());
        entries.push((format!("item/{name}/item.xml"), path));
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    assert!(
        !entries.is_empty(),
        "no item definitions found under {}; the build would ship an empty ITEM_FILES",
        root.display()
    );

    let mut out = String::from(
        "// @generated by build.rs from games/re1/item: the pack entries for\n\
         // the checked-in item definitions.\n\
         pub static ITEM_FILES: &[(&str, &str)] = &[\n",
    );
    for (entry, path) in &entries {
        writeln!(
            out,
            "    ({entry:?}, include_str!({:?})),",
            path.to_string_lossy()
        )
        .expect("writing to a String cannot fail");
    }
    out.push_str("];\n");

    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"));
    std::fs::write(out_dir.join("item_files.rs"), out)
        .expect("failed to write the generated item-definition table");
}

/// Generate the pack-entry table for the checked-in language sources under
/// `games/re1/language/`, so `pack convert game` packs exactly the files in the
/// tree and can parse each one before it ships.
fn emit_language_files() {
    let root = manifest_dir().join("games/re1/language");
    println!("cargo:rerun-if-changed=games/re1/language");

    let mut entries: Vec<(String, PathBuf)> = Vec::new();
    let read = std::fs::read_dir(&root)
        .unwrap_or_else(|err| panic!("cannot read language directory {}: {err}", root.display()));
    for entry in read.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') || !path.is_file() {
            continue;
        }
        if name.to_ascii_lowercase().ends_with(".txt") {
            entries.push((format!("language/{name}"), path));
        }
    }
    entries.sort_by_key(|(entry, _)| entry.to_ascii_lowercase());
    assert!(
        !entries.is_empty(),
        "no language files found under {}; the build would ship an empty LANGUAGE_FILES",
        root.display()
    );

    let mut out = String::from(
        "// @generated by build.rs from games/re1/language: the pack entries for\n\
         // the checked-in language files.\n\
         pub static LANGUAGE_FILES: &[(&str, &str)] = &[\n",
    );
    for (entry, path) in &entries {
        writeln!(
            out,
            "    ({entry:?}, include_str!({:?})),",
            path.to_string_lossy()
        )
        .expect("writing to a String cannot fail");
    }
    out.push_str("];\n");

    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"));
    std::fs::write(out_dir.join("language_files.rs"), out)
        .expect("failed to write the generated language-file table");
}

/// Compile the checked-in room scripts under `games/re1/room/` into the SCD
/// bytecode `pack convert game` packs as each room's `room.scd`: one runtime build
/// per room, which carries every RDT variant and region and picks between
/// them as it runs.
fn emit_room_scripts() {
    use scd::akscr::preprocess::{Build, ROOM_SCRIPT_FILE, includes_from, room_script_file};

    let root = manifest_dir().join("games/re1/room");
    for watched in [
        "games/re1/room",
        "games/re1/inc",
        "src/scd",
        "src/budget.rs",
        "build",
    ] {
        println!("cargo:rerun-if-changed={watched}");
    }

    // Each room's script sits in its room's folder (`103/room.akscr`).
    let mut scripts: Vec<(u16, PathBuf)> = Vec::new();
    let read = std::fs::read_dir(&root).unwrap_or_else(|err| {
        panic!(
            "cannot read room script directory {}: {err}",
            root.display()
        )
    });
    for entry in read.flatten() {
        let path = entry.path().join(ROOM_SCRIPT_FILE);
        if !path.is_file() {
            continue;
        }
        let name = entry.file_name();
        let base = name
            .to_str()
            .filter(|name| name.len() == 3)
            .and_then(|name| u16::from_str_radix(name, 16).ok())
            .unwrap_or_else(|| panic!("{} is not in a room's folder", path.display()));
        assert_eq!(
            root.join(room_script_file(base)),
            path,
            "{} is not in its room's folder",
            path.display()
        );
        scripts.push((base, path));
    }
    scripts.sort();
    assert!(
        !scripts.is_empty(),
        "no room scripts found under {}; the build would ship an empty ROOM_SCRIPTS",
        root.display()
    );

    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"));
    let scd_dir = out_dir.join("room_scd");
    std::fs::create_dir_all(&scd_dir).expect("failed to create the room bytecode directory");
    let load = includes_from(&root);
    let compile = |text: &str, build: Build, path: &PathBuf| {
        scd::akscr::compile::compile_build(text, build, &load)
            .and_then(|assembled| assembled.to_container())
            .unwrap_or_else(|err| panic!("{} ({build:?}): {err:#}", path.display()))
    };

    // One room's table line. Compiling every room is a few seconds of work on
    // one core, and every lib build waits for it, so the rooms are spread
    // over the cores below (#266).
    let emit = |base: u16, path: &PathBuf| {
        let text = std::fs::read_to_string(path)
            .unwrap_or_else(|err| panic!("cannot read {}: {err}", path.display()));
        let container = compile(&text, Build::Runtime, path);
        let file = scd_dir.join(format!("{base:03x}.scd"));
        std::fs::write(&file, &container).expect("failed to write room bytecode");
        format!(
            "    RoomScript {{ room: 0x{base:03X}, container: include_bytes!({:?}) }},\n",
            file.to_string_lossy()
        )
    };
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    let rooms: Vec<String> = std::thread::scope(|scope| {
        let workers: Vec<_> = scripts
            .chunks(scripts.len().div_ceil(threads))
            .map(|chunk| {
                let emit = &emit;
                scope.spawn(move || {
                    chunk
                        .iter()
                        .map(|(base, path)| emit(*base, path))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|worker| {
                worker
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
            })
            .collect()
    });

    let mut out = String::from(
        "// @generated by build.rs from games/re1/room: each room's compiled scripts.\n&[\n",
    );
    out.extend(rooms);
    out.push_str("]\n");
    std::fs::write(out_dir.join("room_scripts.rs"), out)
        .expect("failed to write the generated room script table");
}

/// Generate the table of the checked-in RE1 room definitions under
/// `games/re1/room/`: every `<id>/` folder's XML files (`room.xml` and its
/// `effect/<slot>.xml`). `pack convert game` packs them in place of anything read
/// from the install's RDTs.
fn emit_room_files() {
    fn walk(dir: &Path, root: &Path, files: &mut Vec<(String, PathBuf)>) {
        let read = std::fs::read_dir(dir)
            .unwrap_or_else(|err| panic!("cannot read room directory {}: {err}", dir.display()));
        for entry in read.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, root, files);
            } else if path.extension().is_some_and(|ext| ext == "xml") {
                let relative = path
                    .strip_prefix(root)
                    .expect("walked paths are under the root")
                    .to_string_lossy()
                    .replace('\\', "/");
                files.push((relative, path));
            }
        }
    }

    // `emit_room_scripts` already watches `games/re1/room`.
    let root = manifest_dir().join("games/re1/room");
    let mut files = Vec::new();
    walk(&root, &root, &mut files);
    files.sort();
    assert!(
        files.iter().any(|(path, _)| path.ends_with("/room.xml")),
        "no room definitions found under {}; the build would ship an empty ROOM_FILES",
        root.display()
    );

    // Most player variants (and the European copies of unchanged effect
    // definitions) are the same file, so each distinct text is embedded once.
    let mut texts: Vec<(String, &PathBuf)> = Vec::new();
    let mut table = Vec::new();
    for (relative, path) in &files {
        let text = std::fs::read_to_string(path)
            .unwrap_or_else(|err| panic!("cannot read {}: {err}", path.display()));
        let index = match texts.iter().position(|(seen, _)| *seen == text) {
            Some(index) => index,
            None => {
                texts.push((text, path));
                texts.len() - 1
            }
        };
        table.push((relative, index));
    }

    let mut out = String::from(
        "// @generated by build.rs from games/re1/room: the checked-in room\n\
         // definitions, by path under that directory.\n",
    );
    for (index, (_, path)) in texts.iter().enumerate() {
        writeln!(
            out,
            "static TEXT_{index}: &str = include_str!({:?});",
            path.to_string_lossy()
        )
        .expect("writing to a String cannot fail");
    }
    out.push_str("pub static ROOM_FILES: &[(&str, &str)] = &[\n");
    for (relative, index) in &table {
        writeln!(out, "    ({relative:?}, TEXT_{index}),")
            .expect("writing to a String cannot fail");
    }
    out.push_str("];\n");

    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"));
    std::fs::write(out_dir.join("room_files.rs"), out)
        .expect("failed to write the generated room definition table");
}

/// Pack every file under `games/core/` (the GUI's screens and fonts) into
/// `$OUT_DIR/core.akpak`, which `src/core_pack.rs` embeds and always loads.
///
/// The build script cannot call the crate's `PackWriter`, so this writes the
/// same uncompressed APAK v1 image itself: entries sorted by ASCII-lowercased
/// path, identical blobs stored once. A unit test checks the bytes match
/// `PackWriter`'s.
fn emit_core_pack() {
    fn collect(dir: &Path, prefix: &str, out: &mut Vec<(String, Vec<u8>)>) {
        let read = std::fs::read_dir(dir)
            .unwrap_or_else(|err| panic!("cannot read {}: {err}", dir.display()));
        for entry in read.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let path = entry.path();
            let entry_path = format!("{prefix}{name}");
            if path.is_dir() {
                collect(&path, &format!("{entry_path}/"), out);
            } else if path.is_file() {
                println!("cargo:rerun-if-changed={}", path.display());
                let data = std::fs::read(&path)
                    .unwrap_or_else(|err| panic!("cannot read {}: {err}", path.display()));
                out.push((entry_path, data));
            }
        }
    }

    let root = manifest_dir().join("games/core");
    println!("cargo:rerun-if-changed=games/core");
    let mut entries = Vec::new();
    collect(&root, "", &mut entries);
    assert!(
        !entries.is_empty(),
        "no files found under {}; the build would embed an empty core pack",
        root.display()
    );
    entries.sort_by_cached_key(|(path, _)| path.to_ascii_lowercase());

    const HEADER_LEN: usize = 10;
    const ENTRY_LEN: usize = 32;
    let paths_start = HEADER_LEN + entries.len() * ENTRY_LEN;
    let data_start = paths_start
        + entries
            .iter()
            .map(|(path, _)| path.len() + 1)
            .sum::<usize>();
    let mut toc = Vec::with_capacity(entries.len() * ENTRY_LEN);
    let mut paths = Vec::new();
    let mut data = Vec::new();
    let mut placed: std::collections::HashMap<&[u8], usize> = std::collections::HashMap::new();
    for (path, bytes) in &entries {
        let path_offset = paths_start + paths.len();
        paths.extend_from_slice(path.as_bytes());
        paths.push(0);
        let data_offset = *placed.entry(bytes.as_slice()).or_insert_with(|| {
            let offset = data_start + data.len();
            data.extend_from_slice(bytes);
            offset
        });
        for value in [path_offset, data_offset, bytes.len()] {
            toc.extend_from_slice(&(value as u64).to_le_bytes());
        }
        toc.extend_from_slice(&[0; 8]);
    }
    let mut image = Vec::with_capacity(data_start + data.len());
    image.extend_from_slice(b"APAK");
    image.extend_from_slice(&1u16.to_le_bytes());
    image.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    image.extend_from_slice(&toc);
    image.extend_from_slice(&paths);
    image.extend_from_slice(&data);

    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"));
    std::fs::write(out_dir.join("core.akpak"), image).expect("failed to write core.akpak");
}
