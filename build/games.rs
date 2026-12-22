//! What may stand in `games/` beside the folders a build is made from.

/// Whether an entry of `games/` is a file the launcher writes there when the
/// checkout is its data root, which no build reads: a game pack, the
/// temporary file one is written through (`<pack>.<pid>.tmp`), or a
/// generated game's spoiler log.
pub fn is_launcher_file(name: &str, is_dir: bool) -> bool {
    let pack = name.ends_with(".akpak");
    let unfinished = name.contains(".akpak.") && name.ends_with(".tmp");
    let spoiler = name.starts_with("biorand-") && name.ends_with("-spoiler.txt");
    !is_dir && (pack || unfinished || spoiler)
}

#[cfg(test)]
mod tests {
    use super::is_launcher_file;

    #[test]
    fn only_the_launchers_own_files_may_stand_in_games() {
        for name in [
            "re2.akpak",
            "re1.akpak.12345.tmp",
            "biorand-000042.akpak",
            "biorand-000042-spoiler.txt",
        ] {
            assert!(is_launcher_file(name, false), "{name}");
            assert!(!is_launcher_file(name, true), "{name}, a folder");
        }
        for name in ["re3", "notes.txt", "re2.lua", "spoiler.txt", "x.tmp"] {
            assert!(!is_launcher_file(name, false), "{name}");
        }
    }
}
