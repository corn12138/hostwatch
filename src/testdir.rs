//! A throwaway folder for tests that touch the file system, removed when dropped.

use std::path::PathBuf;

pub struct Dir(pub PathBuf);

impl Dir {
    /// A fresh, empty folder; the process and thread ids keep parallel tests apart.
    pub fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "hostwatch-{name}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Dir(path)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
