// Riot Client provider — detect-only. Riot is NOT installed on the reference
// machine, so nothing here was observed against a real install.
//
// Detection: %ProgramData%\Riot Games\RiotClientInstalls.json exists.
//
// No game rows. An earlier version turned every top-level key of that file
// into a "game", but the one public reader found for it — the `game-scanner`
// crate, src/riotgames/yaml.rs
// (https://docs.rs/crate/game-scanner/1.1.1/source/src/riotgames/yaml.rs) —
// models it as `{ associated_client: map, rc_default: String, rc_live:
// String }`, i.e. its top-level keys are client settings, not products.
// Without a real file to check against, no game list is derived from it.
//
// Client exe: `rc_default` / `rc_live` are only used when the value is an
// existing file named RiotClientServices.exe (checked on disk at runtime);
// otherwise there is no icon and "Open" returns an error. No path is
// hardcoded or guessed.
use super::{Game, LauncherProvider};
use std::path::PathBuf;

pub struct RiotProvider;

/// `rc_default`, then `rc_live`, from RiotClientInstalls.json, kept only if
/// `exists` says the path is a real RiotClientServices.exe.
fn client_exe_from_installs(json: &str, exists: impl Fn(&std::path::Path) -> bool) -> Option<PathBuf> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    ["rc_default", "rc_live"]
        .iter()
        .filter_map(|k| v.get(*k)?.as_str())
        .map(PathBuf::from)
        .find(|p| {
            p.file_name()
                .and_then(|f| f.to_str())
                .is_some_and(|f| f.eq_ignore_ascii_case("RiotClientServices.exe"))
                && exists(p)
        })
}

impl RiotProvider {
    fn installs_json(&self) -> Option<PathBuf> {
        let program_data = std::env::var("ProgramData").ok()?;
        Some(PathBuf::from(program_data).join("Riot Games\\RiotClientInstalls.json"))
    }

    fn client_exe(&self) -> Option<PathBuf> {
        // A path read from a data file any account may be able to create is only
        // trusted on a fixed drive (no UNC, network or removable drive; R11 M1).
        self.registered_exe(|p| super::not_fixed_reason(p).is_none() && p.is_file())
    }

    fn registered_exe(&self, accept: impl Fn(&std::path::Path) -> bool) -> Option<PathBuf> {
        client_exe_from_installs(&super::read_text_capped(self.installs_json()?).ok()?, accept)
    }
}

impl LauncherProvider for RiotProvider {
    fn id(&self) -> &'static str {
        "riot"
    }

    fn display_name(&self) -> &'static str {
        "Riot Client"
    }

    fn detect(&self) -> bool {
        self.installs_json().is_some_and(|p| p.exists())
    }

    /// Launcher detected; installed games are not listed (see file header).
    fn list_games(&self) -> Result<Vec<Game>, String> {
        Ok(Vec::new())
    }

    fn process_names(&self) -> &'static [&'static str] {
        &["RiotClientServices.exe"]
    }

    fn icon_source(&self) -> Option<PathBuf> {
        self.client_exe()
    }

    fn trigger_update(&self, _game_id: &str) -> Result<(), String> {
        // Without a usable exe, take the registered one on any other kind of
        // drive (not opened), so the error says where it is (review R12 L5).
        let exe = self
            .client_exe()
            .or_else(|| self.registered_exe(|p| super::not_fixed_reason(p).is_some()))
            .ok_or("Riot Client executable not found")?;
        // The path comes from a ProgramData file: owner/permission check, no UAC hand-off.
        super::spawn_plantable_exe(&exe)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Shape from the game-scanner struct cited above; values invented.
    const INSTALLS: &str = r#"{"associated_client":{"D:/Riot Games/League of Legends/":"D:/Riot Games/Riot Client/RiotClientServices.exe"},
        "rc_default":"D:/Riot Games/Riot Client/RiotClientServices.exe","rc_live":"D:/Riot Games/Riot Client/RiotClientServices.exe"}"#;

    #[test]
    fn no_game_rows_are_invented_from_the_installs_file() {
        // list_games never reads the file, so it cannot turn keys into games.
        assert!(RiotProvider.list_games().unwrap().is_empty());
    }

    #[test]
    fn client_exe_comes_from_rc_default_only_when_it_exists() {
        assert_eq!(
            client_exe_from_installs(INSTALLS, |_| true),
            Some(PathBuf::from("D:/Riot Games/Riot Client/RiotClientServices.exe"))
        );
        assert_eq!(client_exe_from_installs(INSTALLS, |_| false), None);
    }

    #[test]
    fn client_exe_rejects_other_files_and_bad_json() {
        assert_eq!(client_exe_from_installs(r#"{"rc_default":"C:/x/evil.exe"}"#, |_| true), None);
        assert_eq!(client_exe_from_installs("not json", |_| true), None);
        assert_eq!(client_exe_from_installs("{}", |_| true), None);
    }
}
