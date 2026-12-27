use super::{
    DirCopyBuilder, DirCreateBuilder, DirDeleteBuilder, DirExistsBuilder, DirRemoveEmptyBuilder, DirWalkBuilder,
    PinnedDir,
};
use crate::exec::CommandExecutor;
use crate::exec::script::IntoCommand;

pub struct DirBuilder<'a> {
    pub(crate) executor: &'a CommandExecutor,
    pub(crate) path: String,
}

impl<'a> DirBuilder<'a> {
    pub fn new(executor: &'a CommandExecutor, path: impl IntoCommand) -> Self {
        Self {
            executor,
            path: path.build_str(),
        }
    }
    /// Symlink-safe operations on the names inside this directory, given by its canonical path.
    /// `path` is taken as it is, not as shell.
    pub fn pinned(self) -> PinnedDir<'a> {
        PinnedDir::new(self.executor, self.path)
    }
    pub fn create(self) -> DirCreateBuilder<'a> {
        DirCreateBuilder::new(self.executor, self.path)
    }
    pub fn exists(self) -> DirExistsBuilder<'a> {
        DirExistsBuilder::new(self.executor, self.path)
    }
    pub fn delete(self) -> DirDeleteBuilder<'a> {
        DirDeleteBuilder::new(self.executor, self.path)
    }
    pub fn copy_to(self, target: impl IntoCommand) -> DirCopyBuilder<'a> {
        DirCopyBuilder::new(self.executor, self.path, target)
    }
    pub fn walk(self) -> DirWalkBuilder<'a> {
        DirWalkBuilder::new(self.executor, self.path)
    }
    pub fn remove_if_empty(self) -> DirRemoveEmptyBuilder<'a> {
        DirRemoveEmptyBuilder::new(self.executor, self.path)
    }
}
