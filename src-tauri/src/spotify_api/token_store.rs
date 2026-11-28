//! `token.json` in the data folder (SPEC §3, step 5): the refresh token and
//! the date of the initial authorization, nothing else.
//!
//! - unix: file `0600`, folder `0700`, checked and tightened at startup;
//! - macOS: excluded from Time Machine (`NSURLIsExcludedFromBackupKey`);
//! - Windows: the content is encrypted with DPAPI (user scope);
//! - atomic write: temporary file, then rename.

use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use tracing::warn;

pub const TOKEN_FILE: &str = "token.json";
const TMP_FILE: &str = "token.json.tmp";

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredToken {
    pub refresh_token: String,
    /// Unix time (seconds) of the initial authorization: the start of the
    /// 6-month limit, unchanged by refreshes.
    pub authorized_at: i64,
}

impl StoredToken {
    pub fn authorized_at(&self) -> OffsetDateTime {
        // An out-of-range value reads as long expired: the user reconnects.
        OffsetDateTime::from_unix_timestamp(self.authorized_at).unwrap_or(OffsetDateTime::UNIX_EPOCH)
    }
}

impl fmt::Debug for StoredToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StoredToken")
            .field("refresh_token", &"<redacted>")
            .field("authorized_at", &self.authorized_at)
            .finish()
    }
}

/// What [`TokenStore::secure`] had to fix (unix modes before the fix).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Tightened {
    pub dir_mode: Option<u32>,
    pub file_mode: Option<u32>,
}

pub struct TokenStore {
    dir: PathBuf,
}

impl TokenStore {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    pub fn path(&self) -> PathBuf {
        self.dir.join(TOKEN_FILE)
    }

    /// `None` when there is no file. An unreadable or undecryptable file
    /// (copied from another machine, say) is an error.
    pub fn load(&self) -> io::Result<Option<StoredToken>> {
        let bytes = match fs::read(self.path()) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let json = decrypt(&bytes)?;
        let token: StoredToken = serde_json::from_slice(&json).map_err(|e| {
            // Not serde_json's message, which may quote a value.
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("invalid {TOKEN_FILE} ({:?} error at line {})", e.classify(), e.line()),
            )
        })?;
        if token.refresh_token.is_empty() {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "empty refresh_token"));
        }
        Ok(Some(token))
    }

    /// Writes the file atomically, readable by its owner only.
    pub fn save(&self, token: &StoredToken) -> io::Result<()> {
        if let Some(mode) = crate::config::prepare_data_dir(&self.dir)? {
            warn!("data folder permissions were {mode:o}, restricted to 700");
        }
        let json = serde_json::to_vec_pretty(token).map_err(io::Error::other)?;
        let bytes = encrypt(&json)?;
        let tmp = self.dir.join(TMP_FILE);
        // A leftover from a crash may have other permissions: start afresh.
        let _ = fs::remove_file(&tmp);
        let written = (|| {
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            let mut file = options.open(&tmp)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
            drop(file);
            // Set on the temporary file: the attribute moves with it.
            exclude_from_backup(&tmp);
            fs::rename(&tmp, self.path())
        })();
        if written.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        written
    }

    /// Deletes the file (logout, or `invalid_grant`). Returns whether there
    /// was one.
    pub fn delete(&self) -> io::Result<bool> {
        match fs::remove_file(self.path()) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// Startup check (SPEC §3): on unix, tightens the folder to `0700` and
    /// the file to `0600` when they are more open, with a warning in the log;
    /// on macOS, makes sure the file is excluded from Time Machine.
    pub fn secure(&self) -> Tightened {
        #[cfg(unix)]
        let tightened = Tightened {
            dir_mode: restrict(&self.dir, 0o700, "data folder"),
            file_mode: restrict(&self.path(), 0o600, TOKEN_FILE),
        };
        #[cfg(not(unix))]
        let tightened = Tightened::default();
        if self.path().is_file() {
            exclude_from_backup(&self.path());
        }
        tightened
    }
}

/// Sets `mode` if `path` exists with group or other permissions. Returns the
/// previous mode when it changed.
#[cfg(unix)]
fn restrict(path: &Path, mode: u32, what: &str) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt;

    let current = fs::metadata(path).ok()?.permissions().mode() & 0o777;
    if current & 0o077 == 0 {
        return None;
    }
    match fs::set_permissions(path, fs::Permissions::from_mode(mode)) {
        Ok(()) => {
            warn!("{what} permissions were {current:o}, restricted to {mode:o}");
            Some(current)
        }
        Err(e) => {
            warn!("{what} permissions are {current:o} and cannot be restricted: {e}");
            None
        }
    }
}

/// Marks `path` as excluded from Time Machine backups. A failure is logged:
/// the token stays usable.
#[cfg(target_os = "macos")]
fn exclude_from_backup(path: &Path) {
    use objc2::runtime::AnyObject;
    use objc2_foundation::{NSNumber, NSString, NSURLIsExcludedFromBackupKey, NSURL};

    let Some(text) = path.to_str() else {
        warn!("cannot exclude {} from backups: path is not UTF-8", path.display());
        return;
    };
    let result = objc2::rc::autoreleasepool(|_| {
        let url = NSURL::fileURLWithPath(&NSString::from_str(text));
        let yes = NSNumber::numberWithBool(true);
        let value: &AnyObject = &yes;
        // SAFETY: the key's documented value type is a boolean NSNumber.
        unsafe { url.setResourceValue_forKey_error(Some(value), NSURLIsExcludedFromBackupKey) }
            .map_err(|e| e.localizedDescription().to_string())
    });
    if let Err(e) = result {
        warn!("cannot exclude {} from backups: {e}", path.display());
    }
}

/// Whether `path` is excluded from Time Machine; `None` if it cannot be read.
#[cfg(target_os = "macos")]
pub fn is_excluded_from_backup(path: &Path) -> Option<bool> {
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2_foundation::{NSNumber, NSString, NSURLIsExcludedFromBackupKey, NSURL};

    objc2::rc::autoreleasepool(|_| {
        let url = NSURL::fileURLWithPath(&NSString::from_str(path.to_str()?));
        let mut value: Option<Retained<AnyObject>> = None;
        // SAFETY: `value` receives an object or nil, as the method expects.
        unsafe { url.getResourceValue_forKey_error(&mut value, NSURLIsExcludedFromBackupKey) }.ok()?;
        Some(value.and_then(|v| v.downcast::<NSNumber>().ok()).is_some_and(|n| n.boolValue()))
    })
}

#[cfg(not(target_os = "macos"))]
fn exclude_from_backup(_path: &Path) {}

#[cfg(not(windows))]
fn encrypt(json: &[u8]) -> io::Result<Vec<u8>> {
    Ok(json.to_vec())
}

#[cfg(not(windows))]
fn decrypt(bytes: &[u8]) -> io::Result<Vec<u8>> {
    Ok(bytes.to_vec())
}

#[cfg(windows)]
fn encrypt(json: &[u8]) -> io::Result<Vec<u8>> {
    dpapi::protect(json)
}

#[cfg(windows)]
fn decrypt(bytes: &[u8]) -> io::Result<Vec<u8>> {
    dpapi::unprotect(bytes)
}

/// DPAPI, user scope: only this Windows account on this machine can decrypt.
/// Compiled by the Windows CI only (no Windows target on the dev Mac).
#[cfg(windows)]
mod dpapi {
    use std::io;

    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    pub fn protect(data: &[u8]) -> io::Result<Vec<u8>> {
        let input = blob(data)?;
        let mut output = CRYPT_INTEGER_BLOB::default();
        // SAFETY: `input` borrows `data` for the call; `output` is allocated
        // by the system and freed by `take`.
        unsafe {
            CryptProtectData(
                &input,
                PCWSTR::null(),
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        }
        .map_err(|e| io::Error::other(format!("CryptProtectData: {}", e.message())))?;
        Ok(unsafe { take(output) })
    }

    pub fn unprotect(data: &[u8]) -> io::Result<Vec<u8>> {
        let input = blob(data)?;
        let mut output = CRYPT_INTEGER_BLOB::default();
        // SAFETY: as in `protect`.
        unsafe {
            CryptUnprotectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut output)
        }
        .map_err(|e| {
            io::Error::new(io::ErrorKind::InvalidData, format!("CryptUnprotectData: {}", e.message()))
        })?;
        Ok(unsafe { take(output) })
    }

    fn blob(data: &[u8]) -> io::Result<CRYPT_INTEGER_BLOB> {
        Ok(CRYPT_INTEGER_BLOB {
            cbData: u32::try_from(data.len()).map_err(|_| io::Error::other("data too large"))?,
            // DPAPI only reads the input.
            pbData: data.as_ptr().cast_mut(),
        })
    }

    /// Copies a DPAPI output blob, then frees it with `LocalFree` as the API
    /// requires.
    ///
    /// # Safety
    /// `blob` must come from a successful `CryptProtectData` or
    /// `CryptUnprotectData` call and not be used afterwards.
    unsafe fn take(blob: CRYPT_INTEGER_BLOB) -> Vec<u8> {
        if blob.pbData.is_null() {
            return Vec::new();
        }
        let bytes = unsafe { std::slice::from_raw_parts(blob.pbData, blob.cbData as usize) }.to_vec();
        unsafe { LocalFree(Some(HLOCAL(blob.pbData.cast()))) };
        bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    fn token(refresh: &str) -> StoredToken {
        StoredToken {
            refresh_token: refresh.into(),
            authorized_at: 1_795_000_000,
        }
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn round_trip_and_delete() {
        let dir = TempDir::new();
        let store = TokenStore::new(dir.path().join("SCVC"));
        assert_eq!(store.load().unwrap(), None);
        assert!(!store.delete().unwrap());

        store.save(&token("rt-1")).unwrap();
        assert_eq!(store.load().unwrap(), Some(token("rt-1")));
        // Replaced in place, no temporary file left.
        store.save(&token("rt-2")).unwrap();
        assert_eq!(store.load().unwrap(), Some(token("rt-2")));
        assert_eq!(names(&dir.path().join("SCVC")), [TOKEN_FILE]);

        assert!(store.delete().unwrap());
        assert_eq!(store.load().unwrap(), None);
    }

    #[cfg(not(windows))]
    #[test]
    fn file_holds_only_the_refresh_token_and_the_date() {
        let dir = TempDir::new();
        let store = TokenStore::new(dir.path().to_owned());
        store.save(&token("rt")).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&fs::read(store.path()).unwrap()).unwrap();
        assert_eq!(value, serde_json::json!({"refresh_token": "rt", "authorized_at": 1_795_000_000}));
    }

    #[test]
    fn stale_temporary_file_is_replaced() {
        let dir = TempDir::new();
        fs::write(dir.path().join(TMP_FILE), "garbage").unwrap();
        let store = TokenStore::new(dir.path().to_owned());
        store.save(&token("rt")).unwrap();
        assert_eq!(names(dir.path()), [TOKEN_FILE]);
        assert_eq!(store.load().unwrap(), Some(token("rt")));
    }

    #[test]
    fn failed_write_keeps_the_old_file() {
        let dir = TempDir::new();
        let store = TokenStore::new(dir.path().to_owned());
        store.save(&token("old")).unwrap();
        // The rename target is now a non-empty folder: the rename fails.
        fs::remove_file(store.path()).unwrap();
        fs::create_dir(store.path()).unwrap();
        fs::write(store.path().join("x"), "").unwrap();
        assert!(store.save(&token("new")).is_err());
        assert!(!dir.path().join(TMP_FILE).exists());
    }

    #[test]
    fn corrupt_file_is_an_error() {
        let dir = TempDir::new();
        let store = TokenStore::new(dir.path().to_owned());
        for bad in [&b"{not json"[..], br#"{"refresh_token":"SECRET"}"#, br#"{"refresh_token":"","authorized_at":1}"#] {
            fs::write(store.path(), bad).unwrap();
            let err = store.load().unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidData);
            assert!(!err.to_string().contains("SECRET"), "{err}");
        }
    }

    #[test]
    fn debug_never_shows_the_token() {
        assert!(!format!("{:?}", token("SECRET")).contains("SECRET"));
    }

    #[test]
    fn authorized_at_out_of_range_reads_as_expired() {
        let mut t = token("rt");
        assert_eq!(t.authorized_at().unix_timestamp(), 1_795_000_000);
        t.authorized_at = i64::MAX;
        assert_eq!(t.authorized_at(), OffsetDateTime::UNIX_EPOCH);
    }

    #[cfg(unix)]
    fn mode(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[cfg(unix)]
    #[test]
    fn file_is_0600_in_a_0700_folder() {
        let root = TempDir::new();
        let dir = root.path().join("SCVC");
        let store = TokenStore::new(dir.clone());
        store.save(&token("rt")).unwrap();
        assert_eq!(mode(&dir), 0o700);
        assert_eq!(mode(&store.path()), 0o600);

        // An open folder is tightened by the next save.
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        store.save(&token("rt2")).unwrap();
        assert_eq!(mode(&dir), 0o700);
        assert_eq!(mode(&store.path()), 0o600);
    }

    #[cfg(unix)]
    #[test]
    fn startup_check_tightens_wider_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let root = TempDir::new();
        let dir = root.path().join("SCVC");
        let store = TokenStore::new(dir.clone());

        // Nothing there yet: nothing to do.
        assert_eq!(store.secure(), Tightened::default());

        store.save(&token("rt")).unwrap();
        assert_eq!(store.secure(), Tightened::default());

        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        fs::set_permissions(store.path(), fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(
            store.secure(),
            Tightened {
                dir_mode: Some(0o755),
                file_mode: Some(0o644),
            }
        );
        assert_eq!(mode(&dir), 0o700);
        assert_eq!(mode(&store.path()), 0o600);
        assert_eq!(store.secure(), Tightened::default());

        // Group-only bits count too.
        fs::set_permissions(store.path(), fs::Permissions::from_mode(0o640)).unwrap();
        assert_eq!(store.secure().file_mode, Some(0o640));
        assert_eq!(mode(&store.path()), 0o600);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn file_is_excluded_from_time_machine() {
        let dir = TempDir::new();
        let store = TokenStore::new(dir.path().to_owned());
        store.save(&token("rt")).unwrap();
        assert_eq!(is_excluded_from_backup(&store.path()), Some(true));

        // A file written by hand gets the exclusion at the startup check.
        store.delete().unwrap();
        fs::write(store.path(), serde_json::to_vec(&token("rt")).unwrap()).unwrap();
        assert_eq!(is_excluded_from_backup(&store.path()), Some(false));
        store.secure();
        assert_eq!(is_excluded_from_backup(&store.path()), Some(true));
    }
}
