//! Injectable host capabilities.
//!
//! A [`Capabilities`] bundle lets an embedder replace pieces of the shell's
//! interaction with the outside world. Today it carries the [`FileSystem`] the
//! shell reads and writes through; an embedder that virtualizes storage (for a
//! WebAssembly sandbox, say) supplies its own implementation, while the default
//! [`NativeFileSystem`] preserves the shell's ordinary behavior on the host.
//!
//! The bundle lives on the [`Shell`](crate::Shell) behind [`Arc`]s, so cloning
//! a shell -- which happens for every subshell, pipeline stage, and command
//! substitution -- only bumps reference counts.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use crate::openfiles::OpenFile;

/// The kind of a filesystem entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileType {
    /// A regular file.
    File,
    /// A directory.
    Directory,
    /// A symbolic link.
    Symlink,
    /// A block device.
    BlockDevice,
    /// A character device.
    CharDevice,
    /// A named pipe (FIFO).
    Fifo,
    /// A socket.
    Socket,
    /// Any other kind of entry.
    Other,
}

/// Metadata describing a filesystem entry.
///
/// This is a portable subset of the platform's stat information. The `mode`
/// field holds Unix permission and mode bits when the backing filesystem has
/// them, and is `0` otherwise; predicates that inspect it (setuid/setgid/sticky)
/// therefore report `false` on filesystems without a Unix mode.
#[derive(Clone, Debug)]
pub struct Metadata {
    /// The kind of entry.
    pub file_type: FileType,
    /// The length of the entry, in bytes.
    pub len: u64,
    /// The last modification time, if known.
    pub modified: Option<SystemTime>,
    /// Unix mode bits (permissions plus setuid/setgid/sticky), or `0` if the
    /// backing filesystem does not have them.
    pub mode: u32,
    /// The owning user id, or `0` if unavailable.
    pub uid: u32,
    /// The owning group id, or `0` if unavailable.
    pub gid: u32,
    /// The device id containing the entry, or `0` if unavailable.
    pub device: u64,
    /// The inode number of the entry, or `0` if unavailable.
    pub inode: u64,
}

impl Metadata {
    /// Returns true if the entry is a directory.
    #[must_use]
    pub fn is_dir(&self) -> bool {
        self.file_type == FileType::Directory
    }

    /// Returns true if the entry is a regular file.
    #[must_use]
    pub fn is_file(&self) -> bool {
        self.file_type == FileType::File
    }

    /// Returns true if the entry is a symbolic link.
    #[must_use]
    pub fn is_symlink(&self) -> bool {
        self.file_type == FileType::Symlink
    }
}

/// An entry yielded when reading a directory.
#[derive(Clone, Debug)]
pub struct DirEntry {
    /// The full path to the entry.
    pub path: PathBuf,
    /// The final component of the entry's path.
    pub file_name: std::ffi::OsString,
    /// The kind of entry, if it could be determined without a further lookup.
    pub file_type: Option<FileType>,
}

const S_ISUID: u32 = 0o4000;
const S_ISGID: u32 = 0o2000;
const S_ISVTX: u32 = 0o1000;

/// How a file should be opened.
///
/// This is a portable, *inspectable* counterpart to [`std::fs::OpenOptions`].
/// The standard type exposes only setters -- there is no stable way to ask it
/// what was requested -- so a [`FileSystem`] other than the native one could
/// not act on one. The fields are public because this type is a plain
/// description of intent with no invariants to uphold.
///
/// Use [`to_std`](Self::to_std) to obtain the standard type when the backing
/// store really is the host filesystem.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OpenOptions {
    /// Open for reading.
    pub read: bool,
    /// Open for writing.
    pub write: bool,
    /// Write by appending to the end of the file, rather than at the current
    /// position. Implies [`write`](Self::write).
    pub append: bool,
    /// Truncate the file to zero length when opening it.
    pub truncate: bool,
    /// Create the file if it does not already exist.
    pub create: bool,
    /// Create the file, failing if it already exists. Implies
    /// [`create`](Self::create).
    pub create_new: bool,
}

impl OpenOptions {
    /// Returns options with every flag unset.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            read: false,
            write: false,
            append: false,
            truncate: false,
            create: false,
            create_new: false,
        }
    }

    /// Returns options that open an existing file for reading.
    #[must_use]
    pub const fn read_only() -> Self {
        Self {
            read: true,
            ..Self::new()
        }
    }

    /// Returns true if the options request any form of write access.
    #[must_use]
    pub const fn is_writing(&self) -> bool {
        self.write || self.append
    }

    /// Returns the equivalent [`std::fs::OpenOptions`], for backends layered
    /// over the host filesystem.
    #[must_use]
    pub fn to_std(&self) -> std::fs::OpenOptions {
        let mut options = std::fs::OpenOptions::new();
        options
            .read(self.read)
            .write(self.write)
            .append(self.append)
            .truncate(self.truncate)
            .create(self.create)
            .create_new(self.create_new);
        options
    }
}

/// A filesystem the shell reads and writes through.
///
/// Implementors provide the core queries ([`metadata`](FileSystem::metadata),
/// [`read_dir`](FileSystem::read_dir), [`open`](FileSystem::open), ...) and the
/// access checks, which cannot be derived from metadata because they depend on
/// the identity of the caller. The remaining predicates have default
/// implementations computed from [`metadata`](FileSystem::metadata); a backend
/// may override them where it can answer more directly.
pub trait FileSystem: Send + Sync {
    /// Returns metadata for the entry at `path`, following symbolic links.
    fn metadata(&self, path: &Path) -> io::Result<Metadata>;

    /// Returns metadata for the entry at `path` without following a final
    /// symbolic link.
    fn symlink_metadata(&self, path: &Path) -> io::Result<Metadata>;

    /// Reads the entries of the directory at `path`.
    fn read_dir(&self, path: &Path) -> io::Result<Vec<DirEntry>>;

    /// Opens the file at `path` with the given options, yielding an open file
    /// the shell can read from or write to.
    fn open(&self, path: &Path, options: OpenOptions) -> io::Result<OpenFile>;

    /// Returns true if the entry at `path` is readable by the current user.
    fn readable(&self, path: &Path) -> bool;

    /// Returns true if the entry at `path` is writable by the current user.
    fn writable(&self, path: &Path) -> bool;

    /// Returns true if the entry at `path` is executable by the current user.
    fn executable(&self, path: &Path) -> bool;

    /// Resolves an owned path to the actual on-disk executable file it names,
    /// if any. On most platforms this returns the path unchanged when it is
    /// executable; a backend may resolve it further (e.g. appending a Windows
    /// `PATHEXT` extension). Returns `None` if no executable is found.
    fn resolve_executable(&self, path: PathBuf) -> Option<PathBuf> {
        if self.executable(&path) {
            Some(path)
        } else {
            None
        }
    }

    /// Returns true if an entry exists at `path`.
    fn exists(&self, path: &Path) -> bool {
        self.metadata(path).is_ok()
    }

    /// Returns true if `path` exists and is a directory.
    fn is_dir(&self, path: &Path) -> bool {
        self.metadata(path).is_ok_and(|m| m.is_dir())
    }

    /// Returns true if `path` exists and is a regular file.
    fn is_file(&self, path: &Path) -> bool {
        self.metadata(path).is_ok_and(|m| m.is_file())
    }

    /// Returns true if `path` exists and is a symbolic link (the final path
    /// component is not followed).
    fn is_symlink(&self, path: &Path) -> bool {
        self.symlink_metadata(path).is_ok_and(|m| m.is_symlink())
    }

    /// Returns true if `path` exists and is a block device.
    fn exists_and_is_block_device(&self, path: &Path) -> bool {
        self.metadata(path)
            .is_ok_and(|m| m.file_type == FileType::BlockDevice)
    }

    /// Returns true if `path` exists and is a character device.
    fn exists_and_is_char_device(&self, path: &Path) -> bool {
        self.metadata(path)
            .is_ok_and(|m| m.file_type == FileType::CharDevice)
    }

    /// Returns true if `path` exists and is a FIFO (named pipe).
    fn exists_and_is_fifo(&self, path: &Path) -> bool {
        self.metadata(path)
            .is_ok_and(|m| m.file_type == FileType::Fifo)
    }

    /// Returns true if `path` exists and is a socket.
    fn exists_and_is_socket(&self, path: &Path) -> bool {
        self.metadata(path)
            .is_ok_and(|m| m.file_type == FileType::Socket)
    }

    /// Returns true if `path` exists and has the setgid bit set.
    fn exists_and_is_setgid(&self, path: &Path) -> bool {
        self.metadata(path).is_ok_and(|m| m.mode & S_ISGID != 0)
    }

    /// Returns true if `path` exists and has the setuid bit set.
    fn exists_and_is_setuid(&self, path: &Path) -> bool {
        self.metadata(path).is_ok_and(|m| m.mode & S_ISUID != 0)
    }

    /// Returns true if `path` exists and has the sticky bit set.
    fn exists_and_is_sticky_bit(&self, path: &Path) -> bool {
        self.metadata(path).is_ok_and(|m| m.mode & S_ISVTX != 0)
    }

    /// Returns the device id and inode number for `path`.
    fn device_and_inode(&self, path: &Path) -> io::Result<(u64, u64)> {
        let m = self.metadata(path)?;
        Ok((m.device, m.inode))
    }
}

/// The default [`FileSystem`], backed by the host platform.
///
/// Every operation delegates to the standard library and the platform helpers
/// in [`crate::sys::fs`], so a shell using this backend behaves exactly as it
/// did before capabilities were introduced.
#[derive(Clone, Default)]
pub struct NativeFileSystem;

impl NativeFileSystem {
    fn convert(md: &std::fs::Metadata) -> Metadata {
        Metadata {
            file_type: convert_file_type(md.file_type()),
            len: md.len(),
            modified: md.modified().ok(),
            mode: native_mode(md),
            uid: native_uid(md),
            gid: native_gid(md),
            device: native_device(md),
            inode: native_inode(md),
        }
    }
}

impl FileSystem for NativeFileSystem {
    fn metadata(&self, path: &Path) -> io::Result<Metadata> {
        std::fs::metadata(path).map(|md| Self::convert(&md))
    }

    fn symlink_metadata(&self, path: &Path) -> io::Result<Metadata> {
        std::fs::symlink_metadata(path).map(|md| Self::convert(&md))
    }

    fn read_dir(&self, path: &Path) -> io::Result<Vec<DirEntry>> {
        let mut entries = Vec::new();
        for entry in std::fs::read_dir(path)? {
            let entry = entry?;
            entries.push(DirEntry {
                path: entry.path(),
                file_name: entry.file_name(),
                file_type: entry.file_type().ok().map(convert_file_type),
            });
        }
        Ok(entries)
    }

    fn open(&self, path: &Path, options: OpenOptions) -> io::Result<OpenFile> {
        options.to_std().open(path).map(OpenFile::from)
    }

    // Access checks delegate to the platform's `access(2)`-based helpers so
    // that ACLs and the real caller identity are honored, matching the shell's
    // long-standing behavior.
    fn readable(&self, path: &Path) -> bool {
        use crate::sys::fs::PathExt as _;
        path.readable()
    }

    fn writable(&self, path: &Path) -> bool {
        use crate::sys::fs::PathExt as _;
        path.writable()
    }

    fn executable(&self, path: &Path) -> bool {
        use crate::sys::fs::PathExt as _;
        path.executable()
    }

    fn resolve_executable(&self, path: PathBuf) -> Option<PathBuf> {
        // Delegates to the platform helper, which on Windows resolves the
        // actual on-disk file by appending a `PATHEXT` extension.
        crate::sys::fs::resolve_executable(path)
    }
}

fn convert_file_type(ft: std::fs::FileType) -> FileType {
    if ft.is_dir() {
        FileType::Directory
    } else if ft.is_file() {
        FileType::File
    } else if ft.is_symlink() {
        FileType::Symlink
    } else {
        native_special_file_type(ft)
    }
}

#[cfg(unix)]
fn native_special_file_type(ft: std::fs::FileType) -> FileType {
    use std::os::unix::fs::FileTypeExt as _;
    if ft.is_block_device() {
        FileType::BlockDevice
    } else if ft.is_char_device() {
        FileType::CharDevice
    } else if ft.is_fifo() {
        FileType::Fifo
    } else if ft.is_socket() {
        FileType::Socket
    } else {
        FileType::Other
    }
}

#[cfg(not(unix))]
const fn native_special_file_type(_ft: std::fs::FileType) -> FileType {
    FileType::Other
}

#[cfg(unix)]
fn native_mode(md: &std::fs::Metadata) -> u32 {
    use std::os::unix::fs::MetadataExt as _;
    md.mode()
}

#[cfg(not(unix))]
const fn native_mode(_md: &std::fs::Metadata) -> u32 {
    0
}

#[cfg(unix)]
fn native_device(md: &std::fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt as _;
    md.dev()
}

#[cfg(not(unix))]
const fn native_device(_md: &std::fs::Metadata) -> u64 {
    0
}

#[cfg(unix)]
fn native_uid(md: &std::fs::Metadata) -> u32 {
    use std::os::unix::fs::MetadataExt as _;
    md.uid()
}

#[cfg(not(unix))]
const fn native_uid(_md: &std::fs::Metadata) -> u32 {
    0
}

#[cfg(unix)]
fn native_gid(md: &std::fs::Metadata) -> u32 {
    use std::os::unix::fs::MetadataExt as _;
    md.gid()
}

#[cfg(not(unix))]
const fn native_gid(_md: &std::fs::Metadata) -> u32 {
    0
}

#[cfg(unix)]
fn native_inode(md: &std::fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt as _;
    md.ino()
}

#[cfg(not(unix))]
const fn native_inode(_md: &std::fs::Metadata) -> u64 {
    0
}

/// A request to run a resolved external command.
///
/// Handed to an [`Executor`] when a command name resolves to something outside
/// the shell's builtins and functions. The request owns its data so the
/// executor may run asynchronously without borrowing the shell.
pub struct ExecRequest {
    /// The user-facing command name (argv[0] as written).
    pub command_name: String,
    /// The resolved path the command name mapped to.
    pub resolved_path: PathBuf,
    /// The command's arguments, excluding argv[0].
    pub args: Vec<String>,
    /// The environment exported to the command, as name/value pairs.
    pub env: Vec<(String, String)>,
    /// The working directory the command should run in.
    pub cwd: PathBuf,
    /// The file descriptors the command should run with (stdio and beyond).
    pub fds: crate::openfiles::OpenFiles,
}

/// A command an [`Executor`] has started but that has not yet finished.
///
/// This is what lets an executor overlap a command with the shell's own work.
/// A pipeline starts every stage before waiting on any of them, so an executor
/// that could only return finished results would serialize stages the shell
/// intended to run concurrently -- and a stage writing into a pipe nobody is
/// draining yet would deadlock rather than merely run slowly.
///
/// A pending execution can be waited for, and nothing else. Unlike a child
/// process it has no process identity, so it cannot be signalled or suspended;
/// the shell treats it the way it treats an asynchronous task rather than a
/// job that job control can stop.
pub struct PendingExec(
    futures::future::BoxFuture<
        'static,
        Result<crate::results::ExecutionResult, crate::error::Error>,
    >,
);

impl PendingExec {
    /// Wraps the future that resolves once the command finishes.
    #[must_use]
    pub fn new(
        future: impl std::future::Future<
            Output = Result<crate::results::ExecutionResult, crate::error::Error>,
        > + Send
        + 'static,
    ) -> Self {
        Self(Box::pin(future))
    }

    /// Waits for the command to finish.
    ///
    /// # Errors
    ///
    /// Returns whatever error the executor reports for the command.
    pub async fn wait(self) -> Result<crate::results::ExecutionResult, crate::error::Error> {
        self.0.await
    }
}

impl std::fmt::Debug for PendingExec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PendingExec").finish_non_exhaustive()
    }
}

/// The outcome of offering a command to an [`Executor`].
pub enum ExecDisposition {
    /// The executor ran the command to completion; this is its result.
    Completed(crate::results::ExecutionResult),
    /// The executor started the command, which is still running.
    ///
    /// Prefer this to [`Completed`](Self::Completed) whenever the executor can
    /// overlap the command with the shell's own work; see [`PendingExec`] for
    /// why a pipeline depends on the distinction.
    Started(PendingExec),
    /// The executor declined to run the command; the shell should fall back to
    /// launching it as an ordinary external process.
    NotHandled,
}

/// Runs external commands on the shell's behalf.
///
/// An embedder supplies an executor to intercept command execution -- for
/// example, to route a resolved `python3` to an in-process interpreter inside a
/// sandbox. The default [`NoExecutor`] declines every command, so the shell
/// launches external processes exactly as it otherwise would.
pub trait Executor: Send + Sync {
    /// Offers `request` to the executor. Returning
    /// [`ExecDisposition::NotHandled`] lets the shell fall back to ordinary
    /// external execution.
    fn exec(
        &self,
        request: ExecRequest,
    ) -> futures::future::BoxFuture<'_, Result<ExecDisposition, crate::error::Error>>;
}

/// The default [`Executor`], which declines every command so that external
/// commands are launched as ordinary processes.
#[derive(Clone, Default)]
pub struct NoExecutor;

impl Executor for NoExecutor {
    fn exec(
        &self,
        _request: ExecRequest,
    ) -> futures::future::BoxFuture<'_, Result<ExecDisposition, crate::error::Error>> {
        Box::pin(async move { Ok(ExecDisposition::NotHandled) })
    }
}

/// Creates the pipes the shell connects its own parts with.
///
/// A pipeline's stages, a coprocess, a process substitution, a here-document
/// and a command substitution are all wired up with these. An embedder that
/// runs commands somewhere the shell's own address space cannot reach --
/// another process, or a sibling WebAssembly instance -- has to supply the
/// pipes too, because a pipe the shell allocated privately is not something it
/// could hand over.
///
/// # Reads may report `WouldBlock`
///
/// An implementation is *not* required to block a reader until data arrives. It
/// may return [`io::ErrorKind::WouldBlock`] when the buffer is empty and a
/// writer is still live, and the shell copes: an async reader yields and
/// retries.
///
/// That latitude is load-bearing rather than a convenience. Command
/// substitution spawns the writing task and then immediately begins reading, so
/// on a single-threaded runtime the writer only runs when the reader yields --
/// a reader that blocked instead would deadlock against a task it is itself
/// preventing from running. An implementation whose writers always live on
/// another thread may block safely; one whose writers may be tasks on the
/// shell's own runtime must not.
pub trait Pipes: Send + Sync {
    /// Returns a connected pair, read end first.
    ///
    /// # Errors
    ///
    /// Fails if the pipe cannot be created.
    fn pipe(&self) -> io::Result<(OpenFile, OpenFile)>;
}

/// The default [`Pipes`], backed by the platform's own pipe primitive.
#[derive(Clone, Default)]
pub struct NativePipes;

impl Pipes for NativePipes {
    fn pipe(&self) -> io::Result<(OpenFile, OpenFile)> {
        let (reader, writer) = crate::sys::pipes::pipe()?;
        Ok((reader.into(), writer.into()))
    }
}

/// A bundle of injectable host capabilities carried by a [`Shell`](crate::Shell).
#[derive(Clone)]
pub struct Capabilities {
    /// The filesystem the shell reads and writes through.
    pub filesystem: Arc<dyn FileSystem>,
    /// The executor consulted before launching external commands.
    pub executor: Arc<dyn Executor>,
    /// The source of the pipes the shell wires its own parts together with.
    pub pipes: Arc<dyn Pipes>,
}

impl Capabilities {
    /// Returns capabilities backed entirely by the host platform.
    #[must_use]
    pub fn native() -> Self {
        Self {
            filesystem: Arc::new(NativeFileSystem),
            executor: Arc::new(NoExecutor),
            pipes: Arc::new(NativePipes),
        }
    }
}

impl Default for Capabilities {
    fn default() -> Self {
        Self::native()
    }
}

impl std::fmt::Debug for Capabilities {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Capabilities").finish_non_exhaustive()
    }
}
