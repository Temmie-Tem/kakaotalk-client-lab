//! Shared, local-only setup for the daemon, one-shot client and IPC clients.
use crate::{profile::WIN_QT, session::SessionConfig, transport::TransportConfig, Error};
use std::env;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Only pass fixed diagnostics and sanitized status values.
pub fn log(message: impl std::fmt::Display) {
    let ts = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    eprintln!("[{}.{:03}] {message}", ts.as_secs(), ts.subsec_millis());
}

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

// Linux exposes the effective uid on this process's proc directory.
fn uid() -> io::Result<u32> {
    Ok(fs::metadata("/proc/self")?.uid())
}

fn private_dir(path: &Path, owner: u32) -> io::Result<()> {
    match fs::DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => (),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
        Err(e) => return Err(e),
    }
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_dir() || meta.uid() != owner || meta.mode() & 0o7777 != 0o700 {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied,
            "kakaolab runtime directory must be owned by this user and mode 0700"));
    }
    Ok(())
}

pub fn runtime_dir() -> io::Result<PathBuf> {
    let owner = uid()?;
    let path = match env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()) {
        Some(dir) => PathBuf::from(dir).join("kakaolab"),
        None => PathBuf::from(format!("/tmp/kakaolab-{owner}")),
    };
    private_dir(&path, owner)?;
    Ok(path)
}

pub fn check_socket(path: &Path) -> io::Result<()> {
    socket_metadata(&fs::symlink_metadata(path)?, uid()?)
}

fn socket_metadata(m: &fs::Metadata, owner: u32) -> io::Result<()> {
    if !m.file_type().is_socket() || m.uid() != owner || m.mode() & 0o7777 != 0o600 {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "expected own 0600 Unix socket"));
    }
    Ok(())
}

// Leave the inode in place across exits and session-file replacements.
pub fn lock_file(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new().read(true).write(true).create(true).truncate(false).mode(0o600).open(path)?;
    if !fs::symlink_metadata(path)?.is_file() || !file.metadata()?.is_file() {
        return Err(io::Error::other("expected a regular lock file"));
    }
    file.try_lock().map_err(|err| match err {
        TryLockError::WouldBlock => io::Error::new(io::ErrorKind::WouldBlock,
            "session already locked by kakaolabd or live"),
        TryLockError::Error(e) => e,
    })?;
    Ok(file)
}

pub struct Account {
    path: PathBuf,
    _lock: File,
    _device: File,
    user_id: i64,
    duuid: String,
}

impl Account {
    pub fn open() -> Result<(Self, SessionConfig)> {
        let path = PathBuf::from(env::var_os("KAKAOLAB_SESSION").ok_or("KAKAOLAB_SESSION is unset")?).canonicalize()?;
        let mut name = path.as_os_str().to_owned();
        name.push(".lock");
        let lock = lock_file(Path::new(&name))?;
        let cfg = config(&path)?;
        // A second copy of the session file must not admit another login.
        use sha1::{Digest, Sha1};
        let key = Sha1::digest(cfg.duuid.as_bytes());
        let device = lock_file(&runtime_dir()?.join(format!("{}-{key:x}.lock", cfg.user_id)))?;
        let account = Self { path, _lock: lock, _device: device, user_id: cfg.user_id, duuid: cfg.duuid.clone() };
        Ok((account, cfg))
    }

    pub fn reload(&self) -> Result<SessionConfig> {
        let cfg = config(&self.path)?;
        if cfg.user_id != self.user_id || cfg.duuid != self.duuid {
            return Err("session identity changed".into());
        }
        Ok(cfg)
    }

    pub fn state_path(&self) -> PathBuf {
        crate::state::path_for(&self.path)
    }
}

fn config(path: &Path) -> Result<SessionConfig> {
    let proxy = env::var_os("KAKAOLAB_PROXY");
    let proxy = proxy.as_deref().map(|s| s.to_str().ok_or(Error::InvalidProxy)).transpose()?;
    let proxy_loco = match env::var("KAKAOLAB_PROXY_LOCO").as_deref() {
        Ok("1") => true,
        Ok("0") | Err(env::VarError::NotPresent) => false,
        _ => return Err("KAKAOLAB_PROXY_LOCO must be 0 or 1".into()),
    };
    let ca = env::var_os("KAKAOLAB_CA");
    let transport = TransportConfig::new(proxy, proxy_loco, ca.as_deref().map(Path::new))?;
    let mut cfg = SessionConfig::from_file(WIN_QT, path)?;
    if proxy.is_some() || ca.is_some() {
        cfg.set_transport(transport);
    }
    if let Some(path) = env::var_os("KAKAOLAB_TRACE") {
        cfg.enable_trace(Path::new(&path))?;
    }
    cfg.pilsner_zert = env::var("KAKAOLAB_PILSNER_ZERT").as_deref() == Ok("1");
    cfg.pilsner_listen = env::var("KAKAOLAB_PILSNER_LISTEN").as_deref() == Ok("1");
    Ok(cfg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};
    #[test]
    fn lock_is_exclusive_until_owner_drops() {
        let path = env::temp_dir().join(format!("loco-{}.lock", std::process::id()));
        let first = lock_file(&path).unwrap();
        assert_eq!(lock_file(&path).unwrap_err().kind(), io::ErrorKind::WouldBlock);
        drop(first);
        drop(lock_file(&path).unwrap());
        fs::remove_file(path).unwrap();
    }
    #[test]
    fn socket_pair_mode_and_owner() {
        use std::os::fd::OwnedFd;
        let (stream, _peer) = std::os::unix::net::UnixStream::pair().unwrap();
        let file = File::from(OwnedFd::from(stream));
        let owner = uid().unwrap();
        file.set_permissions(fs::Permissions::from_mode(0o600)).unwrap();
        socket_metadata(&file.metadata().unwrap(), owner).unwrap();
        assert!(socket_metadata(&file.metadata().unwrap(), owner ^ 1).is_err());
        file.set_permissions(fs::Permissions::from_mode(0o660)).unwrap();
        assert!(socket_metadata(&file.metadata().unwrap(), owner).is_err());
    }
    #[test]
    fn reject_wrong_mode_owner_symlink_or_non_socket() {
        let dir = env::temp_dir().join(format!("loco-dir-{}", std::process::id()));
        let owner = uid().unwrap();
        private_dir(&dir, owner).unwrap();
        private_dir(&dir, owner).unwrap();
        assert!(private_dir(&dir, owner ^ 1).is_err());
        symlink(&dir, dir.join("alias")).unwrap();
        assert!(private_dir(&dir.join("alias"), owner).is_err());
        let fake = dir.join("1.sock");
        File::create(&fake).unwrap();
        assert!(check_socket(&fake).is_err());
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o750)).unwrap();
        assert!(private_dir(&dir, owner).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}
