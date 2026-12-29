use crate::exec::CommandExecutor;

pub mod command;
pub mod usage;

pub use command::DiskCommandBuilder;
pub use usage::{FolderUsageBuilder, MountUsageBuilder};

pub struct DiskCli<'a> {
    pub(crate) executor: &'a CommandExecutor,
}

impl<'a> DiskCli<'a> {
    pub fn list_mounts(&self) -> DiskCommandBuilder<'a> {
        DiskCommandBuilder::new(self.executor, "df", vec!["-h".to_string()])
    }
    pub fn mount_usage(&self) -> MountUsageBuilder<'a> {
        MountUsageBuilder::new(self.executor)
    }
    /// The sizes of one folder's children.
    pub fn folder_usage(&self, path: impl Into<String>) -> FolderUsageBuilder<'a> {
        FolderUsageBuilder::new(self.executor, path.into())
    }
    pub fn partitions(&self) -> DiskCommandBuilder<'a> {
        DiskCommandBuilder::new(self.executor, "lsblk", vec![])
    }
}
