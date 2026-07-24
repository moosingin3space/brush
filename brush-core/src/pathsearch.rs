//! Path searching utilities.

use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
};

use crate::caps::{FileSystem, FileType};

/// Encapsulates the result of a path search.
pub struct ExecutablePathSearch<'a, PI, N> {
    fs: &'a dyn FileSystem,
    paths: VecDeque<PI>,
    filename: N,
}

impl<PI, N> Iterator for ExecutablePathSearch<'_, PI, N>
where
    PI: AsRef<Path>,
    N: AsRef<Path>,
{
    type Item = PathBuf;

    fn next(&mut self) -> Option<Self::Item> {
        while let Some(path) = self.paths.pop_front() {
            let path = PathBuf::from(path.as_ref()).join(self.filename.as_ref());
            // Skip directories outright, then ask the filesystem to resolve
            // the path to an actual executable file (which, on Windows, may
            // involve appending a PATHEXT extension). The helper takes
            // ownership so Unix — where no resolution is needed — can return
            // the path unchanged without allocating.
            if self.fs.is_dir(&path) {
                continue;
            }
            if let Some(resolved) = self.fs.resolve_executable(path) {
                return Some(resolved);
            }
        }
        None
    }
}

pub(crate) struct ExecutablePathPrefixSearch<'a, PI> {
    fs: &'a dyn FileSystem,
    paths: VecDeque<PI>,
    queued_items: VecDeque<PathBuf>,
    filename_prefix: String,
    case_insensitive: bool,
}

impl<PI> Iterator for ExecutablePathPrefixSearch<'_, PI>
where
    PI: AsRef<Path>,
{
    type Item = PathBuf;

    fn next(&mut self) -> Option<Self::Item> {
        // If we already found some items and queued them, then yield one now.
        if let Some(item) = self.queued_items.pop_front() {
            return Some(item);
        }

        while let Some(path) = self.paths.pop_front() {
            let path = PathBuf::from(path.as_ref());

            if let Ok(entries) = self.fs.read_dir(&path) {
                for entry in entries {
                    if let Ok(mut filename) = entry.file_name.into_string() {
                        if self.case_insensitive {
                            filename = filename.to_ascii_lowercase();
                        }

                        if !filename.starts_with(&self.filename_prefix) {
                            continue;
                        }
                    }

                    let entry_path = entry.path;
                    match entry.file_type {
                        Some(FileType::File) if self.fs.executable(&entry_path) => {
                            self.queued_items.push_back(entry_path);
                        }
                        Some(FileType::Symlink) if self.fs.executable(&entry_path) => {
                            self.queued_items.push_back(entry_path);
                        }
                        _ => {}
                    }
                }
            }
            if let Some(item) = self.queued_items.pop_front() {
                return Some(item);
            }
        }

        None
    }
}

/// Search for the given executable name in the provided paths.
///
/// # Arguments
///
/// * `fs` - The filesystem to search within.
/// * `paths` - An iterator over the paths to search.
/// * `filename` - The name of the executable file to search for.
pub fn search_for_executable<P, PI, N>(
    fs: &dyn FileSystem,
    paths: P,
    filename: N,
) -> ExecutablePathSearch<'_, PI, N>
where
    P: Iterator<Item = PI>,
    PI: AsRef<Path>,
    N: AsRef<Path>,
{
    ExecutablePathSearch {
        fs,
        paths: paths.collect(),
        filename,
    }
}

pub(crate) fn search_for_executable_with_prefix<'a, P, PI>(
    fs: &'a dyn FileSystem,
    paths: P,
    filename_prefix: &str,
    case_insensitive: bool,
) -> ExecutablePathPrefixSearch<'a, PI>
where
    P: Iterator<Item = PI>,
    PI: AsRef<Path>,
{
    let stored_prefix = if case_insensitive {
        filename_prefix.to_ascii_lowercase()
    } else {
        filename_prefix.into()
    };

    ExecutablePathPrefixSearch {
        fs,
        paths: paths.collect(),
        queued_items: VecDeque::new(),
        filename_prefix: stored_prefix,
        case_insensitive,
    }
}
