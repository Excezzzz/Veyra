use crate::plans::Plan;
#[cfg(windows)]
use crate::store;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};

#[derive(Serialize, Deserialize, Clone)]
pub struct Snapshot {
    pub stamp: u64,
    pub size: u64,
    digest: String,
}
impl Snapshot {
    pub fn path(&self, plan: &Plan) -> Result<PathBuf> {
        let alias = plan
            .job
            .profile
            .file_stem()
            .and_then(|s| s.to_str())
            .context("Invalid node name")?;
        ensure!(crate::connect::name(alias), "Invalid node name");
        Ok(plan
            .job
            .folder
            .join(format!("{alias}-{}.tar.gz.age", self.stamp)))
    }
    fn digest(path: &Path) -> Result<String> {
        ensure!(path.symlink_metadata()?.is_file(), "Not a regular snapshot");
        let mut hash = Sha256::new();
        io::copy(&mut File::open(path)?, &mut hash)?;
        Ok(format!("{:x}", hash.finalize()))
    }
    pub fn capture(plan: &Plan, path: &Path) -> Result<Self> {
        let stamp = path
            .file_name()
            .and_then(|s| s.to_str())
            .and_then(|s| s.strip_suffix(".tar.gz.age"))
            .and_then(|s| s.rsplit('-').next())
            .context("Invalid backup filename")?
            .parse()?;
        let row = Self {
            stamp,
            size: path.metadata()?.len(),
            digest: Self::digest(path)?,
        };
        ensure!(row.path(plan)? == path, "Unexpected backup path");
        Ok(row)
    }
    pub fn checked(&self, plan: &Plan) -> Result<PathBuf> {
        let path = self.path(plan)?;
        ensure!(
            Self::digest(&path)? == self.digest,
            "Snapshot changed. Cleanup stopped"
        );
        Ok(path)
    }
}
impl Plan {
    pub fn remember(&mut self, path: &Path) -> Result<()> {
        let item = Snapshot::capture(self, path)?;
        self.history.retain(|other| other.stamp != item.stamp);
        self.history.insert(0, item);
        if self.keep == 0 {
            self.history.truncate(365);
        }
        Ok(())
    }
    pub fn prune(&mut self) -> Result<()> {
        if self.keep == 0 || self.history.len() <= self.keep {
            return Ok(());
        }
        ensure!((2..=365).contains(&self.keep), "Invalid retention");
        // Verify retained copies still exist before deleting anything. Never glob a folder.
        for item in &self.history[..self.keep] {
            let meta = item.path(self)?.symlink_metadata()?;
            ensure!(
                meta.is_file() && meta.len() == item.size,
                "Retained backup unavailable"
            );
        }
        self.history[1].checked(self)?;
        while self.history.len() > self.keep {
            let item = self.history.last().unwrap();
            let path = item.path(self)?;
            if path.try_exists()? {
                fs::remove_file(item.checked(self)?)?;
            }
            self.history.pop();
        }
        Ok(())
    }
    // A replacement plan is committed only after every new archive has been verified.
    #[cfg(windows)]
    pub fn rekey(&self, key: &Path, destination: &Path) -> Result<Self> {
        let old = store::identity(&self.job.key)?;
        let new = store::identity(key)?;
        ensure!(
            old.to_public().to_string() == self.recipient,
            "Current identity changed"
        );
        ensure!(
            new.to_public().to_string() != self.recipient,
            "Select a different identity"
        );
        ensure!(
            destination.is_dir() && destination.read_dir()?.next().is_none(),
            "Choose an empty directory"
        );
        ensure!(!self.history.is_empty(), "Run this plan once first");
        let mut next = self.clone();
        next.job.key = key.into();
        next.job.folder = destination.into();
        next.recipient = new.to_public().to_string();
        next.history.clear();
        for row in self.history.iter().rev() {
            let src = row.checked(self)?;
            let target = row.path(&next)?;
            let input = age::Decryptor::new(io::BufReader::new(File::open(&src)?))?
                .decrypt(std::iter::once(&old as &dyn age::Identity))?;
            let mut temp = tempfile::NamedTempFile::new_in(destination)?;
            store::encrypt(input, &new, temp.as_file_mut())?;
            store::scan(temp.path(), &new, None)?;
            temp.persist_noclobber(&target)?;
            next.remember(&target)?;
            next.latest = Some(target);
        }
        ensure!(
            store::identity(key)?.to_public().to_string() == next.recipient,
            "Replacement key changed"
        );
        Ok(next)
    }
}
