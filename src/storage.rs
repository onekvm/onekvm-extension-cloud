use std::{
    env, fs,
    io::{self, Write},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use ed25519_dalek::SigningKey;
use rand::RngCore;
use serde::{Deserialize, Serialize};

const IDENTITY_FILE: &str = "identity.json";
const CREDENTIALS_FILE: &str = "credentials.json";
const NAME_SYNC_FILE: &str = "device-name.json";

// A lost POST result is indistinguishable from a consumed binding code.
// Record its digest before dispatch, including across a restart. A known
// rejection or a successful durable credential permits clearing this guard.
pub struct EnrollmentAttempt(PathBuf);

impl EnrollmentAttempt {
    pub fn begin(root: &Path, hash: &str) -> io::Result<Option<Self>> {
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid enrollment digest",
            ));
        }
        // An exclusive marker also prevents two processes (e.g. the service
        // and a one-shot check) from submitting the same code concurrently.
        let path = root.join(format!("official-enrollment-{hash}.pending"));
        if path.try_exists()? {
            return Ok(None);
        }
        crate::userdata::write(|| Self::create(root, path))
    }

    fn create(root: &Path, path: PathBuf) -> io::Result<Option<Self>> {
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(file) => file.sync_all()?,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => return Ok(None),
            Err(error) => return Err(error),
        }
        fs::File::open(root)?.sync_all()?;
        Ok(Some(Self(path)))
    }

    pub fn clear(&self) -> io::Result<()> {
        crate::userdata::write(|| {
            fs::remove_file(&self.0)?;
            fs::File::open(self.0.parent().unwrap())?.sync_all()
        })
    }
}

pub fn data_dir() -> PathBuf {
    env::var_os("ONEKVM_EXTENSION_DATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/data/onekvm/app-data/cloud"))
}

pub fn prepare_directory(path: &Path) -> io::Result<()> {
    // The host owns the mode of the dedicated account's data directory.
    // Tightening 0750 here would force another repair at every restart.
    if env::var_os("ONEKVM_EXTENSION_SOCKET").is_some() {
        if fs::symlink_metadata(path)?.is_dir() {
            return Ok(());
        }
        return Err(io::Error::other("invalid extension data directory"));
    }
    fs::create_dir_all(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
}

pub fn runtime_dir(fallback: &Path) -> PathBuf {
    env::var_os("ONEKVM_EXTENSION_SOCKET")
        .map(PathBuf::from)
        .unwrap_or_else(|| fallback.to_owned())
}

pub struct Identity {
    signing_key: SigningKey,
}

#[derive(Deserialize, Serialize)]
struct StoredIdentity {
    version: u32,
    ed25519_seed: String,
}

impl Identity {
    pub fn load_or_create(root: &Path) -> io::Result<Self> {
        let path = root.join(IDENTITY_FILE);
        match fs::read(&path) {
            Ok(data) => Self::decode(&data),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let mut seed = [0_u8; 32];
                rand::thread_rng().fill_bytes(&mut seed);
                let identity = Self {
                    signing_key: SigningKey::from_bytes(&seed),
                };
                identity.store(&path)?;
                Ok(identity)
            }
            Err(error) => Err(error),
        }
    }

    pub fn public_key_base64url(&self) -> String {
        URL_SAFE_NO_PAD.encode(self.signing_key.verifying_key().to_bytes())
    }

    fn decode(data: &[u8]) -> io::Result<Self> {
        let stored: StoredIdentity = serde_json::from_slice(data)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        if stored.version != 1 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "unsupported identity file version",
            ));
        }
        let seed = URL_SAFE_NO_PAD
            .decode(stored.ed25519_seed)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        let seed: [u8; 32] = seed.try_into().map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidData, "Ed25519 seed must be 32 bytes")
        })?;
        Ok(Self {
            signing_key: SigningKey::from_bytes(&seed),
        })
    }

    fn store(&self, path: &Path) -> io::Result<()> {
        let value = StoredIdentity {
            version: 1,
            ed25519_seed: URL_SAFE_NO_PAD.encode(self.signing_key.to_bytes()),
        };
        write_json(path, &value, 0o600)
    }
}

#[derive(Clone, Deserialize, Serialize)]
pub struct CloudCredential {
    pub endpoint_origin: String,
    pub instance_id: String,
    pub device_id: String,
    pub device_credential: String,
    pub enrollment_code_hash: String,
}

#[derive(Clone, Default, Deserialize, Serialize)]
pub struct CredentialStore {
    #[serde(default = "store_version")]
    version: u32,
    #[serde(default)]
    credentials: Vec<CloudCredential>,
}

const fn store_version() -> u32 {
    1
}

pub fn load_name_revision(root: &Path) -> i64 {
    let Ok(data) = fs::read(root.join(NAME_SYNC_FILE)) else {
        return 0;
    };
    #[derive(Deserialize)]
    struct Stored {
        revision: i64,
    }
    serde_json::from_slice::<Stored>(&data)
        .map(|value| value.revision.max(0))
        .unwrap_or(0)
}

pub fn save_name_revision(root: &Path, revision: i64) -> io::Result<()> {
    #[derive(Serialize)]
    struct Stored {
        revision: i64,
    }
    write_json(
        &root.join(NAME_SYNC_FILE),
        &Stored {
            revision: revision.max(0),
        },
        0o600,
    )
}

/// Keep the newest revision the cloud has acknowledged. An older heartbeat
/// response must not move the stored revision backwards.
pub fn save_name_revision_at_least(root: &Path, revision: i64) -> io::Result<()> {
    let revision = revision.max(0);
    if revision < load_name_revision(root) {
        return Ok(());
    }
    save_name_revision(root, revision)
}

impl CredentialStore {
    pub fn load(root: &Path) -> io::Result<Self> {
        let path = root.join(CREDENTIALS_FILE);
        match fs::read(path) {
            Ok(data) => {
                let store: Self = serde_json::from_slice(&data)
                    .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
                if store.version != 1 {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "unsupported credential store version",
                    ));
                }
                Ok(store)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self {
                version: 1,
                credentials: Vec::new(),
            }),
            Err(error) => Err(error),
        }
    }

    pub fn enrolled_on(&self, endpoint_origin: &str) -> bool {
        self.for_origin(endpoint_origin).is_some()
    }

    pub fn for_origin(&self, endpoint_origin: &str) -> Option<&CloudCredential> {
        self.credentials
            .iter()
            .rev()
            .find(|credential| credential.endpoint_origin == endpoint_origin)
    }

    pub fn find(&self, endpoint_origin: &str, instance_id: &str) -> Option<&CloudCredential> {
        self.credentials.iter().find(|credential| {
            credential.endpoint_origin == endpoint_origin && credential.instance_id == instance_id
        })
    }

    pub fn replace(&mut self, credential: CloudCredential) {
        self.credentials.retain(|current| {
            current.endpoint_origin != credential.endpoint_origin
                || current.instance_id != credential.instance_id
        });
        self.credentials.push(credential);
    }

    pub fn persist(&mut self, root: &Path, credential: CloudCredential) -> io::Result<()> {
        let mut next = self.clone();
        next.replace(credential);
        next.save(root)?;
        *self = next;
        Ok(())
    }

    pub fn save(&self, root: &Path) -> io::Result<()> {
        write_json(&root.join(CREDENTIALS_FILE), self, 0o600)
    }
}

pub fn write_json<T: Serialize>(path: &Path, value: &T, mode: u32) -> io::Result<()> {
    let mut data = serde_json::to_vec_pretty(value)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    data.push(b'\n');
    if env::var_os("ONEKVM_EXTENSION_SOCKET")
        .is_some_and(|dir| path.parent() == Some(Path::new(&dir)))
    {
        return atomic_write(path, &data, mode);
    }
    if fs::symlink_metadata(path).is_ok_and(|meta| {
        meta.is_file() && meta.permissions().mode() & 0o7777 == mode
    }) && fs::read(path).as_deref().ok() == Some(data.as_slice())
    {
        return Ok(());
    }
    crate::userdata::write(|| atomic_write(path, &data, mode))
}

fn atomic_write(path: &Path, data: &[u8], mode: u32) -> io::Result<()> {
    let temporary = path.with_extension(format!("tmp-{}", std::process::id()));
    let _ = fs::remove_file(&temporary);
    let result = (|| {
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true).mode(mode);
        let mut file = options.open(&temporary)?;
        file.write_all(data)?;
        file.sync_all()?;
        drop(file);
        match fs::rename(&temporary, path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                fs::remove_file(path)?;
                fs::rename(&temporary, path)?;
            }
            Err(error) => return Err(error),
        }
        fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
        if let Some(parent) = path.parent() {
            fs::File::open(parent)?.sync_all()?;
        }
        Ok(())
    })();
    let _ = fs::remove_file(temporary);
    result
}

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    fn temporary_directory() -> PathBuf {
        std::env::temp_dir().join(format!(
            "onekvm-cloud-storage-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    #[test]
    fn unknown_enrollment_outcome_survives_restart_without_retaining_the_code() {
        let root = temporary_directory();
        prepare_directory(&root).unwrap();
        let hash = crate::enrollment_code_hash("test-code");
        let attempt = EnrollmentAttempt::begin(&root, &hash).unwrap().unwrap();
        assert!(fs::read(&attempt.0).unwrap().is_empty());
        assert!(!attempt.0.to_string_lossy().contains("test-code"));
        assert_eq!(
            fs::metadata(&attempt.0).unwrap().permissions().mode() & 0o777,
            0o600
        );
        drop(attempt);
        assert!(EnrollmentAttempt::begin(&root, &hash).unwrap().is_none());
        let new = crate::enrollment_code_hash("different");
        let retry = EnrollmentAttempt::begin(&root, &new).unwrap().unwrap();
        retry.clear().unwrap();
        assert!(EnrollmentAttempt::begin(&root, &new).unwrap().is_some());
        assert!(EnrollmentAttempt::begin(&root, &hash).unwrap().is_none());
        assert!(EnrollmentAttempt::begin(&root, "../invalid").is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn identity_is_stable_and_private() {
        let root = temporary_directory();
        prepare_directory(&root).unwrap();
        let first = Identity::load_or_create(&root).unwrap();
        let second = Identity::load_or_create(&root).unwrap();
        assert_eq!(first.public_key_base64url(), second.public_key_base64url());
        assert_eq!(
            fs::metadata(root.join(IDENTITY_FILE))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn credentials_are_isolated_by_origin_and_instance() {
        let root = temporary_directory();
        prepare_directory(&root).unwrap();
        let mut store = CredentialStore::load(&root).unwrap();
        store.replace(CloudCredential {
            endpoint_origin: "https://cloud.example/".into(),
            instance_id: "instance-a".into(),
            device_id: "fixture-device".into(),
            device_credential: "fixture-credential".into(),
            enrollment_code_hash: "hash-a".into(),
        });
        store.save(&root).unwrap();
        let loaded = CredentialStore::load(&root).unwrap();
        assert!(loaded.enrolled_on("https://cloud.example/"));
        assert_eq!(
            loaded
                .for_origin("https://cloud.example/")
                .map(|credential| credential.device_id.as_str()),
            Some("fixture-device")
        );
        assert!(loaded
            .find("https://cloud.example/", "instance-a")
            .is_some());
        assert!(loaded
            .find("https://other.example/", "instance-a")
            .is_none());
        assert!(loaded
            .find("https://cloud.example/", "instance-b")
            .is_none());
        assert_eq!(
            fs::metadata(root.join(CREDENTIALS_FILE))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        fs::remove_dir_all(root).unwrap();
    }
}
