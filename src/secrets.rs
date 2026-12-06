//! Saved passwords. On Windows they are encrypted with the Data Protection API
//! (DPAPI), so only the current Windows user can decrypt them. On macOS and
//! Linux they are encrypted (AES-256-GCM) with a random key kept in the login
//! keychain (macOS) or the Secret Service (Linux: GNOME Keyring, KWallet);
//! without a keyring, the key is kept in a file only the user can read.

use base64::Engine;
use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::util::{data_dir, write_atomic};

/// Encrypt `data` with DPAPI for the current Windows user. `CRYPTPROTECT_UI_FORBIDDEN` makes it fail
/// instead of showing a prompt. `None` when DPAPI refuses.
#[cfg(windows)]
fn protect(data: &[u8]) -> Option<Vec<u8>> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };
    unsafe {
        let input = CRYPT_INTEGER_BLOB {
            cbData: data.len() as u32,
            pbData: data.as_ptr() as *mut u8,
        };
        let mut output = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: std::ptr::null_mut(),
        };
        let ok = CryptProtectData(
            &input,
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        );
        if ok == 0 || output.pbData.is_null() {
            return None;
        }
        let out = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        LocalFree(output.pbData as _);
        Some(out)
    }
}

/// Decrypt a blob from [`protect`]. `None` for a blob made by another Windows user or machine.
#[cfg(windows)]
fn unprotect(data: &[u8]) -> Option<Vec<u8>> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };
    unsafe {
        let input = CRYPT_INTEGER_BLOB {
            cbData: data.len() as u32,
            pbData: data.as_ptr() as *mut u8,
        };
        let mut output = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: std::ptr::null_mut(),
        };
        let ok = CryptUnprotectData(
            &input,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        );
        if ok == 0 || output.pbData.is_null() {
            return None;
        }
        let out = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        LocalFree(output.pbData as _);
        Some(out)
    }
}

#[cfg(not(windows))]
use vault::{protect, unprotect};

/// How saved passwords are protected (shown when offering to save one).
pub const PROTECTION_NOTE: &str = if cfg!(windows) {
    "It is encrypted with your Windows account, so only you can use it on this PC."
} else if cfg!(target_os = "macos") {
    "It is encrypted with a key kept in your login keychain."
} else {
    "It is encrypted with a key kept in your keyring (without one, in a file only you can read)."
};

/// AES-256-GCM encryption for macOS and Linux. The key lives in the system keyring when there is one,
/// otherwise in a key file; each blob records which, so a password saved while the keyring was down
/// still opens later.
#[cfg(not(windows))]
mod vault {
    use parking_lot::Mutex;
    use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM, NONCE_LEN};
    use ring::rand::{SecureRandom, SystemRandom};

    /// A raw AES-256 key.
    pub(super) type Key = [u8; 32];

    /// Blob prefixes: which key encrypted it.
    const IN_KEYRING: &[u8; 4] = b"RX1K";
    const IN_FILE: &[u8; 4] = b"RX1F";

    /// A key store, once asked.
    #[derive(Clone, Copy)]
    enum State {
        /// Not asked yet in this run.
        Unknown,
        /// The store works but holds no key.
        Missing,
        /// The store failed, is locked or was denied; it is not asked again in this run.
        Unavailable,
        Key(Key),
    }

    struct Store {
        state: Mutex<State>,
        /// `Ok(None)`: the store works but holds no key yet.
        load: fn() -> Result<Option<Key>, ()>,
        save: fn(&Key) -> bool,
    }

    static KEYRING: Store = Store { state: Mutex::new(State::Unknown), load: super::keyring::load, save: super::keyring::save };
    static FILE: Store = Store { state: Mutex::new(State::Unknown), load: key_file::load, save: key_file::save };

    impl Store {
        /// The key, created first when `create` and the store has none.
        fn key(&self, create: bool) -> Option<Key> {
            let mut state = self.state.lock();
            if let State::Unknown = *state {
                *state = match (self.load)() {
                    Ok(Some(key)) => State::Key(key),
                    Ok(None) => State::Missing,
                    Err(()) => State::Unavailable,
                };
            }
            match *state {
                State::Key(key) => Some(key),
                State::Missing if create => {
                    let key = random::<32>()?;
                    let saved = (self.save)(&key);
                    *state = if saved { State::Key(key) } else { State::Unavailable };
                    saved.then_some(key)
                }
                _ => None,
            }
        }
    }

    fn random<const N: usize>() -> Option<[u8; N]> {
        let mut out = [0u8; N];
        SystemRandom::new().fill(&mut out).ok()?;
        Some(out)
    }

    /// Encrypt `data` with the keyring key, creating it on first use, or with the key file when there
    /// is no usable keyring. `None` when neither store can hold a key.
    pub fn protect(data: &[u8]) -> Option<Vec<u8>> {
        let (tag, key) = match KEYRING.key(true) {
            Some(key) => (IN_KEYRING, key),
            None => (IN_FILE, FILE.key(true)?),
        };
        seal(tag, &key, data)
    }

    /// Decrypt a blob from [`protect`] with the key its prefix names. Never creates a key: `None` when
    /// that key is gone or the blob was tampered with.
    pub fn unprotect(blob: &[u8]) -> Option<Vec<u8>> {
        let (tag, rest) = blob.split_at_checked(4)?;
        let (tag, key) = if tag == IN_KEYRING {
            (IN_KEYRING, KEYRING.key(false)?)
        } else if tag == IN_FILE {
            (IN_FILE, FILE.key(false)?)
        } else {
            return None;
        };
        open(tag, &key, rest)
    }

    /// `tag | nonce | ciphertext+tag`; the prefix is authenticated too.
    pub(super) fn seal(tag: &[u8; 4], key: &Key, data: &[u8]) -> Option<Vec<u8>> {
        let key = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, key).ok()?);
        let nonce = random::<NONCE_LEN>()?;
        let mut sealed = data.to_vec();
        key.seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::from(tag), &mut sealed).ok()?;
        Some([&tag[..], &nonce, &sealed].concat())
    }

    /// Reverse [`seal`]: `rest` is the blob after its 4-byte prefix. `None` if authentication fails.
    pub(super) fn open(tag: &[u8; 4], key: &Key, rest: &[u8]) -> Option<Vec<u8>> {
        let (nonce, sealed) = rest.split_at_checked(NONCE_LEN)?;
        let key = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, key).ok()?);
        let mut buf = sealed.to_vec();
        let nonce = Nonce::try_assume_unique_for_key(nonce).ok()?;
        Some(key.open_in_place(nonce, Aad::from(tag), &mut buf).ok()?.to_vec())
    }

    /// The fallback: a key file only the user can read.
    mod key_file {
        use super::Key;
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;

        fn path() -> std::path::PathBuf {
            crate::util::data_dir().join("secret.key")
        }

        /// `Ok(None)` when there is no key file yet; `Err` when it cannot be read or has the wrong size.
        pub fn load() -> Result<Option<Key>, ()> {
            match std::fs::read(path()) {
                Ok(bytes) => Key::try_from(bytes.as_slice()).map(Some).map_err(|_| ()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(_) => Err(()),
            }
        }

        /// Create the key file with mode 0600. `create_new` refuses to overwrite an existing file, so a
        /// key that could not be read is never replaced (its passwords stay recoverable).
        pub fn save(key: &Key) -> bool {
            let path = path();
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)
                .and_then(|mut f| f.write_all(key))
                .is_ok()
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn sealed_blobs_open_with_their_key_only() {
            let key = random::<32>().unwrap();
            let blob = seal(IN_FILE, &key, "pässword".as_bytes()).unwrap();
            assert!(blob.starts_with(IN_FILE));
            assert_eq!(open(IN_FILE, &key, &blob[4..]).unwrap(), "pässword".as_bytes());
            assert_ne!(seal(IN_FILE, &key, b"x").unwrap(), seal(IN_FILE, &key, b"x").unwrap(), "fresh nonce");
            assert!(open(IN_KEYRING, &key, &blob[4..]).is_none(), "the prefix is authenticated");
            assert!(open(IN_FILE, &random::<32>().unwrap(), &blob[4..]).is_none());
            let mut tampered = blob.clone();
            *tampered.last_mut().unwrap() ^= 1;
            assert!(open(IN_FILE, &key, &tampered[4..]).is_none());
        }

        /// The real key store: the login keychain or Secret Service (where the key
        /// stays, as the app would create it), else a key file in a temp folder.
        /// `cargo test system_key_store -- --ignored --nocapture`
        #[test]
        #[ignore]
        fn system_key_store_roundtrip() {
            let home = std::env::temp_dir().join(format!("rustxterm-secrets-{}", std::process::id()));
            // SAFETY: an ignored test, run on its own.
            unsafe { std::env::set_var("RUSTXTERM_HOME", &home) };
            let start = std::time::Instant::now();
            let found = KEYRING.key(false).is_some();
            let blob = protect(b"secret").expect("no key store");
            let store = if blob.starts_with(IN_KEYRING) { "keyring" } else { "key file" };
            println!("keyring had a key: {found}; encrypted with the {store} key in {:?}", start.elapsed());
            assert_eq!(unprotect(&blob).unwrap(), b"secret");
            let _ = std::fs::remove_dir_all(&home);
        }
    }
}

/// macOS: the key is a generic password in the login keychain.
#[cfg(target_os = "macos")]
mod keyring {
    use super::vault::Key;
    use security_framework::passwords::{get_generic_password, set_generic_password};

    const SERVICE: &str = "RustXterm";
    const ACCOUNT: &str = "saved-passwords-key";
    /// `errSecItemNotFound`
    const ITEM_NOT_FOUND: i32 = -25300;

    /// `Ok(None)` when the keychain has no key yet.
    pub fn load() -> Result<Option<Key>, ()> {
        match get_generic_password(SERVICE, ACCOUNT) {
            Ok(bytes) => Key::try_from(bytes.as_slice()).map(Some).map_err(|_| ()),
            Err(e) if e.code() == ITEM_NOT_FOUND => Ok(None),
            // Denied or locked: never replace a key we could not read.
            Err(_) => Err(()),
        }
    }

    /// Store the key as the app's generic password; `false` if the keychain refuses.
    pub fn save(key: &Key) -> bool {
        set_generic_password(SERVICE, ACCOUNT, key).is_ok()
    }
}

/// Linux and BSD: the key is an item in the Secret Service (GNOME Keyring,
/// KWallet, KeePassXC).
#[cfg(all(unix, not(target_os = "macos")))]
mod keyring {
    use super::vault::Key;
    use std::future::Future;
    use std::time::Duration;

    const ATTRIBUTES: [(&str, &str); 2] = [("application", "rustxterm"), ("purpose", "saved-passwords-key")];

    /// Runs on a thread of its own: callers may already be inside a tokio runtime.
    /// The keyring may ask the user to unlock it, hence the long timeout.
    fn run<T, F>(job: impl FnOnce() -> F + Send + 'static) -> Result<T, ()>
    where
        T: Send + 'static,
        F: Future<Output = oo7::Result<T>>,
    {
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_| ())?;
            // The timer must be created inside the runtime.
            match runtime.block_on(async { tokio::time::timeout(Duration::from_secs(90), job()).await }) {
                Ok(Ok(value)) => Ok(value),
                _ => Err(()),
            }
        })
        .join()
        .unwrap_or(Err(()))
    }

    /// The first item with our attributes that holds a 32-byte secret, unlocking it if needed.
    /// `Ok(None)` when there is none; `Err` when there is no Secret Service, the user refused to
    /// unlock it, or it timed out.
    pub fn load() -> Result<Option<Key>, ()> {
        run(|| async {
            let keyring = oo7::Keyring::new().await?;
            for item in keyring.search_items(&ATTRIBUTES).await? {
                if item.is_locked().await? {
                    item.unlock().await?;
                }
                if let Ok(key) = Key::try_from(item.secret().await?.as_bytes()) {
                    return Ok(Some(key));
                }
            }
            Ok(None)
        })
    }

    /// Add the key as a new item (`replace: false`) in the default collection.
    pub fn save(key: &Key) -> bool {
        let key = key.to_vec();
        run(move || async move {
            let keyring = oo7::Keyring::new().await?;
            keyring.create_item("RustXterm saved passwords", &ATTRIBUTES, key, false).await
        })
        .is_ok()
    }
}

/// The name a saved password is stored under: `kind:user@host:port`, where `kind` is the protocol
/// (`ssh`, `ftp`, `s3`; for S3 the user is the access key ID).
pub fn credential_key(kind: &str, user: &str, host: &str, port: u16) -> String {
    format!("{kind}:{user}@{host}:{port}")
}

/// `passwords.toml` in the data directory: a flat table of credential key to base64-encoded blob.
fn store_path() -> PathBuf {
    data_dir().join("passwords.toml")
}

/// Serializes the read-modify-write cycles on the password file across backend threads.
static LOCK: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

fn load_map() -> BTreeMap<String, String> {
    std::fs::read_to_string(store_path())
        .ok()
        .and_then(|t| toml::from_str(&t).ok())
        .unwrap_or_default()
}

fn save_map(map: &BTreeMap<String, String>) -> anyhow::Result<()> {
    let text = toml::to_string(map)?;
    write_atomic(&store_path(), text.as_bytes())?;
    Ok(())
}

/// The saved password for `key`, or `None` when there is none or it can no longer be decrypted
/// (another user, a lost keyring key).
pub fn get_password(key: &str) -> Option<String> {
    let _guard = LOCK.lock();
    let map = load_map();
    let encoded = map.get(key)?;
    let blob = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .ok()?;
    let plain = unprotect(&blob)?;
    String::from_utf8(plain).ok()
}

/// Encrypt and save `password` under `key`, replacing any earlier one. Fails when no encryption key
/// is available or the file cannot be written.
pub fn set_password(key: &str, password: &str) -> anyhow::Result<()> {
    let _guard = LOCK.lock();
    let blob = protect(password.as_bytes())
        .ok_or_else(|| anyhow::anyhow!("password encryption is not available"))?;
    let mut map = load_map();
    map.insert(
        key.to_owned(),
        base64::engine::general_purpose::STANDARD.encode(blob),
    );
    save_map(&map)
}

/// Forget the password saved under `key`, for example after the server rejected it. Best effort.
pub fn delete_password(key: &str) {
    let _guard = LOCK.lock();
    let mut map = load_map();
    if map.remove(key).is_some() {
        let _ = save_map(&map);
    }
}

/// The keys of all saved passwords (used by "Forget all saved passwords").
pub fn list_keys() -> Vec<String> {
    let _guard = LOCK.lock();
    load_map().into_keys().collect()
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn dpapi_roundtrip() {
        let secret = "correct horse battery staple ✓";
        let blob = protect(secret.as_bytes()).unwrap();
        assert_ne!(blob, secret.as_bytes());
        let back = unprotect(&blob).unwrap();
        assert_eq!(back, secret.as_bytes());
    }
}
