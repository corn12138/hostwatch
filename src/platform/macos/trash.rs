//! Moves an item to the Trash the way Finder does, so it can be put back.

use std::path::Path;

use objc2::rc::autoreleasepool;
use objc2_foundation::{NSFileManager, NSString, NSURL};

pub fn trash(path: &Path) -> Result<(), String> {
    autoreleasepool(|_| {
        let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
        NSFileManager::defaultManager()
            .trashItemAtURL_resultingItemURL_error(&url, None)
            .map_err(|e| e.localizedDescription().to_string())
    })
}

#[cfg(test)]
mod tests {
    /// Puts a file in the real Trash, so it runs only when asked:
    /// `cargo test moves_an_item_to_the_trash -- --ignored`.
    #[test]
    #[ignore]
    fn moves_an_item_to_the_trash() {
        let dir = std::env::temp_dir().join(format!("hostwatch-trash-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let item = dir.join("cache.bin");
        std::fs::write(&item, b"x").unwrap();
        super::trash(&item).unwrap();
        assert!(!item.exists());
        assert!(super::trash(&dir.join("missing")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
