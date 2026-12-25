//! The linked LUT folder: `.cube` files read where they are.
//!
//! A person who keeps LUTs in folders of their own, often on a network drive
//! and shared between devices, links the top folder instead of importing each
//! file. A scan lists the names, sizes and dates below it without opening a
//! file, and is saved, so the next start shows the folder before it is listed
//! again. A file is read when it is previewed or chosen; choosing it keeps a
//! copy in the [`LutStore`], so edits render while the folder is unreachable.
//!
//! Edits name a LUT by [`LutId`], which only reading the file gives. The ids
//! of files that were read are saved with the scan and hold until the file's
//! size or date changes.
//!
//! [`LutFolderSource`] is where the files come from: [`DiskLutFolder`], or
//! Android's document provider.

use super::library::{read_cube_file, read_open_file, same_name, UNNAMED_LUT};
use super::{
    parse_cube, CubeLut, LookLut, LutEntry, LutId, LutLibraryError, LutStore, MAX_CUBE_FILE_BYTES,
    MAX_LUT_NAME_CHARS,
};
use crate::file_ops::{
    move_file_to_free_name, staging_directory, sync_file, write_bytes_atomically,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Instant, UNIX_EPOCH};

/// Most LUTs listed below a linked folder; further ones are left out. Bounds
/// the memory and time of a scan.
pub const MAX_FOLDER_LUTS: usize = 20_000;
/// Most folders one scan lists, so linking a whole drive ends too.
const MAX_FOLDERS: usize = 10_000;
/// Folder levels a scan descends below the linked folder.
const MAX_FOLDER_DEPTH: usize = 16;

/// The saved scan, in the LUT store's folder. It is a cache: one that cannot
/// be read, or is another folder's, is ignored and written again.
const INDEX_FILE: &str = "folder-index.json";
const INDEX_FORMAT: &str = "CalibRaw LUT folder index";
/// Bump for every incompatible change to the index layout.
const INDEX_SCHEMA_VERSION: u32 = 1;

/// A `.cube` file below the linked folder.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct LutFile {
    /// Where it is below the linked folder, its parts separated by `/`.
    path: String,
    /// What the source opens it by, when that is not its path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    document: Option<String>,
    bytes: u64,
    /// Milliseconds since 1970, or 0 when the source does not know.
    modified: u64,
}

impl LutFile {
    pub fn path(&self) -> &str {
        &self.path
    }

    /// The source's own id of the file ([`FolderItem::document`]).
    pub fn document(&self) -> Option<&str> {
        self.document.as_deref()
    }

    /// The folder that holds it, empty for the linked folder itself.
    pub fn folder(&self) -> &str {
        self.path.rsplit_once('/').map_or("", |(folder, _)| folder)
    }

    /// The file name without its extension.
    pub fn name(&self) -> &str {
        let name = file_name(&self.path);
        name.rsplit_once('.').map_or(name, |(stem, _)| stem)
    }

    /// The name an edit records for this LUT: [`Self::name`] within the limits
    /// of a library LUT's.
    fn look_name(&self) -> String {
        let name: String = self
            .name()
            .chars()
            .map(|character| {
                if character.is_control() {
                    ' '
                } else {
                    character
                }
            })
            .take(MAX_LUT_NAME_CHARS)
            .collect();
        match name.trim() {
            "" => UNNAMED_LUT.to_owned(),
            name => name.to_owned(),
        }
    }

    /// Whether `self` is the same version of a file as `earlier`, as far as
    /// the source can tell.
    fn is_unchanged(&self, earlier: &Self) -> bool {
        self.modified != 0 && self.modified == earlier.modified && self.bytes == earlier.bytes
    }
}

/// The last part of a `/`-separated path.
fn file_name(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}

/// A folder below the linked one, or that one itself, as a source lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceFolder {
    /// Below the linked folder, its parts separated by `/`; empty for the
    /// linked folder itself.
    pub path: String,
    /// [`FolderItem::document`]; `None` for the linked folder itself.
    pub document: Option<String>,
}

/// What a folder directly holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderListing {
    pub items: Vec<FolderItem>,
    /// False when the source may hold items it did not list.
    pub complete: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderItem {
    pub name: String,
    /// The source's own id of the item, when it does not open items by path.
    pub document: Option<String>,
    pub kind: FolderItemKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FolderItemKind {
    Folder,
    File {
        bytes: u64,
        /// Milliseconds since 1970, or 0 when the source does not know.
        modified: u64,
    },
}

/// Where the files of a linked folder come from. Every call may wait for slow
/// storage, so only workers make them.
pub trait LutFolderSource: Send + Sync {
    fn list(&self, folder: &SourceFolder) -> io::Result<FolderListing>;

    fn open(&self, file: &LutFile) -> io::Result<File>;

    /// Whether [`Self::add`] can add files.
    fn can_add(&self) -> bool {
        false
    }

    /// Saves `bytes` in the folder `folder` as `<stem>.cube`, numbered when
    /// that name is taken, and returns the new item. Never replaces a file.
    fn add(&self, folder: &str, stem: &str, bytes: &[u8]) -> io::Result<FolderItem> {
        let _ = (folder, stem, bytes);
        Err(io::ErrorKind::Unsupported.into())
    }
}

/// A linked folder on a drive this computer has mounted.
pub struct DiskLutFolder {
    root: PathBuf,
}

impl DiskLutFolder {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    /// `path` below the linked folder; refuses one that would leave it.
    fn resolve(&self, path: &str) -> io::Result<PathBuf> {
        let path = Path::new(path);
        if path
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
        {
            Ok(self.root.join(path))
        } else {
            Err(io::ErrorKind::InvalidInput.into())
        }
    }
}

impl LutFolderSource for DiskLutFolder {
    /// Folders behind symbolic links are left out, as they can form a loop;
    /// linked files are listed. Names that are not Unicode are left out.
    fn list(&self, folder: &SourceFolder) -> io::Result<FolderListing> {
        let mut listing = FolderListing {
            items: Vec::new(),
            complete: true,
        };
        for entry in std::fs::read_dir(self.resolve(&folder.path)?)? {
            let Ok(entry) = entry else {
                listing.complete = false;
                continue;
            };
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            let kind = entry.file_type().and_then(|file_type| {
                if file_type.is_dir() {
                    return Ok(Some(FolderItemKind::Folder));
                }
                if !is_cube_file(&name) {
                    return Ok(None);
                }
                let metadata = if file_type.is_symlink() {
                    std::fs::metadata(entry.path())?
                } else {
                    entry.metadata()?
                };
                Ok(metadata.is_file().then(|| file_kind(&metadata)))
            });
            match kind {
                Ok(Some(kind)) => listing.items.push(FolderItem {
                    name,
                    document: None,
                    kind,
                }),
                Ok(None) => {}
                // A broken link has nothing to list.
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(_) => listing.complete = false,
            }
        }
        Ok(listing)
    }

    fn open(&self, file: &LutFile) -> io::Result<File> {
        File::open(self.resolve(&file.path)?)
    }

    fn can_add(&self) -> bool {
        true
    }

    fn add(&self, folder: &str, stem: &str, bytes: &[u8]) -> io::Result<FolderItem> {
        static NEXT_STAGING_ID: AtomicU64 = AtomicU64::new(0);
        let folder = self.resolve(folder)?;
        let staging = staging_directory(&folder).join(format!(
            ".calibraw-lut.{}.{}.tmp",
            std::process::id(),
            NEXT_STAGING_ID.fetch_add(1, Ordering::Relaxed)
        ));
        let saved = File::create_new(&staging)
            .and_then(|mut file| {
                file.write_all(bytes)?;
                sync_file(&file)
            })
            .and_then(|()| move_file_to_free_name(&staging, &folder, stem, "cube"));
        let path = match saved {
            Ok(path) => path,
            Err(error) => {
                let _ = std::fs::remove_file(&staging);
                return Err(error);
            }
        };
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or(io::ErrorKind::InvalidInput)?
            .to_owned();
        Ok(FolderItem {
            name,
            document: None,
            kind: file_kind(&std::fs::metadata(&path)?),
        })
    }
}

fn file_kind(metadata: &std::fs::Metadata) -> FolderItemKind {
    let modified = metadata
        .modified()
        .ok()
        .and_then(|modified| modified.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |since| u64::try_from(since.as_millis()).unwrap_or(0));
    FolderItemKind::File {
        bytes: metadata.len(),
        modified,
    }
}

fn is_cube_file(name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, extension)| extension.eq_ignore_ascii_case("cube"))
}

/// What a scan could not list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FolderScan {
    /// Folders that could not be read, or not completely. The LUTs known in
    /// them stay listed.
    pub unread_folders: usize,
    /// The scan stopped at [`MAX_FOLDER_LUTS`] or another limit.
    pub limited: bool,
}

/// The linked folder. Clones share one state; every method that says so may
/// wait for storage and is for workers only.
#[derive(Clone)]
pub struct LutFolder {
    inner: Arc<FolderInner>,
}

struct FolderInner {
    /// Names the linked folder in the saved index.
    identity: String,
    source: Box<dyn LutFolderSource>,
    store: LutStore,
    /// Set once the saved index was read, which the first worker does.
    restored: OnceLock<()>,
    /// The folder is no longer linked: jobs still running for it stop, and
    /// no longer save its index over the next folder's.
    closed: AtomicBool,
    /// A leaf lock, held for lookups and never while a file is read or
    /// written, so the UI thread may take it.
    contents: Mutex<FolderContents>,
    /// Held while the index is written, so an older state never replaces a
    /// newer one. Only workers take it, before `contents`.
    saving: Mutex<()>,
}

#[derive(Default)]
struct FolderContents {
    /// Sorted by [`sort_key`].
    files: Arc<Vec<LutFile>>,
    /// The LUTs of the files that were read, by path.
    ids: HashMap<String, LutId>,
    /// The last read failed as reads from a missing drive do. Looking for the
    /// LUTs of photos then ends at once instead of waiting for each file.
    unreachable: bool,
}

impl FolderContents {
    fn file(&self, path: &str) -> Option<&LutFile> {
        self.files.iter().find(|file| file.path == path)
    }

    fn insert(&mut self, file: LutFile) {
        let files = Arc::make_mut(&mut self.files);
        files.retain(|listed| listed.path != file.path);
        let key = sort_key(&file);
        let index = files.partition_point(|listed| sort_key(listed) < key);
        files.insert(index, file);
    }
}

/// Sorts by path without regard to case.
fn sort_key(file: &LutFile) -> (String, String) {
    (file.path.to_lowercase(), file.path.clone())
}

#[derive(Deserialize, Serialize)]
struct IndexDocument {
    format: String,
    schema_version: u32,
    folder: String,
    files: Vec<IndexedFile>,
}

#[derive(Deserialize, Serialize)]
struct IndexedFile {
    #[serde(flatten)]
    file: LutFile,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    id: Option<LutId>,
}

impl LutFolder {
    /// The folder `source` lists, whose chosen LUTs are kept in `store`.
    /// `identity` tells it from other folders in the saved index.
    pub fn new(identity: String, source: Box<dyn LutFolderSource>, store: LutStore) -> Self {
        Self {
            inner: Arc::new(FolderInner {
                identity,
                source,
                store,
                restored: OnceLock::new(),
                closed: AtomicBool::new(false),
                contents: Mutex::default(),
                saving: Mutex::new(()),
            }),
        }
    }

    /// Ends the use of this folder: scans and searches still running stop.
    pub fn close(&self) {
        self.inner.closed.store(true, Ordering::Release);
    }

    /// Every LUT known in the folder, sorted by path. Each change makes a new
    /// list, so a caller can tell whether it has seen this one.
    pub fn files(&self) -> Arc<Vec<LutFile>> {
        Arc::clone(&self.contents().files)
    }

    /// The LUT in the file `path`, once it was read.
    pub fn id_of(&self, path: &str) -> Option<LutId> {
        self.contents().ids.get(path).copied()
    }

    /// The files known to be LUT `id`.
    pub fn paths_of(&self, id: LutId) -> Vec<String> {
        let contents = self.contents();
        let known = contents.ids.iter().filter(|(_, known)| **known == id);
        let mut paths: Vec<String> = known.map(|(path, _)| path.clone()).collect();
        paths.sort_unstable();
        paths
    }

    /// The LUT in the file `path` if it was read recently.
    pub fn cached(&self, path: &str) -> Option<Arc<CubeLut>> {
        self.inner.store.cached(self.id_of(path)?)
    }

    pub fn can_add(&self) -> bool {
        self.inner.source.can_add()
    }

    /// Lists the LUTs of the last saved scan, unless that was done. For
    /// workers; every other method for workers does it first.
    pub fn restore(&self) {
        self.inner.restored.get_or_init(|| {
            let path = self.index_path();
            let document = match read_index(&path) {
                Ok(document) => document,
                Err(LutLibraryError::Io(error)) if error.kind() == io::ErrorKind::NotFound => {
                    return
                }
                Err(error) => {
                    log::warn!("ignoring the saved LUT folder index: {error}");
                    return;
                }
            };
            if document.folder != self.inner.identity {
                return;
            }
            let mut ids = HashMap::new();
            let files = document
                .files
                .into_iter()
                .map(|indexed| {
                    if let Some(id) = indexed.id {
                        ids.insert(indexed.file.path.clone(), id);
                    }
                    indexed.file
                })
                .collect();
            let mut contents = self.contents();
            contents.files = Arc::new(files);
            contents.ids = ids;
        });
    }

    /// Lists the folder again. For workers.
    ///
    /// The known LUTs stay when the folder itself cannot be read, and when it
    /// lists none any more: a drive that is not mounted leaves an empty folder.
    pub fn rescan(&self) -> Result<FolderScan, LutLibraryError> {
        self.restore();
        let started = Instant::now();
        let scanned = match scan(self.inner.source.as_ref(), &self.inner.closed) {
            Ok(scanned) => scanned,
            Err(error) => {
                self.contents().unreachable = true;
                return Err(error.into());
            }
        };
        if self.inner.closed.load(Ordering::Acquire) {
            return Ok(FolderScan::default());
        }
        let known = self.files();
        if scanned.files.is_empty() && !known.is_empty() {
            self.contents().unreachable = true;
            return Err(LutLibraryError::Io(io::Error::new(
                io::ErrorKind::NotFound,
                "the folder is empty; its drive may not be connected",
            )));
        }
        let mut files = scanned.files;
        let listed: HashSet<&str> = files.iter().map(|file| file.path.as_str()).collect();
        let unlisted: Vec<LutFile> = known
            .iter()
            .filter(|file| {
                !listed.contains(file.path.as_str())
                    && scanned.unread.iter().any(|folder| is_below(file, folder))
            })
            .cloned()
            .collect();
        files.extend(unlisted);
        files.sort_by_cached_key(sort_key);
        let earlier: HashMap<&str, &LutFile> = known
            .iter()
            .map(|file| (file.path.as_str(), file))
            .collect();
        let unchanged: HashSet<&str> = files
            .iter()
            .filter(|file| {
                earlier
                    .get(file.path.as_str())
                    .is_some_and(|earlier| file.is_unchanged(earlier))
            })
            .map(|file| file.path.as_str())
            .collect();
        {
            let mut contents = self.contents();
            contents
                .ids
                .retain(|path, _| unchanged.contains(path.as_str()));
            drop(unchanged);
            contents.files = Arc::new(files);
            contents.unreachable = false;
        }
        self.save_index();
        crate::diagnostics::record(format!(
            "LUT folder scan listed {} LUTs in {:.3}s; {} folders unread",
            self.files().len(),
            started.elapsed().as_secs_f64(),
            scanned.unread.len()
        ));
        Ok(FolderScan {
            unread_folders: scanned.unread.len(),
            limited: scanned.limited,
        })
    }

    /// The LUT in the file `path`, for a preview: nothing is kept on disk.
    /// For workers.
    pub fn load(&self, path: &str) -> Result<Arc<CubeLut>, LutLibraryError> {
        self.restore();
        if let Some(id) = self.id_of(path) {
            if let Ok(lut) = self.inner.store.load(id) {
                return Ok(lut);
            }
        }
        let lut = Arc::new(parse_cube(&self.read(path)?)?);
        self.learn(path, lut.id());
        self.inner.store.remember(Arc::clone(&lut));
        Ok(lut)
    }

    /// The LUT in the file `path` for an edit, with a copy kept in the store.
    /// For workers.
    pub fn choose(&self, path: &str) -> Result<LutEntry, LutLibraryError> {
        self.restore();
        let name = self
            .contents()
            .file(path)
            .map(LutFile::look_name)
            .ok_or(LutLibraryError::Io(io::ErrorKind::NotFound.into()))?;
        let held = self
            .id_of(path)
            .filter(|id| self.inner.store.holds(*id))
            .and_then(|id| self.inner.store.load(id).ok());
        let lut = match held {
            Some(lut) => lut,
            None => {
                let lut = self.inner.store.keep(&self.read(path)?)?;
                self.learn(path, lut.id());
                self.save_index();
                lut
            }
        };
        Ok(LutEntry {
            id: lut.id(),
            name,
            size: lut.size(),
        })
    }

    /// The LUT of an edit that the store does not hold, such as one edited on
    /// another device with the same folder: the file known to be it, or else
    /// one of its name. A copy is kept. For workers.
    pub fn find(&self, look: &LookLut) -> Result<Arc<CubeLut>, LutLibraryError> {
        self.restore();
        let mut known = Vec::new();
        let mut named = Vec::new();
        {
            let contents = self.contents();
            if contents.unreachable {
                return Err(LutLibraryError::NotFound(look.id));
            }
            for file in contents.files.iter() {
                match contents.ids.get(&file.path) {
                    Some(id) if *id == look.id => known.push(file.path.clone()),
                    None if same_name(&file.look_name(), &look.name) => {
                        named.push(file.path.clone());
                    }
                    _ => {}
                }
            }
        }
        self.first_match(known.into_iter().chain(named), look.id, |_| {
            !self.contents().unreachable
        })?
        .ok_or(LutLibraryError::NotFound(look.id))
    }

    /// Reads every file whose LUT is not known yet until one is LUT `id`, for
    /// a file that was renamed. A copy is kept. `progress` takes the files
    /// read and the files to read. `None` when no file is, or when
    /// `cancelled`. For workers.
    pub fn search(
        &self,
        id: LutId,
        cancelled: &AtomicBool,
        mut progress: impl FnMut(usize, usize),
    ) -> Result<Option<Arc<CubeLut>>, LutLibraryError> {
        self.restore();
        let paths: Vec<String> = {
            let contents = self.contents();
            contents
                .files
                .iter()
                .filter(|file| {
                    contents
                        .ids
                        .get(&file.path)
                        .is_none_or(|known| *known == id)
                })
                .map(|file| file.path.clone())
                .collect()
        };
        let total = paths.len();
        let found = self.first_match(paths, id, |read| {
            progress(read, total);
            !cancelled.load(Ordering::Acquire) && !self.contents().unreachable
        })?;
        if found.is_none() && self.contents().unreachable {
            return Err(LutLibraryError::Io(io::ErrorKind::NotConnected.into()));
        }
        Ok(found)
    }

    /// Adds a copy of the `.cube` file at `source`, picked as `file_name`, to
    /// the folder `folder` and returns its path there. A file of that name with
    /// the same LUT is not added again. The next scan saves the index with it.
    /// For workers.
    pub fn add_file(
        &self,
        folder: &str,
        source: &Path,
        file_name: &str,
    ) -> Result<String, LutLibraryError> {
        self.restore();
        let bytes = read_cube_file(source)?;
        let id = parse_cube(&bytes)?.id();
        let stem = Path::new(file_name)
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or(UNNAMED_LUT);
        let same = child_path(folder, &format!("{stem}.cube"));
        if self.contents().file(&same).is_some() && self.load(&same).is_ok_and(|lut| lut.id() == id)
        {
            return Ok(same);
        }
        let item = self.inner.source.add(folder, stem, &bytes)?;
        let path = child_path(folder, &item.name);
        let FolderItemKind::File { bytes, modified } = item.kind else {
            return Err(LutLibraryError::Io(io::ErrorKind::InvalidData.into()));
        };
        self.contents().insert(LutFile {
            path: path.clone(),
            document: item.document,
            bytes,
            modified,
        });
        self.learn(&path, id);
        Ok(path)
    }

    /// Saves the known LUTs for the next start. A failure costs that start a
    /// scan and is only logged.
    fn save_index(&self) {
        let _saving = self
            .inner
            .saving
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if self.inner.closed.load(Ordering::Acquire) {
            return;
        }
        let files = {
            let contents = self.contents();
            contents
                .files
                .iter()
                .map(|file| IndexedFile {
                    file: file.clone(),
                    id: contents.ids.get(&file.path).copied(),
                })
                .collect()
        };
        let document = IndexDocument {
            format: INDEX_FORMAT.to_owned(),
            schema_version: INDEX_SCHEMA_VERSION,
            folder: self.inner.identity.clone(),
            files,
        };
        let saved = serde_json::to_vec(&document)
            .map_err(io::Error::from)
            .and_then(|bytes| write_bytes_atomically(&self.index_path(), &bytes));
        if let Err(error) = saved {
            log::warn!("could not save the LUT folder index: {error}");
        }
    }

    /// Reads `paths` in turn until one holds LUT `id`, and keeps a copy of it.
    /// `proceed` takes the number of files read so far and ends the search
    /// when it returns false. Files that cannot be read are passed over.
    fn first_match(
        &self,
        paths: impl IntoIterator<Item = String>,
        id: LutId,
        mut proceed: impl FnMut(usize) -> bool,
    ) -> Result<Option<Arc<CubeLut>>, LutLibraryError> {
        let mut found = None;
        let mut learned = false;
        for (read, path) in paths.into_iter().enumerate() {
            if self.inner.closed.load(Ordering::Acquire) || !proceed(read) {
                break;
            }
            let bytes = match self.read(&path) {
                Ok(bytes) => bytes,
                Err(error) => {
                    log::warn!("could not read the LUT file {path}: {error}");
                    continue;
                }
            };
            let read_id = LutId::of_bytes(&bytes);
            self.learn(&path, read_id);
            learned = true;
            if read_id == id {
                found = Some(self.inner.store.keep(&bytes)?);
                break;
            }
        }
        if learned {
            self.save_index();
        }
        Ok(found)
    }

    fn read(&self, path: &str) -> Result<Vec<u8>, LutLibraryError> {
        let file = self
            .contents()
            .file(path)
            .cloned()
            .ok_or(LutLibraryError::Io(io::ErrorKind::NotFound.into()))?;
        let read = self
            .inner
            .source
            .open(&file)
            .map_err(LutLibraryError::from)
            .and_then(|open| read_open_file(open, MAX_CUBE_FILE_BYTES));
        // A file that is gone or not permitted says nothing about the others.
        self.contents().unreachable = matches!(
            &read,
            Err(LutLibraryError::Io(error)) if !matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
            )
        );
        read
    }

    fn learn(&self, path: &str, id: LutId) {
        self.contents().ids.insert(path.to_owned(), id);
    }

    fn index_path(&self) -> PathBuf {
        self.inner.store.folder().join(INDEX_FILE)
    }

    fn contents(&self) -> MutexGuard<'_, FolderContents> {
        // Every change leaves complete values, so the contents stay valid
        // after a panic elsewhere.
        self.inner
            .contents
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

fn read_index(path: &Path) -> Result<IndexDocument, LutLibraryError> {
    let document: IndexDocument = serde_json::from_reader(io::BufReader::new(File::open(path)?))
        .map_err(|error| LutLibraryError::InvalidIndex(error.to_string()))?;
    if document.format != INDEX_FORMAT || document.schema_version != INDEX_SCHEMA_VERSION {
        return Err(LutLibraryError::InvalidIndex(
            "it has another layout".to_owned(),
        ));
    }
    Ok(document)
}

struct ScannedFolder {
    files: Vec<LutFile>,
    /// Folders that could not be read, or not completely.
    unread: Vec<String>,
    limited: bool,
}

/// Lists the LUTs below the linked folder. Fails when that folder itself
/// cannot be read. Stops early once `closed`.
fn scan(source: &dyn LutFolderSource, closed: &AtomicBool) -> io::Result<ScannedFolder> {
    let mut scanned = ScannedFolder {
        files: Vec::new(),
        unread: Vec::new(),
        limited: false,
    };
    let root = SourceFolder {
        path: String::new(),
        document: None,
    };
    let mut pending = vec![(root, 0)];
    let mut folders = 1;
    while let Some((folder, depth)) = pending.pop() {
        if closed.load(Ordering::Acquire) {
            break;
        }
        let listing = match source.list(&folder) {
            Ok(listing) => listing,
            Err(error) if depth == 0 => return Err(error),
            Err(error) => {
                log::warn!("could not read the LUT folder {}: {error}", folder.path);
                scanned.unread.push(folder.path);
                continue;
            }
        };
        for item in listing.items {
            // Hidden files include the `._` companions macOS leaves on network
            // drives, which are named like the LUT but hold none.
            if item.name.starts_with('.') || item.name.contains('/') {
                continue;
            }
            let path = child_path(&folder.path, &item.name);
            match item.kind {
                FolderItemKind::Folder if depth < MAX_FOLDER_DEPTH && folders < MAX_FOLDERS => {
                    folders += 1;
                    let folder = SourceFolder {
                        path,
                        document: item.document,
                    };
                    pending.push((folder, depth + 1));
                }
                FolderItemKind::Folder => scanned.limited = true,
                FolderItemKind::File { .. } if !is_cube_file(&item.name) => {}
                FolderItemKind::File { .. } if scanned.files.len() >= MAX_FOLDER_LUTS => {
                    scanned.limited = true;
                    return Ok(scanned);
                }
                FolderItemKind::File { bytes, modified } => scanned.files.push(LutFile {
                    path,
                    document: item.document,
                    bytes,
                    modified,
                }),
            }
        }
        if !listing.complete {
            scanned.unread.push(folder.path);
        }
    }
    Ok(scanned)
}

/// The path of the item `name` in the folder `folder`.
fn child_path(folder: &str, name: &str) -> String {
    if folder.is_empty() {
        name.to_owned()
    } else {
        format!("{folder}/{name}")
    }
}

/// Whether `file` is in `folder` or a folder below it.
fn is_below(file: &LutFile, folder: &str) -> bool {
    folder.is_empty()
        || file
            .path
            .strip_prefix(folder)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// Where the LUTs of edits come from: the store, then the linked folder.
/// Loading waits for storage, so only workers do it.
#[derive(Clone)]
pub struct LutSources {
    store: LutStore,
    folder: Option<LutFolder>,
}

impl LutSources {
    pub fn new(store: LutStore, folder: Option<LutFolder>) -> Self {
        Self { store, folder }
    }

    pub fn store(&self) -> &LutStore {
        &self.store
    }

    /// The LUT of an edit; one only the linked folder has is kept in the store
    /// from now on.
    pub fn load(&self, look: &LookLut) -> Result<Arc<CubeLut>, LutLibraryError> {
        match (self.store.load(look.id), &self.folder) {
            (Err(LutLibraryError::NotFound(_)), Some(folder)) => folder.find(look),
            (loaded, _) => loaded,
        }
    }
}
