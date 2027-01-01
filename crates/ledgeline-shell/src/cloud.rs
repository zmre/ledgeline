//! Which cloud a folder syncs with, as its location gives it away.

use std::path::Path;

/// The cloud provider `path` syncs with (MBR's rule for its "Downloading"
/// page): iCloud Drive's `Mobile Documents` on iOS and macOS, the File Provider
/// folders macOS names after the provider. A third-party provider on iOS lives
/// in an anonymous container: `None`.
#[must_use]
pub fn provider(path: &Path) -> Option<&'static str> {
    path.components().find_map(|component| {
        let name = component.as_os_str().to_str()?;
        match name {
            "Mobile Documents" => Some("iCloud"),
            _ if name == "Dropbox" || name.starts_with("Dropbox-") => Some("Dropbox"),
            _ if name.starts_with("GoogleDrive-") => Some("Google Drive"),
            _ if name.starts_with("OneDrive-") => Some("OneDrive"),
            _ if name.starts_with("Box-") => Some("Box"),
            _ => None,
        }
    })
}

/// Whether `file` is listed but its content is still in the cloud: Apple's
/// `SF_DATALESS`. Reading it then waits for the download.
#[must_use]
pub fn is_only_in_the_cloud(file: &Path) -> bool {
    #[cfg(target_vendor = "apple")]
    {
        use std::os::darwin::fs::MetadataExt as _;
        const SF_DATALESS: u32 = 0x4000_0000;
        std::fs::metadata(file).is_ok_and(|meta| meta.st_flags() & SF_DATALESS != 0)
    }
    #[cfg(not(target_vendor = "apple"))]
    {
        let _ = file;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_provider_is_told_from_the_folders_location() {
        let at = |p: &str| provider(Path::new(p));
        assert_eq!(
            at("/private/var/mobile/Library/Mobile Documents/com~apple~CloudDocs/Books"),
            Some("iCloud")
        );
        assert_eq!(
            at("/Users/me/Library/CloudStorage/Dropbox-Personal/Books"),
            Some("Dropbox")
        );
        assert_eq!(at("/Users/me/Documents/Books"), None);
        assert_eq!(
            at("/private/var/mobile/Containers/Shared/AppGroup/X/File Provider Storage/Books"),
            None
        );
    }
}
