//! Saved remote connections. Secrets (passwords, keys, tokens) live only in the macOS Keychain;
//! the profile file on disk holds a reference (the Keychain account name) and never the secret
//! itself (ISC-10).
use security_framework::passwords::{delete_generic_password, get_generic_password, set_generic_password};
use serde::{Deserialize, Serialize};
use std::{io, path::Path};

#[derive(Debug, thiserror::Error)]
pub enum SecretError {
    #[error("keychain: {0}")]
    Keychain(String),
    #[error("io: {0}")]
    Io(#[from] io::Error),
    #[error("profile file is corrupt: {0}")]
    Corrupt(String),
    #[error("no such connection: {0}")]
    NoSuchConnection(String),
}

/// errSecItemNotFound
const NOT_FOUND: i32 = -25300;

fn kc(e: security_framework::base::Error) -> SecretError {
    SecretError::Keychain(e.to_string())
}

/// A Keychain-backed secret store scoped to one service name.
pub struct Vault {
    service: String,
}

impl Vault {
    pub fn new(service: impl Into<String>) -> Self {
        Self { service: service.into() }
    }

    pub fn set(&self, account: &str, secret: &str) -> Result<(), SecretError> {
        set_generic_password(&self.service, account, secret.as_bytes()).map_err(kc)
    }

    pub fn get(&self, account: &str) -> Result<Option<String>, SecretError> {
        match get_generic_password(&self.service, account) {
            Ok(b) => Ok(Some(String::from_utf8_lossy(&b).into_owned())),
            Err(e) if e.code() == NOT_FOUND => Ok(None),
            Err(e) => Err(kc(e)),
        }
    }

    /// Deleting something that is not there is not an error.
    pub fn delete(&self, account: &str) -> Result<(), SecretError> {
        match delete_generic_password(&self.service, account) {
            Ok(()) => Ok(()),
            Err(e) if e.code() == NOT_FOUND => Ok(()),
            Err(e) => Err(kc(e)),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    Sftp,
    S3,
    Webdav,
}

/// Everything about a connection except its secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Connection {
    /// Non-secret per-protocol settings: S3 `bucket`, `region`, `endpoint`; SFTP `root`,
    /// `key_path` (a path to a key file, not the key); WebDAV none. Never put a secret here.
    #[serde(default)]
    pub options: std::collections::BTreeMap<String, String>,
    pub name: String,
    pub protocol: Protocol,
    pub host: String,
    pub user: String,
}

impl Connection {
    /// The Keychain account this connection's secret is stored under.
    pub fn account(&self) -> String {
        format!("{:?}:{}@{}", self.protocol, self.user, self.host).to_lowercase()
    }
}

/// Option names that may hold a secret are refused: secrets go to the Keychain, never the profile.
fn looks_secret(key: &str) -> bool {
    let k = key.to_lowercase();
    ["secret", "password", "passwd", "pass", "token", "apikey", "api_key", "credential"].iter().any(|w| k.contains(w))
}

/// Parses `name protocol user@host [key=value ...]`, e.g.
/// `nas sftp alice@nas.local root=/srv key=~/.ssh/id_ed25519` or
/// `backup s3 AKIAEXAMPLE bucket=b region=us-east-1 endpoint=http://minio:9000`.
/// For S3 the "user" is the access key id; the secret key is asked for separately.
pub fn parse_connection_spec(line: &str) -> Result<Connection, String> {
    let mut parts = line.split_whitespace();
    let name = parts.next().ok_or("start with a name: name protocol user@host key=value ...")?;
    let proto = parts.next().ok_or("then a protocol: sftp, s3 or webdav")?;
    let protocol = match proto.to_lowercase().as_str() {
        "sftp" => Protocol::Sftp,
        "s3" => Protocol::S3,
        "webdav" => Protocol::Webdav,
        other => return Err(format!("unknown protocol '{other}' (sftp, s3 or webdav)")),
    };
    let who = parts.next().ok_or("then user@host")?;
    let (user, host) = match who.split_once('@') {
        Some((u, h)) => (u.to_string(), h.to_string()),
        None => (who.to_string(), String::new()),
    };
    if user.is_empty() {
        return Err("user cannot be empty".into());
    }
    let mut options = std::collections::BTreeMap::new();
    for kv in parts {
        let (k, v) = kv.split_once('=').ok_or_else(|| format!("'{kv}' is not key=value"))?;
        let k = if k == "key" { "key_path" } else { k };
        if looks_secret(k) {
            return Err(format!("'{k}' looks like a secret; secrets are asked for next and kept in the Keychain"));
        }
        if !["bucket", "region", "endpoint", "root", "key_path", "known_hosts"].contains(&k) {
            return Err(format!("unknown option '{k}' (bucket, region, endpoint, root, key, known_hosts)"));
        }
        options.insert(k.to_string(), v.to_string());
    }
    match protocol {
        Protocol::S3 if !options.contains_key("bucket") => return Err("s3 needs bucket=...".into()),
        Protocol::Sftp | Protocol::Webdav if host.is_empty() => return Err("sftp and webdav need user@host".into()),
        _ => {}
    }
    Ok(Connection { name: name.to_string(), protocol, host, user, options })
}

impl Protocol {
    /// Whether the connection needs a secret from the Keychain (SFTP uses a key file or agent).
    pub fn needs_secret(self) -> bool {
        !matches!(self, Protocol::Sftp)
    }
}

/// Connection profiles on disk plus their secrets in the Keychain.
pub struct Connections {
    file: std::path::PathBuf,
    vault: Vault,
}

impl Connections {
    pub fn new(file: impl Into<std::path::PathBuf>, vault: Vault) -> Self {
        Self { file: file.into(), vault }
    }

    pub fn list(&self) -> Result<Vec<Connection>, SecretError> {
        match std::fs::read(&self.file) {
            Ok(b) => serde_json::from_slice(&b).map_err(|e| SecretError::Corrupt(e.to_string())),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(vec![]),
            Err(e) => Err(e.into()),
        }
    }

    fn write(&self, all: &[Connection]) -> Result<(), SecretError> {
        if let Some(d) = self.file.parent() {
            std::fs::create_dir_all(d)?;
        }
        let tmp = self.file.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(all).map_err(|e| SecretError::Corrupt(e.to_string()))?)?;
        std::fs::rename(tmp, &self.file)?;
        Ok(())
    }

    /// Stores the secret first, then the profile, so a profile never exists without its secret.
    /// A connection with the same name is replaced.
    pub fn save(&self, conn: Connection, secret: &str) -> Result<(), SecretError> {
        self.vault.set(&conn.account(), secret)?;
        self.save_profile(conn)
    }

    /// Saves a connection that has no secret (SFTP with a key file or agent). Replacing a
    /// connection under a new account still removes the old Keychain item.
    pub fn save_profile(&self, conn: Connection) -> Result<(), SecretError> {
        let mut all = self.list()?;
        if let Some(old) = all.iter().find(|c| c.name == conn.name) {
            if old.account() != conn.account() {
                self.vault.delete(&old.account())?; // no orphaned secret under the old account
            }
        }
        all.retain(|c| c.name != conn.name);
        all.push(conn);
        self.write(&all)
    }

    pub fn secret_for(&self, name: &str) -> Result<String, SecretError> {
        let conn = self
            .list()?
            .into_iter()
            .find(|c| c.name == name)
            .ok_or_else(|| SecretError::NoSuchConnection(name.into()))?;
        self.vault.get(&conn.account())?.ok_or_else(|| SecretError::NoSuchConnection(name.into()))
    }

    pub fn remove(&self, name: &str) -> Result<(), SecretError> {
        let mut all = self.list()?;
        if let Some(c) = all.iter().find(|c| c.name == name) {
            self.vault.delete(&c.account())?;
        }
        all.retain(|c| c.name != name);
        self.write(&all)
    }

    /// For the ISC-10 probe: true if `path` contains `secret` anywhere in its bytes.
    pub fn file_contains(path: &Path, secret: &str) -> bool {
        std::fs::read(path).map(|b| b.windows(secret.len()).any(|w| w == secret.as_bytes())).unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unique_service() -> String {
        // A process-wide counter makes every call unique, so parallel tests never share a service.
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        format!("io.github.akkord64.tessera.test.{}.{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
    }

    #[test]
    fn vault_round_trips_and_missing_is_none() {
        let v = Vault::new(unique_service());
        assert_eq!(v.get("bob").unwrap(), None);
        v.set("bob", "hunter2").unwrap();
        assert_eq!(v.get("bob").unwrap().as_deref(), Some("hunter2"));
        v.set("bob", "changed").unwrap();
        assert_eq!(v.get("bob").unwrap().as_deref(), Some("changed"));
        v.delete("bob").unwrap();
        assert_eq!(v.get("bob").unwrap(), None);
        v.delete("bob").unwrap(); // deleting twice is fine
    }

    #[test]
    fn profile_file_never_contains_the_secret() {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("connections.json");
        let cs = Connections::new(&file, Vault::new(unique_service()));
        let secret = "s3kr1t-Passw0rd-xyz";
        let conn = Connection { name: "nas".into(), protocol: Protocol::Sftp, host: "nas.local".into(), user: "alice".into(), options: Default::default() };
        cs.save(conn.clone(), secret).unwrap();
        assert_eq!(cs.list().unwrap(), vec![conn.clone()]);
        assert!(!Connections::file_contains(&file, secret));
        // Nothing else under the data dir holds it either.
        for e in std::fs::read_dir(d.path()).unwrap() {
            assert!(!Connections::file_contains(&e.unwrap().path(), secret));
        }
        assert_eq!(cs.secret_for("nas").unwrap(), secret);
        cs.remove("nas").unwrap();
        assert!(cs.list().unwrap().is_empty());
        assert!(matches!(cs.secret_for("nas"), Err(SecretError::NoSuchConnection(_))));
    }

    #[test]
    fn a_secretless_connection_saves_without_touching_the_keychain() {
        let d = tempfile::tempdir().unwrap();
        let cs = Connections::new(d.path().join("c.json"), Vault::new(unique_service()));
        let c = parse_connection_spec("nas sftp alice@nas.local root=/srv").unwrap();
        cs.save_profile(c.clone()).unwrap();
        assert_eq!(cs.list().unwrap(), vec![c.clone()]);
        assert_eq!(cs.vault.get(&c.account()).unwrap(), None, "no Keychain item for an SFTP profile");
        cs.remove("nas").unwrap();
        assert!(cs.list().unwrap().is_empty());
    }

    #[test]
    fn spec_parses_each_protocol() {
        let c = parse_connection_spec("nas sftp alice@nas.local root=/srv key=~/.ssh/id").unwrap();
        assert_eq!((c.name.as_str(), c.protocol, c.user.as_str(), c.host.as_str()), ("nas", Protocol::Sftp, "alice", "nas.local"));
        assert_eq!(c.options["root"], "/srv");
        assert_eq!(c.options["key_path"], "~/.ssh/id");
        let s = parse_connection_spec("bk S3 AKIAEXAMPLE bucket=b region=eu-west-1 endpoint=http://m:9000").unwrap();
        assert_eq!((s.protocol, s.user.as_str(), s.host.as_str()), (Protocol::S3, "AKIAEXAMPLE", ""));
        assert!(Protocol::S3.needs_secret() && !Protocol::Sftp.needs_secret());
        let w = parse_connection_spec("dav webdav me@dav.example.com").unwrap();
        assert_eq!(w.protocol, Protocol::Webdav);
    }

    #[test]
    fn spec_refuses_secrets_and_bad_input() {
        for (line, why) in [
            ("", "name"),
            ("x", "protocol"),
            ("x ftp u@h", "unknown protocol"),
            ("x sftp u@h password=hunter2", "looks like a secret"),
            ("x s3 key bucket=b secret_key=abc", "looks like a secret"),
            ("x s3 key bucket=b api_token=abc", "looks like a secret"),
            ("x s3 key", "bucket"),
            ("x sftp justuser", "user@host"),
            ("x sftp u@h colour=red", "unknown option"),
            ("x sftp u@h nokv", "key=value"),
        ] {
            let e = parse_connection_spec(line).unwrap_err();
            assert!(e.contains(why), "{line:?} gave {e:?}, wanted something about {why:?}");
        }
    }

    #[test]
    fn saving_the_same_name_replaces_it() {
        let d = tempfile::tempdir().unwrap();
        let cs = Connections::new(d.path().join("c.json"), Vault::new(unique_service()));
        let mk = |h: &str| Connection { name: "x".into(), protocol: Protocol::S3, host: h.into(), user: "k".into(), options: Default::default() };
        cs.save(mk("a"), "1").unwrap();
        cs.save(mk("b"), "2").unwrap();
        assert_eq!(cs.list().unwrap().len(), 1);
        assert_eq!(cs.secret_for("x").unwrap(), "2");
        assert_eq!(cs.vault.get(&mk("a").account()).unwrap(), None, "old secret was orphaned");
        cs.remove("x").unwrap();
    }
}
