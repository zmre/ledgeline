//! Where an open folder's files are read and written: the disk, or the vault
//! a host app hands over (iOS, where every access is coordinated with the
//! folder's file provider and a file may not be on the device yet).
//! Everything that opens the folder's files asks here, so nothing goes
//! around the host's vault.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ledgeline_core::vault::{LocalVault, Vault};
use mbr_core::vault::{AvailabilityProbe, LocalVault as MbrLocalVault};

/// An open folder's files.
#[derive(Debug, Clone)]
pub(crate) enum Storage {
    /// A folder on this computer's disk.
    Disk(PathBuf),
    /// A host's vault over the folder.
    #[cfg_attr(not(feature = "mobile"), allow(dead_code))]
    Host {
        /// Reads and writes the books.
        vault: Arc<dyn Vault>,
        /// How MBR's own vault tells a file that isn't downloaded.
        mbr_probe: Option<AvailabilityProbe>,
    },
}

impl Storage {
    /// The folder.
    pub(crate) fn root(&self) -> &Path {
        match self {
            Self::Disk(root) => root,
            Self::Host { vault, .. } => vault.root(),
        }
    }

    /// The vault the books are read and entries are written through. On disk
    /// it follows links out of the folder, under Ledgeline's guards, and is a
    /// fresh one per call: asking a vault to follow a link is remembered by
    /// it.
    pub(crate) fn books(&self) -> Arc<dyn Vault> {
        match self {
            Self::Disk(root) => Arc::new(LocalVault::new(root).following_links_out()),
            Self::Host { vault, .. } => Arc::clone(vault),
        }
    }

    /// The vault the folder's own settings are read through: on disk, one
    /// that never leaves the folder.
    pub(crate) fn settings(&self) -> Arc<dyn Vault> {
        match self {
            Self::Disk(root) => Arc::new(LocalVault::new(root)),
            Self::Host { vault, .. } => Arc::clone(vault),
        }
    }

    /// Where MBR's requests for files not on the device go: the host's vault.
    /// `None` when no file is ever missing that way.
    pub(crate) fn downloads(&self) -> Option<Arc<dyn Vault>> {
        match self {
            Self::Host {
                vault,
                mbr_probe: Some(_),
            } => Some(Arc::clone(vault)),
            _ => None,
        }
    }

    /// MBR's own vault over the folder.
    pub(crate) fn mbr(&self) -> MbrLocalVault {
        let local = MbrLocalVault::new(self.root());
        match self {
            Self::Host {
                mbr_probe: Some(probe),
                ..
            } => local.with_availability_probe(*probe),
            _ => local,
        }
    }
}
