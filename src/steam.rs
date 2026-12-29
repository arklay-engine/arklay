//! Locating a Steam installation of Resident Evil (1996) or Resident Evil 2.
//!
//! Steam keeps the game in a library folder, which is not necessarily the
//! Steam installation itself. The search reads the registry's `SteamPath`
//! (or `InstallPath`) on Windows, then every library in
//! `steamapps/libraryfolders.vdf`, and finally checks the default install
//! locations. A candidate only counts when `pack convert game` recognises its
//! layout, so an unrelated Steam library entry never gets offered as the
//! game.

use std::fs;
use std::path::{Path, PathBuf};

use crate::convert::Game;

/// The Steam application id of the 1996 Resident Evil release.
pub const APP_ID: u32 = 4_249_100;
/// The app manifest Steam writes for [`APP_ID`].
pub const APP_MANIFEST: &str = "appmanifest_4249100.acf";
/// The `installdir` Steam's manifest names.
pub const INSTALL_DIR: &str = "4249100_Biohazard";
/// The Steam application id of the Resident Evil 2 release.
pub const RE2_APP_ID: u32 = 4_249_110;
/// The app manifest Steam writes for [`RE2_APP_ID`].
pub const RE2_APP_MANIFEST: &str = "appmanifest_4249110.acf";
/// The `installdir` Steam's RE2 manifest names.
pub const RE2_INSTALL_DIR: &str = "4249110_Biohazard2";

/// The app manifest Steam writes for `game`.
pub fn app_manifest(game: Game) -> &'static str {
    match game {
        Game::Re1 => APP_MANIFEST,
        Game::Re2 => RE2_APP_MANIFEST,
    }
}

/// The folder Steam installs `game` into under `steamapps/common`.
pub fn install_dir(game: Game) -> &'static str {
    match game {
        Game::Re1 => INSTALL_DIR,
        Game::Re2 => RE2_INSTALL_DIR,
    }
}

/// A detected, layout-checked installation of one game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Install {
    /// The folder to pass to the converter.
    pub root: PathBuf,
    /// The Steam installation the library belongs to.
    pub steam: PathBuf,
    /// The library that holds the game.
    pub library: PathBuf,
    /// The Steam build id, when the app manifest carries one.
    pub build_id: Option<String>,
}

/// Find the first usable Steam copy of `game`.
pub fn find(game: Game) -> Option<Install> {
    for steam in steam_roots() {
        if let Some(install) = find_in_steam(&steam, game) {
            return Some(install);
        }
    }
    None
}

/// Find `game` in one Steam installation and its libraries.
pub fn find_in_steam(steam: &Path, game: Game) -> Option<Install> {
    let mut libraries = vec![steam.to_path_buf()];
    libraries.extend(read_library_folders(steam));
    dedupe(&mut libraries);
    for library in libraries {
        let manifest = library.join("steamapps").join(app_manifest(game));
        let Ok(text) = fs::read_to_string(&manifest) else {
            continue;
        };
        let installdir =
            value(&text, "installdir").unwrap_or_else(|| install_dir(game).to_string());
        let root = library.join("steamapps").join("common").join(installdir);
        if !root.is_dir() || crate::convert::validate_install_as(&root, game).is_err() {
            continue;
        }
        return Some(Install {
            root,
            steam: steam.to_path_buf(),
            library,
            build_id: value(&text, "buildid"),
        });
    }
    None
}

/// The default Steam installation roots for this platform.
fn steam_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    #[cfg(windows)]
    {
        use winreg::RegKey;
        use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

        for (hive, key) in [
            (HKEY_CURRENT_USER, "Software\\Valve\\Steam"),
            (HKEY_LOCAL_MACHINE, "SOFTWARE\\WOW6432Node\\Valve\\Steam"),
        ] {
            let Ok(key) = RegKey::predef(hive).open_subkey(key) else {
                continue;
            };
            let path = key
                .get_value::<String, _>("SteamPath")
                .or_else(|_| key.get_value::<String, _>("InstallPath"));
            if let Ok(path) = path {
                roots.push(PathBuf::from(path));
            }
        }
        for variable in ["ProgramFiles(x86)", "ProgramFiles"] {
            if let Some(dir) = std::env::var_os(variable) {
                roots.push(PathBuf::from(dir).join("Steam"));
            }
        }
    }
    if let Some(home) = crate::paths::home_dir() {
        if cfg!(target_os = "macos") {
            roots.push(
                home.join("Library")
                    .join("Application Support")
                    .join("Steam"),
            );
        } else {
            roots.push(home.join(".steam").join("steam"));
            roots.push(home.join(".local").join("share").join("Steam"));
            roots.push(
                home.join(".var")
                    .join("app")
                    .join("com.valvesoftware.Steam")
                    .join("data")
                    .join("Steam"),
            );
        }
    }
    dedupe(&mut roots);
    roots.retain(|root| root.is_dir());
    roots
}

/// The library folders listed in Steam's `libraryfolders.vdf`.
fn read_library_folders(steam: &Path) -> Vec<PathBuf> {
    let path = steam.join("steamapps").join("libraryfolders.vdf");
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };
    values(&text, "path")
        .into_iter()
        .map(PathBuf::from)
        .collect()
}

/// Remove duplicate paths, keeping the first occurrence. Windows paths
/// compare case-insensitively.
fn dedupe(paths: &mut Vec<PathBuf>) {
    let mut out: Vec<PathBuf> = Vec::with_capacity(paths.len());
    for path in paths.drain(..) {
        let duplicate = out.iter().any(|seen| {
            if cfg!(windows) {
                seen.as_os_str()
                    .to_string_lossy()
                    .eq_ignore_ascii_case(&path.as_os_str().to_string_lossy())
            } else {
                seen == &path
            }
        });
        if !duplicate {
            out.push(path);
        }
    }
    *paths = out;
}

/// The first value of `key` in a Valve KeyValues document.
pub fn value(text: &str, key: &str) -> Option<String> {
    values(text, key).into_iter().next()
}

/// Every value following `key` in a Valve KeyValues document.
pub fn values(text: &str, key: &str) -> Vec<String> {
    let tokens = tokenize(text);
    let mut out = Vec::new();
    for index in 0..tokens.len() {
        if tokens[index].as_deref() == Some(key)
            && let Some(Some(value)) = tokens.get(index + 1)
        {
            out.push(value.clone());
        }
    }
    out
}

/// The quoted strings of a KeyValues document, with braces as `None` so a
/// key/value pair can be read positionally.
fn tokenize(text: &str) -> Vec<Option<String>> {
    let mut tokens = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '{' | '}' => tokens.push(None),
            '"' => {
                let mut value = String::new();
                while let Some(ch) = chars.next() {
                    match ch {
                        '"' => break,
                        '\\' => match chars.next() {
                            Some('n') => value.push('\n'),
                            Some('t') => value.push('\t'),
                            Some('"') => value.push('"'),
                            Some('\\') => value.push('\\'),
                            Some(other) => {
                                // A hand-written single backslash is data, not
                                // an escape; keep it.
                                value.push('\\');
                                value.push(other);
                            }
                            None => value.push('\\'),
                        },
                        other => value.push(other),
                    }
                }
                tokens.push(Some(value));
            }
            '/' if chars.peek() == Some(&'/') => {
                for ch in chars.by_ref() {
                    if ch == '\n' {
                        break;
                    }
                }
            }
            _ if ch.is_whitespace() => {}
            _ => {
                // Unquoted tokens appear in some hand-edited files; keep
                // them so a key still pairs with its value.
                let mut value = String::from(ch);
                while let Some(&next) = chars.peek() {
                    if next.is_whitespace() || matches!(next, '{' | '}' | '"') {
                        break;
                    }
                    value.push(chars.next().unwrap_or_default());
                }
                tokens.push(Some(value));
            }
        }
    }
    tokens
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIBRARIES: &str = r#"
"libraryfolders"
{
    "0"
    {
        "path"        "C:\\Program Files (x86)\\Steam"
        "label"       ""
        "apps"
        {
            "4249100"   "2492188286"
        }
    }
    "1"
    {
        "path"        "F:\\games"
    }
}
"#;

    #[test]
    fn reads_every_library_path() {
        assert_eq!(
            values(LIBRARIES, "path"),
            [
                r"C:\Program Files (x86)\Steam".to_string(),
                r"F:\games".to_string()
            ]
        );
    }

    #[test]
    fn reads_one_value_and_ignores_comments() {
        let text = "// comment\n\"buildid\" \"21744136\"\n";
        assert_eq!(value(text, "buildid").as_deref(), Some("21744136"));
        assert_eq!(value(text, "missing"), None);
    }

    #[test]
    fn ignores_tokens_inside_strings() {
        let text = "\"path\" \"C:\\path \\\"quoted\\\" tail\"\n";
        assert_eq!(
            value(text, "path").as_deref(),
            Some(r#"C:\path "quoted" tail"#)
        );
    }

    #[test]
    fn finds_a_manifest_in_a_library() {
        let dir = std::env::temp_dir().join(format!("arklay-steam-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let steam = dir.join("Steam");
        let library = dir.join("Library");
        let game = library.join("steamapps").join("common").join(INSTALL_DIR);
        for stage in 1..=7 {
            fs::create_dir_all(
                game.join("english")
                    .join("USA")
                    .join(format!("STAGE{stage}")),
            )
            .unwrap();
        }
        for name in ["sound", "data"] {
            fs::create_dir_all(game.join("english").join("USA").join(name)).unwrap();
        }
        fs::create_dir_all(steam.join("steamapps")).unwrap();
        fs::write(
            steam.join("steamapps").join("libraryfolders.vdf"),
            format!(
                "\"libraryfolders\"\n{{\n\"1\"\n{{\n\"path\" \"{}\"\n}}\n}}\n",
                library.display()
            ),
        )
        .unwrap();
        fs::create_dir_all(library.join("steamapps")).unwrap();
        fs::write(
            library.join("steamapps").join(APP_MANIFEST),
            "\"AppState\"\n{\n\"installdir\" \"4249100_Biohazard\"\n\"buildid\" \"21744136\"\n}\n",
        )
        .unwrap();

        let found = find_in_steam(&steam, Game::Re1).expect("the synthetic install");
        assert_eq!(find_in_steam(&steam, Game::Re2), None);
        assert_eq!(found.root, game);
        assert_eq!(found.library, library);
        assert_eq!(found.build_id.as_deref(), Some("21744136"));

        let re2 = library
            .join("steamapps")
            .join("common")
            .join(RE2_INSTALL_DIR);
        fs::create_dir_all(re2.join("english").join("Pl0").join("Rdt")).unwrap();
        fs::write(
            library.join("steamapps").join(RE2_APP_MANIFEST),
            "\"AppState\"\n{\n\"installdir\" \"4249110_Biohazard2\"\n}\n",
        )
        .unwrap();
        let found = find_in_steam(&steam, Game::Re2).expect("the synthetic RE2 install");
        assert_eq!(found.root, re2);
        assert_eq!(found.build_id, None);
        assert_eq!(
            find_in_steam(&steam, Game::Re1).map(|found| found.root),
            Some(game)
        );
        let _ = fs::remove_dir_all(&dir);
    }

    /// Whether Steam's own list of apps, in the registry, has `game` installed:
    /// an answer that needs no library found.
    #[cfg(windows)]
    fn registered(game: Game) -> bool {
        let id = match game {
            Game::Re1 => APP_ID,
            Game::Re2 => RE2_APP_ID,
        };
        winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
            .open_subkey(format!("Software\\Valve\\Steam\\Apps\\{id}"))
            .and_then(|key| key.get_value::<u32, _>("Installed"))
            .is_ok_and(|installed| installed == 1)
    }

    /// Without a registry the libraries' manifests alone say what is there, so
    /// a fault in finding the libraries looks like a machine without the game.
    #[cfg(not(windows))]
    fn registered(_: Game) -> bool {
        false
    }

    /// `find` gives this machine's own copy of each game Steam has installed
    /// in full. A game it hasn't, or a machine without Steam, has nothing to
    /// check.
    #[test]
    #[ignore = "reads this machine's own Steam libraries"]
    fn finds_the_real_installs() {
        /// `StateFlags`' bit for an app that is there in full.
        const INSTALLED: u32 = 4;
        for game in Game::ALL {
            let mut manifests = Vec::new();
            for steam in steam_roots() {
                let mut libraries = read_library_folders(&steam);
                libraries.push(steam);
                manifests.extend(
                    libraries
                        .iter()
                        .map(|library| library.join("steamapps").join(app_manifest(game))),
                );
            }
            manifests.retain(|manifest| {
                fs::read_to_string(manifest)
                    .ok()
                    .and_then(|text| value(&text, "StateFlags")?.parse::<u32>().ok())
                    .is_some_and(|flags| flags & INSTALLED != 0)
            });
            if manifests.is_empty() && !registered(game) {
                eprintln!("{game:?}: not installed here, nothing to check");
                continue;
            }
            let install = find(game)
                .unwrap_or_else(|| panic!("{game:?} is installed ({manifests:?}), not found"));
            let manifest = install.library.join("steamapps").join(app_manifest(game));
            assert!(manifests.contains(&manifest), "{install:?}: {manifests:?}");
            eprintln!("{game:?}: found {}", install.root.display());
        }
    }
}
