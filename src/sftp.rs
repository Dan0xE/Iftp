/*
Copyright (c) 2026 Daniel Oppermann

Permission is hereby granted, free of charge, to any person obtaining a copy of
this software and associated documentation files (the "Software"), to deal in
the Software without restriction, including without limitation the rights to
use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of
the Software, and to permit persons to whom the Software is furnished to do so,
subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS
FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR
COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER
IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN
CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
*/

use std::borrow::Cow;
use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::Arc;

use russh::client::{self, AuthResult, KeyboardInteractiveAuthResponse};
use russh::keys::known_hosts::known_host_keys;
use russh::keys::ssh_key::{Algorithm, Fingerprint};
use russh::keys::{
    HashAlg, PrivateKeyWithHashAlg, PublicKey, PublicKeyOrCertificate, check_known_hosts, load_secret_key,
};
use russh::{Disconnect, MethodKind};
use russh_sftp::client::SftpSession;
use russh_sftp::client::fs::DirEntry;
use russh_sftp::protocol::File as SftpFile;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::runtime::{Builder, Runtime};

use crate::cfg::Cfg;
use crate::client::{Client, create_local};
use crate::{Error, Result};

pub struct Sftp {
    // NOTE: we need to Drop SFTP and SSH handles before shutting down the Tokio runtime.
    sftp: SftpSession,
    ssh: client::Handle<Handler>,
    rt: Runtime,
    cwd: String,
}

struct Handler {
    host: String,
    port: u16,
    host_key: Option<String>,
}

impl Handler {
    fn new(cfg: &Cfg) -> Self {
        Self { host: cfg.host.clone(), port: cfg.port, host_key: cfg.host_key.clone() }
    }

    fn verify(&self, key: &PublicKey) -> Result<()> {
        if let Some(expected) = self.host_key.as_deref() {
            return self.verify_pinned(expected, key);
        }
        self.verify_known(key, check_known_hosts(&self.host, self.port, key))
    }

    fn verify_pinned(&self, expected: &str, key: &PublicKey) -> Result<()> {
        let addr = format!("{}:{}", self.host, self.port);
        let fp = key.fingerprint(HashAlg::Sha256);

        if let Ok(want) = expected.parse::<Fingerprint>() {
            if key.fingerprint(want.algorithm()) == want {
                return Ok(());
            }
            return Err(Error::HostKey(format!("host key mismatch for {addr}: expected {expected}, got {fp}")));
        }

        if let Ok(want) = PublicKey::from_openssh(expected) {
            if key.key_data() == want.key_data() {
                return Ok(());
            }
            return Err(Error::HostKey(format!("host key mismatch for {addr}: got {fp}")));
        }

        Err(Error::HostKey(format!(
            "invalid host_key `{expected}`; expected SHA256:... fingerprint or OpenSSH public key"
        )))
    }

    fn verify_known(&self, key: &PublicKey, known: std::result::Result<bool, russh::keys::Error>) -> Result<()> {
        let addr = format!("{}:{}", self.host, self.port);
        let fp = key.fingerprint(HashAlg::Sha256);

        match known {
            Ok(true) => Ok(()),
            Ok(false) => Err(Error::HostKey(format!(
                "unknown host key for {addr} ({fp}); add it to ~/.ssh/known_hosts or set host_key = \"{fp}\""
            ))),
            Err(russh::keys::Error::KeyChanged { line }) => {
                Err(Error::HostKey(format!("host key changed for {addr} (line {line} of known_hosts); got {fp}")))
            }
            Err(russh::keys::Error::NoHomeDir) => Err(Error::HostKey(format!(
                "cannot locate ~/.ssh/known_hosts for {addr} ({fp}); set host_key = \"{fp}\""
            ))),
            Err(err) => Err(Error::Key(err)),
        }
    }
}

impl client::Handler for Handler {
    type Error = Error;

    async fn check_server_key(&mut self, server_public_key: &PublicKeyOrCertificate) -> Result<bool> {
        self.verify(&server_public_key.public_key())?;
        Ok(true)
    }
}

impl Sftp {
    const BUF_LEN: usize = 64 * 1024;
    const MAX_KBD_ROUNDS: usize = 8;

    pub fn open(cfg: &Cfg) -> Result<Self> {
        let rt = Builder::new_current_thread().enable_all().build()?;
        let handler = Handler::new(cfg);

        let (ssh, sftp, cwd) = rt.block_on(async {
            let mut ssh = client::connect(Arc::new(Self::ssh_cfg(cfg)), cfg.addr(), handler).await?;
            Self::auth(&mut ssh, cfg).await?;

            let channel = ssh.channel_open_session().await?;
            channel.request_subsystem(true, "sftp").await?;

            let sftp = SftpSession::new(channel.into_stream()).await?;
            let cwd = sftp.canonicalize(".").await?;
            Ok::<_, Error>((ssh, sftp, cwd))
        })?;

        let mut client = Self { sftp, ssh, rt, cwd };
        if let Some(dir) = cfg.remote_dir.as_deref() {
            client.cd(dir)?;
        }
        Ok(client)
    }

    fn ssh_cfg(cfg: &Cfg) -> client::Config {
        let mut ssh = client::Config::default();
        ssh.nodelay = true;

        let known: Vec<PublicKey> = match cfg.host_key.as_deref() {
            Some(pinned) => PublicKey::from_openssh(pinned).into_iter().collect(),
            None => known_host_keys(&cfg.host, cfg.port).unwrap_or_default().into_iter().map(|(_, key)| key).collect(),
        };
        Self::prefer_known_algs(&mut ssh, &known);
        ssh
    }

    fn prefer_known_algs(ssh: &mut client::Config, known: &[PublicKey]) {
        if known.is_empty() {
            return;
        }
        let mut keys = ssh.preferred.key.to_vec();
        keys.sort_by_key(|alg| {
            !known.iter().any(|key| match (key.algorithm(), alg) {
                (Algorithm::Rsa { .. }, Algorithm::Rsa { .. }) => true,
                (a, b) => a == *b,
            })
        });
        ssh.preferred.key = Cow::Owned(keys);
    }

    async fn auth(ssh: &mut client::Handle<Handler>, cfg: &Cfg) -> Result<()> {
        if let Some(path) = cfg.key_path() {
            let key = load_secret_key(&path, cfg.pass.as_deref())?;
            let hash = if key.algorithm().is_rsa() {
                ssh.best_supported_rsa_hash().await?.unwrap_or(Some(HashAlg::Sha256))
            } else {
                None
            };
            let key = PrivateKeyWithHashAlg::new(Arc::new(key), hash);
            return if ssh.authenticate_publickey(&cfg.user, key).await?.success() {
                Ok(())
            } else {
                Err(Error::Auth(cfg.user.clone()))
            };
        }

        let Some(pass) = cfg.pass.as_deref() else {
            return Err(Error::Auth(cfg.user.clone()));
        };

        match ssh.authenticate_password(&cfg.user, pass).await? {
            AuthResult::Success => Ok(()),
            AuthResult::Failure { remaining_methods, partial_success }
                if !partial_success && remaining_methods.contains(&MethodKind::KeyboardInteractive) =>
            {
                Self::auth_kbd(ssh, &cfg.user, pass).await
            }
            AuthResult::Failure { .. } => Err(Error::Auth(cfg.user.clone())),
        }
    }

    async fn auth_kbd(ssh: &mut client::Handle<Handler>, user: &str, pass: &str) -> Result<()> {
        let mut res = ssh.authenticate_keyboard_interactive_start(user, None).await?;
        for _ in 0..Self::MAX_KBD_ROUNDS {
            match res {
                KeyboardInteractiveAuthResponse::Success => return Ok(()),
                KeyboardInteractiveAuthResponse::Failure { .. } => return Err(Error::Auth(user.to_owned())),
                KeyboardInteractiveAuthResponse::InfoRequest { prompts, .. } => {
                    let answers = match prompts.as_slice() {
                        [] => Vec::new(),
                        [prompt] if !prompt.echo => vec![pass.to_owned()],
                        _ => return Err(Error::Auth(user.to_owned())),
                    };
                    res = ssh.authenticate_keyboard_interactive_respond(answers).await?;
                }
            }
        }
        Err(Error::Auth(user.to_owned()))
    }

    fn resolve(&self, path: &str) -> String {
        Self::join(&self.cwd, path)
    }

    fn join(cwd: &str, path: &str) -> String {
        if path.starts_with('/') {
            path.to_owned()
        } else if path.is_empty() || path == "." {
            cwd.to_owned()
        } else if cwd == "/" {
            format!("/{path}")
        } else {
            format!("{}/{path}", cwd.trim_end_matches('/'))
        }
    }
}

impl Client for Sftp {
    fn ls(&mut self, path: Option<&str>) -> Result<Vec<String>> {
        let target = path.map_or_else(|| self.cwd.clone(), |p| self.resolve(p));
        self.rt.block_on(async {
            let meta = self.sftp.metadata(&target).await?;
            if !meta.is_dir() {
                let name = path.unwrap_or(target.as_str());
                return Ok(vec![SftpFile::new(name, meta).longname]);
            }

            let mut entries: Vec<_> = self.sftp.read_dir(&target).await?.collect();
            entries.sort_by_key(DirEntry::file_name);
            Ok(entries.into_iter().map(|entry| SftpFile::new(entry.file_name(), entry.metadata()).longname).collect())
        })
    }

    fn get(&mut self, remote: &str, local: &Path) -> Result<u64> {
        let target = self.resolve(remote);
        self.rt.block_on(async {
            let mut src = self.sftp.open(&target).await?;
            let mut dst = create_local(local)?;
            let mut buf = vec![0; Self::BUF_LEN];
            let mut bytes = 0_u64;

            loop {
                let read = src.read(&mut buf).await?;
                let Some(chunk) = buf.get(..read).filter(|chunk| !chunk.is_empty()) else {
                    break;
                };
                dst.write_all(chunk)?;
                bytes = bytes.saturating_add(read as u64);
            }

            dst.flush()?;
            src.close().await?;
            Ok(bytes)
        })
    }

    fn put(&mut self, local: &Path, remote: &str) -> Result<u64> {
        let target = self.resolve(remote);
        let mut src = File::open(local)?;
        self.rt.block_on(async {
            let mut dst = self.sftp.create(&target).await?;
            let mut buf = vec![0; Self::BUF_LEN];
            let mut bytes = 0_u64;

            loop {
                let read = src.read(&mut buf)?;
                let Some(chunk) = buf.get(..read).filter(|chunk| !chunk.is_empty()) else {
                    break;
                };
                dst.write_all(chunk).await?;
                bytes = bytes.saturating_add(read as u64);
            }

            dst.close().await?;
            Ok(bytes)
        })
    }

    fn rm(&mut self, remote: &str) -> Result<()> {
        let target = self.resolve(remote);
        Ok(self.rt.block_on(self.sftp.remove_file(&target))?)
    }

    fn mkdir(&mut self, remote: &str) -> Result<()> {
        let target = self.resolve(remote);
        Ok(self.rt.block_on(self.sftp.create_dir(&target))?)
    }

    fn rmdir(&mut self, remote: &str) -> Result<()> {
        let target = self.resolve(remote);
        Ok(self.rt.block_on(self.sftp.remove_dir(&target))?)
    }

    fn pwd(&mut self) -> Result<String> {
        Ok(self.cwd.clone())
    }

    fn cd(&mut self, remote: &str) -> Result<()> {
        let target = self.resolve(remote);
        let canonical = self.rt.block_on(async {
            let canonical = self.sftp.canonicalize(&target).await?;
            if !self.sftp.metadata(&canonical).await?.is_dir() {
                return Err(Error::NotDir(canonical));
            }
            Ok(canonical)
        })?;
        self.cwd = canonical;
        Ok(())
    }

    fn quit(&mut self) -> Result<()> {
        self.rt.block_on(async {
            let close = self.sftp.close().await;
            let disc = self.ssh.disconnect(Disconnect::ByApplication, "", "").await;
            close?;
            disc?;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use russh::keys::key::safe_rng;
    use russh::keys::known_hosts::{check_known_hosts_path, learn_known_hosts_path};
    use russh::keys::{EcdsaCurve, PrivateKey};

    use super::*;

    #[test]
    fn joins_remote_paths() {
        assert_eq!(Sftp::join("/", ""), "/");
        assert_eq!(Sftp::join("/", "."), "/");
        assert_eq!(Sftp::join("/", "a/b.txt"), "/a/b.txt");
        assert_eq!(Sftp::join("/public_html/", "a/b.txt"), "/public_html/a/b.txt");
        assert_eq!(Sftp::join("/public_html", "/etc/hosts"), "/etc/hosts");
    }

    #[test]
    fn verifies_host_keys() {
        let key_a = PrivateKey::random(&mut safe_rng(), Algorithm::Ed25519).unwrap().public_key().clone();
        let key_b = PrivateKey::random(&mut safe_rng(), Algorithm::Ed25519).unwrap().public_key().clone();
        let fp_a = key_a.fingerprint(HashAlg::Sha256).to_string();
        let handler = Handler { host: "h".into(), port: 2222, host_key: None };

        handler.verify_pinned(&fp_a, &key_a).unwrap();
        handler.verify_pinned(&key_a.to_openssh().unwrap(), &key_a).unwrap();
        assert!(matches!(handler.verify_pinned(&fp_a, &key_b), Err(Error::HostKey(_))));
        assert!(matches!(handler.verify_pinned("bad", &key_a), Err(Error::HostKey(_))));

        let dir = tempfile::tempdir().unwrap();
        let known = dir.path().join("known_hosts");

        let unknown = handler.verify_known(&key_a, check_known_hosts_path("h", 2222, &key_a, &known)).unwrap_err();
        assert!(unknown.to_string().contains(&fp_a));

        learn_known_hosts_path("h", 2222, &key_a, &known).unwrap();
        handler.verify_known(&key_a, check_known_hosts_path("h", 2222, &key_a, &known)).unwrap();

        let changed = handler.verify_known(&key_b, check_known_hosts_path("h", 2222, &key_b, &known)).unwrap_err();
        assert!(changed.to_string().contains("changed"));
    }

    #[test]
    fn prefers_known_host_key_algorithms() {
        let alg = Algorithm::Ecdsa { curve: EcdsaCurve::NistP256 };
        let key = PrivateKey::random(&mut safe_rng(), alg.clone()).unwrap().public_key().clone();
        let mut ssh = client::Config::default();
        Sftp::prefer_known_algs(&mut ssh, &[key]);
        assert_eq!(ssh.preferred.key[0], alg);
    }
}
