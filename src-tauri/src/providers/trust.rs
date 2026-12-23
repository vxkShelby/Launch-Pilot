// Who could have put a program where LaunchPilot found it (review R11 M1).
//
// Three launch targets are not named by an admin-only source: Age of the Ring
// and the Wargaming fallback (a folder in a drive root) and the Riot Client
// (a path in %ProgramData%). Another account on the PC can create such a
// folder, so the exe and its folder are checked before they are started.
//
// Rule: the owner must be the current user, Administrators, SYSTEM or
// TrustedInstaller, and no OTHER single account (or unusual group) may have
// write access. Write access for the broad built-in groups (Everyone,
// Authenticated Users, Users, ...) is accepted on purpose: Windows gives
// "Authenticated Users" modify on every folder made in the root of a data
// drive, and Game Center's own folder grants Everyone full control (both read
// on the reference machine), so refusing it would refuse normal installs. The
// price: in such a folder the check protects nothing. Any account can overwrite
// the exe in place or put a DLL next to it, and it is still started.
use std::path::Path;
use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, GENERIC_ALL, GENERIC_WRITE};
use windows_sys::Win32::Security::Authorization::{ConvertSidToStringSidW, GetNamedSecurityInfoW, SE_FILE_OBJECT};
use windows_sys::Win32::Security::{
    GetAce, GetTokenInformation, TokenUser, ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, DACL_SECURITY_INFORMATION, INHERIT_ONLY_ACE,
    OWNER_SECURITY_INFORMATION, PSID, TOKEN_QUERY, TOKEN_USER,
};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_APPEND_DATA, FILE_DELETE_CHILD, FILE_SHARE_READ, FILE_WRITE_DATA, WRITE_DAC, WRITE_OWNER,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

const EVERYONE: &str = "S-1-1-0";

/// Rights that let the holder replace or change the file or folder.
const WRITE_RIGHTS: u32 =
    FILE_WRITE_DATA | FILE_APPEND_DATA | FILE_DELETE_CHILD | DELETE | WRITE_DAC | WRITE_OWNER | GENERIC_WRITE | GENERIC_ALL;

/// One "allow" entry that applies to the object itself.
#[derive(Debug, PartialEq)]
struct Grant {
    sid: String,
    mask: u32,
}

fn is_admin_or_system(sid: &str) -> bool {
    matches!(
        sid,
        "S-1-5-32-544" // Administrators
            | "S-1-5-18" // SYSTEM
            | "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464" // TrustedInstaller
    )
}

/// Built-in groups that normal installs grant write access to, plus identities
/// that are not another person's account. See the file header.
fn is_tolerated_writer(sid: &str) -> bool {
    matches!(
        sid,
        EVERYONE
            | "S-1-5-11" // Authenticated Users
            | "S-1-5-32-545" // Users
            | "S-1-5-4" // INTERACTIVE
            | "S-1-3-0" // CREATOR OWNER
            | "S-1-3-4" // OWNER RIGHTS (the owner is checked on its own)
    ) || sid.starts_with("S-1-15-") // app packages / capabilities
        || sid.starts_with("S-1-5-80-") // Windows services, installed by an administrator
}

/// The decision, on plain values so it can be tested without files.
fn check(owner: &str, grants: &[Grant], me: &str) -> Result<(), &'static str> {
    let trusted = |sid: &str| sid == me || is_admin_or_system(sid);
    if !trusted(owner) {
        return Err("is not owned by your account, the administrators or Windows");
    }
    if grants
        .iter()
        .any(|g| g.mask & WRITE_RIGHTS != 0 && !trusted(&g.sid) && !is_tolerated_writer(&g.sid))
    {
        return Err("can be changed by another account");
    }
    Ok(())
}

/// Err (a message for the user) unless `exe` and its folder pass `check`.
/// The returned handle shares reading only: while it is held, nobody can
/// overwrite, rename or delete the exe, so keep it until the start.
pub(super) fn check_exe(exe: &Path) -> Result<std::fs::File, String> {
    use std::os::windows::fs::OpenOptionsExt;
    let file = exe.file_name().unwrap_or_default().to_string_lossy();
    let refuse = |why: &str| format!("{file} was not started: {why}. If you trust it, start it yourself from its folder");
    let me = current_user_sid().ok_or_else(|| refuse("your Windows account could not be read"))?;
    let folder = exe.parent().ok_or_else(|| refuse("it has no folder"))?;
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(exe)
        .map_err(|_| refuse("the file could not be opened to check it (missing, or in use by another program)"))?;
    for (path, what) in [(exe, "the file"), (folder, "its folder")] {
        let (owner, grants) = read_acl(path).ok_or_else(|| refuse(&format!("the owner and permissions of {what} could not be read")))?;
        check(&owner, &grants, &me).map_err(|why| refuse(&format!("{what} {why}")))?;
    }
    Ok(held)
}

/// Owner SID and allow entries of a file or folder. None if anything cannot
/// be read or understood. Deny entries are skipped, which can only make the
/// result stricter.
fn read_acl(path: &Path) -> Option<(String, Vec<Grant>)> {
    use std::os::windows::ffi::OsStrExt;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let mut owner: PSID = std::ptr::null_mut();
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let mut descriptor = std::ptr::null_mut();
    // SAFETY: `wide` is NUL-terminated; the out pointers are valid for the
    // call, and the unused group/SACL outputs may be null.
    let code = unsafe {
        GetNamedSecurityInfoW(
            wide.as_ptr(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            std::ptr::null_mut(),
            &mut dacl,
            std::ptr::null_mut(),
            &mut descriptor,
        )
    };
    if code != 0 {
        return None;
    }
    // SAFETY: on success `owner` and `dacl` point into `descriptor`, which is
    // freed only after both were copied out.
    unsafe {
        let result = sid_string(owner).zip(grants(dacl));
        LocalFree(descriptor);
        result
    }
}

/// SAFETY: `dacl` must be null or point to a valid ACL.
unsafe fn grants(dacl: *const ACL) -> Option<Vec<Grant>> {
    if dacl.is_null() {
        // No DACL at all means full access for everyone.
        return Some(vec![Grant {
            sid: EVERYONE.into(),
            mask: GENERIC_ALL,
        }]);
    }
    let mut out = Vec::new();
    for i in 0..u32::from((*dacl).AceCount) {
        let mut ace = std::ptr::null_mut();
        if GetAce(dacl, i, &mut ace) == 0 {
            return None;
        }
        let header = &*ace.cast::<ACE_HEADER>();
        if u32::from(header.AceFlags) & INHERIT_ONLY_ACE != 0 {
            continue; // applies to children only; the exe is checked itself
        }
        match header.AceType {
            // ACCESS_ALLOWED / ACCESS_ALLOWED_CALLBACK: same leading layout.
            0 | 9 => {
                let allowed = ace.cast::<ACCESS_ALLOWED_ACE>();
                let sid = std::ptr::addr_of_mut!((*allowed).SidStart);
                out.push(Grant {
                    sid: sid_string(sid.cast())?,
                    mask: (*allowed).Mask,
                });
            }
            1 | 10 => {} // ACCESS_DENIED / ACCESS_DENIED_CALLBACK
            _ => return None,
        }
    }
    Some(out)
}

/// `S-1-5-...` text of a SID. SAFETY: `sid` must be null or point to a valid SID.
unsafe fn sid_string(sid: PSID) -> Option<String> {
    let mut text = std::ptr::null_mut();
    if sid.is_null() || ConvertSidToStringSidW(sid, &mut text) == 0 {
        return None;
    }
    let len = (0..).take_while(|&i| *text.add(i) != 0).count();
    let out = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
    LocalFree(text.cast());
    Some(out)
}

fn current_user_sid() -> Option<String> {
    // SAFETY: the pseudo handle needs no closing; the token handle is closed
    // before returning. `buffer` is aligned for TOKEN_USER, its size in bytes
    // is passed along, and the SID inside it is copied while it is alive.
    unsafe {
        let mut token = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return None;
        }
        let mut buffer = [0u64; 32]; // TOKEN_USER + the longest SID (68 bytes)
        let mut needed = 0;
        let size = std::mem::size_of_val(&buffer) as u32;
        let ok = GetTokenInformation(token, TokenUser, buffer.as_mut_ptr().cast(), size, &mut needed);
        CloseHandle(token);
        if ok == 0 {
            return None;
        }
        sid_string((*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: &str = "S-1-5-21-1-2-3-1001";
    const OTHER: &str = "S-1-5-21-1-2-3-1002";
    const ADMINS: &str = "S-1-5-32-544";
    const SYSTEM: &str = "S-1-5-18";
    const AUTH_USERS: &str = "S-1-5-11";
    const USERS: &str = "S-1-5-32-545";
    const FULL: u32 = 0x1f01ff;
    const MODIFY: u32 = 0x1301bf;
    const READ: u32 = 0x1200a9;

    fn verdict(owner: &str, grants: &[(&str, u32)]) -> Result<(), &'static str> {
        let grants: Vec<Grant> = grants
            .iter()
            .map(|(s, m)| Grant {
                sid: s.to_string(),
                mask: *m,
            })
            .collect();
        check(owner, &grants, ME)
    }

    /// The access lists read (icacls / Get-Acl) on the reference machine.
    #[test]
    fn real_installs_on_a_default_data_drive_are_accepted() {
        let data_drive = [(ADMINS, FULL), (SYSTEM, FULL), (AUTH_USERS, MODIFY), (USERS, READ)];
        assert_eq!(verdict(ADMINS, &data_drive), Ok(())); // <data drive>:\AgeoftheRing
        let mut game_center = data_drive.to_vec();
        game_center.push((EVERYONE, FULL));
        assert_eq!(verdict(ME, &game_center), Ok(())); // <data drive>:\Wargaming.net\GameCenter
    }

    #[test]
    fn a_file_another_account_created_is_refused() {
        for owner in [OTHER, EVERYONE, USERS, AUTH_USERS, "S-1-5-32-546", ""] {
            assert!(verdict(owner, &[(ADMINS, FULL)]).unwrap_err().contains("not owned"), "{owner:?}");
        }
        for owner in [ME, ADMINS, SYSTEM, "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464"] {
            assert_eq!(verdict(owner, &[]), Ok(()), "{owner}");
        }
        // Another service account is not TrustedInstaller.
        assert!(verdict("S-1-5-80-1-2-3-4-5", &[]).is_err());
    }

    #[test]
    fn write_access_for_another_account_is_refused_but_read_is_fine() {
        for mask in [
            FULL,
            MODIFY,
            FILE_WRITE_DATA,
            FILE_APPEND_DATA,
            FILE_DELETE_CHILD,
            DELETE,
            WRITE_DAC,
            WRITE_OWNER,
            GENERIC_WRITE,
            GENERIC_ALL,
        ] {
            assert!(
                verdict(ME, &[(OTHER, mask)]).unwrap_err().contains("changed by another"),
                "{mask:#x}"
            );
        }
        assert!(verdict(ME, &[("S-1-5-32-546", MODIFY)]).is_err()); // Guests
        assert_eq!(verdict(ME, &[(OTHER, READ), (ME, FULL)]), Ok(()));
    }

    /// Real files and ACLs, on a folder this test creates (the machine's temp
    /// folder may itself carry extra grants, so inheritance is cut first).
    #[test]
    fn check_exe_reads_the_real_access_list() {
        let dir = std::env::temp_dir().join(format!("launchpilot_test_trust_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("Tool.exe");
        // A copy of a small Windows console program, so it can really be started.
        let system32 = std::path::PathBuf::from(std::env::var("SystemRoot").unwrap()).join("System32");
        std::fs::copy(system32.join("hostname.exe"), &exe).unwrap();
        let check_exe = |path: &Path| super::check_exe(path).map(drop);
        let icacls = |target: &Path, args: &[&str]| {
            let run = std::process::Command::new(system32.join("icacls.exe"))
                .arg(target)
                .args(args)
                .output()
                .unwrap();
            assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stdout));
        };
        let me = current_user_sid().unwrap();
        icacls(&dir, &["/inheritance:r", "/grant:r", &format!("*{me}:(OI)(CI)F")]);
        let own = check_exe(&exe);
        // Held handle: the exe cannot be changed, but it still starts.
        let held = super::check_exe(&exe);
        let overwrite = std::fs::OpenOptions::new().write(true).open(&exe).is_err();
        let rename = std::fs::rename(&exe, dir.join("Other.exe")).is_err();
        let delete = std::fs::remove_file(&exe).is_err();
        let started = std::process::Command::new(&exe).stdout(std::process::Stdio::null()).status();
        drop(held);
        icacls(&dir, &["/grant", "*S-1-5-11:(OI)(CI)M"]);
        let broad = check_exe(&exe);
        icacls(&exe, &["/grant", "*S-1-5-32-546:M"]); // Guests, on the file only
        let file_open = check_exe(&exe);
        icacls(&exe, &["/remove", "*S-1-5-32-546"]);
        icacls(&dir, &["/grant", "*S-1-5-32-546:M"]); // on the folder only
        let folder_open = check_exe(&exe);
        let missing = check_exe(&dir.join("Missing.exe"));
        std::fs::remove_dir_all(&dir).unwrap();

        assert!(me.starts_with("S-1-5-"), "{me}");
        assert_eq!(own, Ok(()));
        assert!(overwrite && rename && delete, "{overwrite} {rename} {delete}");
        assert!(started.unwrap().success());
        assert_eq!(broad, Ok(()));
        let err = file_open.unwrap_err();
        assert!(err.starts_with("Tool.exe was not started: the file can be changed"), "{err}");
        let err = folder_open.unwrap_err();
        assert!(err.starts_with("Tool.exe was not started: its folder can be changed"), "{err}");
        assert!(missing.unwrap_err().contains("could not be opened"));
    }
}
