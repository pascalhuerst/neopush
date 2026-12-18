//! Project storage as files in a directory: `project-01.npp` … `project-64.npp`,
//! plus `settings.nps` for the device settings.

use std::fs::File;
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};

use neopush_core::hal::Storage;

pub struct FileStorage {
    dir: PathBuf,
    writing: Option<(File, PathBuf, PathBuf)>,
    reading: Option<File>,
}

impl FileStorage {
    /// Uses (and creates) the given directory.
    pub fn new(dir: impl AsRef<Path>) -> std::io::Result<Self> {
        std::fs::create_dir_all(dir.as_ref())?;
        Ok(Self { dir: dir.as_ref().to_path_buf(), writing: None, reading: None })
    }

    /// `$XDG_DATA_HOME/neopush/projects`, falling back to `~/.local/share/...`.
    pub fn default_dir() -> PathBuf {
        let base = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("neopush").join("projects")
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn path(&self, slot: u8) -> PathBuf {
        if slot == neopush_core::app::SETTINGS_SLOT {
            return self.dir.join("settings.nps");
        }
        self.dir.join(format!("project-{:02}.npp", slot as u32 + 1))
    }

    /// Bit per slot `0..64` that holds a project.
    pub fn slots(&self) -> u64 {
        (0..64u8).filter(|&s| self.path(s).is_file()).fold(0, |mask, s| mask | 1 << s)
    }
}

impl Storage for FileStorage {
    type Error = std::io::Error;

    fn begin_write(&mut self, slot: u8) -> std::io::Result<()> {
        let path = self.path(slot);
        let tmp = path.with_extension("npp.tmp");
        self.writing = Some((File::create(&tmp)?, tmp, path));
        Ok(())
    }

    fn write(&mut self, data: &[u8]) -> std::io::Result<()> {
        match &mut self.writing {
            Some((file, _, _)) => file.write_all(data),
            None => Err(ErrorKind::InvalidInput.into()),
        }
    }

    fn end_write(&mut self) -> std::io::Result<()> {
        let (file, tmp, path) = self.writing.take().ok_or(ErrorKind::InvalidInput)?;
        file.sync_all()?;
        drop(file);
        // Replace the old project only once the new one is completely on disk.
        std::fs::rename(tmp, path)
    }

    fn begin_read(&mut self, slot: u8) -> std::io::Result<bool> {
        match File::open(self.path(slot)) {
            Ok(file) => {
                self.reading = Some(file);
                Ok(true)
            }
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e),
        }
    }

    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match &mut self.reading {
            Some(file) => file.read(buf),
            None => Err(ErrorKind::InvalidInput.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use neopush_core::seq::{project, Sequencer};

    #[test]
    fn projects_survive_on_disk() {
        let dir = std::env::temp_dir().join(format!("neopush-test-{}", std::process::id()));
        let mut storage = FileStorage::new(&dir).unwrap();
        assert_eq!(storage.slots(), 0);
        let mut seq = Box::new(Sequencer::new());
        seq.swing = 7;
        project::save(&seq, 1250, 9, &mut storage).unwrap();
        assert_eq!(storage.slots(), 1 << 9);
        assert!(dir.join("project-10.npp").is_file());
        assert!(!dir.join("project-10.npp.tmp").exists());

        let mut loaded = Box::new(Sequencer::new());
        assert_eq!(project::load(&mut loaded, 9, &mut storage).unwrap(), Some(1250));
        assert_eq!(loaded.swing, 7);
        assert_eq!(project::load(&mut loaded, 10, &mut storage).unwrap(), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
