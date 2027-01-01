//! How much room is left on a disk.
//!
//! macOS has two answers. The plain one counts what is free this moment. The
//! other, which Finder shows, adds what macOS would clear out by itself when
//! the room is needed (old Time Machine snapshots, caches, files that are
//! also in iCloud). On a Mac with Time Machine they can differ by a hundred
//! gigabytes, so the plain one alone would warn for no reason. Some external
//! drives only have the plain one and say 0 for the other. So: the larger.

use std::path::Path;

use objc2::rc::autoreleasepool;
use objc2_foundation::{
    NSArray, NSNumber, NSString, NSURL, NSURLVolumeAvailableCapacityForImportantUsageKey,
    NSURLVolumeAvailableCapacityKey,
};

/// Free bytes on the disk with `folder`, which must exist.
pub fn free_space(folder: &Path) -> Option<u64> {
    // Called on a plain thread, which has no pool for Apple's temporary objects.
    autoreleasepool(|_| {
        // A new NSURL each time, as it remembers its answers.
        let url = NSURL::fileURLWithPath(&NSString::from_str(folder.to_str()?));
        // SAFETY: constants of the Foundation framework.
        let keys = unsafe {
            [
                NSURLVolumeAvailableCapacityKey,
                NSURLVolumeAvailableCapacityForImportantUsageKey,
            ]
        };
        let values = url
            .resourceValuesForKeys_error(&NSArray::from_slice(&keys))
            .ok()?;
        keys.iter()
            .filter_map(|key| values.objectForKey(key)?.downcast::<NSNumber>().ok())
            .filter_map(|n| u64::try_from(n.longLongValue()).ok())
            .max()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_the_free_space_of_a_folder() {
        let folder = std::env::temp_dir();
        assert!(free_space(&folder).is_some_and(|bytes| bytes > 0));
        assert_eq!(free_space(&folder.join("no/such/folder")), None);
    }
}
