//! The files of versions of a library item, read from where they are: whole
//! files that the folder holds, and everything else block by block from the
//! folder and the chunk store. Nothing is written for it.

use std::collections::{HashMap, HashSet};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::{Arc, OnceLock};

use udm_core::{
    BlobRef, BlobSource, ContentHash, Error, ErrorKind, FileEntry, FileTree, Manifest, OpContext, RelPath, Result,
    TreeFile,
};
use udm_manifest::FolderBlobs;
use udm_platform::SafeRoot;
use udm_storage::ChunkStore;

use crate::Inner;
use crate::items::{self, ItemRecord, OnDisk};

/// Where the content of an item can be read from on this computer.
pub(super) struct Here {
    folder: Option<Folder>,
    /// `None` if it cannot be opened, for example on a drive that is not
    /// connected. The folder may still hold everything.
    store: Option<Arc<ChunkStore>>,
}

struct Folder {
    root: SafeRoot,
    /// What it holds now.
    found: Arc<Manifest>,
    /// Which of its files has which content.
    files: HashMap<ContentHash, usize>,
    /// Only needed for files that it does not have as a whole.
    blocks: OnceLock<FolderBlobs>,
}

impl Folder {
    fn new(root: &Path, found: Arc<Manifest>) -> Result<Self> {
        let files = found.files.iter().enumerate().map(|(at, file)| (file.hash, at)).collect();
        Ok(Self { root: SafeRoot::open(root)?, found, files, blocks: OnceLock::new() })
    }

    fn blocks(&self) -> Result<&FolderBlobs> {
        if let Some(blocks) = self.blocks.get() {
            return Ok(blocks);
        }
        let blocks = FolderBlobs::new(self.root.path(), self.found.clone())?;
        Ok(self.blocks.get_or_init(|| blocks))
    }
}

impl Here {
    /// Looks at the folder of the item as it is now, if it is there.
    pub(super) fn of(engine: &Inner, item: &ItemRecord, ctx: &OpContext) -> Result<Self> {
        let folder = match item.is_present() {
            true => Some(Folder::new(item.root(), items::scan::read_folder(engine, item, ctx)?)?),
            false => None,
        };
        let store = engine.store().inspect_err(|error| tracing::warn!(%error, "kept files cannot be read")).ok();
        Ok(Self { folder, store })
    }

    /// The version that the folder of the item stands for: the installed one as
    /// long as nothing of it was changed, and behind add-ons also after that.
    /// Otherwise it is whatever the folder holds, as somebody would get it who
    /// was given the folder.
    pub(super) fn current(&self, engine: &Inner, item: &ItemRecord) -> Result<Arc<Manifest>> {
        let gone = || Error::new(ErrorKind::NotFound, format!("{} is not there any more", item.path().display()));
        let folder = self.folder.as_ref().ok_or_else(gone)?;
        let installation = &item.installation;
        let with_add_ons = installation.applied_build != installation.base_build;
        if with_add_ons || items::observe::on_disk(engine, item) == OnDisk::Installed {
            // The user's own files beside it are not part of it.
            if let Some(installed) = items::base(engine, item)? {
                return Ok(installed);
            }
        }
        Ok(folder.found.clone())
    }

    /// Reads one block, checked against its hash.
    fn read(&self, blob: &BlobRef) -> Result<Vec<u8>> {
        let missing = || Error::new(ErrorKind::MissingData, "a part of this version is not on this computer");
        let stored = || self.store.as_ref().map_or_else(|| Err(missing()), |store| store.read(blob));
        match self.folder.as_ref().and_then(|folder| folder.blocks.get()).filter(|blocks| blocks.contains(blob)) {
            // A file of the folder can have changed since it was looked at.
            Some(blocks) => blocks.read(blob).or_else(|error| stored().map_err(|_| error)),
            None => stored(),
        }
    }
}

/// How a file of the version is read.
enum Place {
    /// As this file of the folder, wherever that lies.
    Whole(usize),
    /// Put together from blocks. Where each of them ends in the file.
    Blocks(Arc<[u64]>),
    /// Not all of it is on this computer.
    Nowhere,
}

/// The files of one version.
pub(super) struct VersionFiles {
    list: Arc<Manifest>,
    /// For each file of the list.
    places: Vec<Place>,
    here: Arc<Here>,
}

impl VersionFiles {
    pub(super) fn new(here: Arc<Here>, list: Arc<Manifest>) -> Result<Self> {
        let whole = |file: &FileEntry| here.folder.as_ref()?.files.get(&file.hash).copied();
        let found: Vec<Option<usize>> = list.files.iter().map(whole).collect();
        let apart = || list.files.iter().zip(&found).filter(|(_, whole)| whole.is_none()).map(|(file, _)| file);
        let blocks = match &here.folder {
            Some(folder) if apart().next().is_some() => Some(folder.blocks()?),
            _ => None,
        };
        // Asked for together: one at a time takes minutes for a large version.
        let wanted = apart().flat_map(blobs).filter(|blob| !blocks.is_some_and(|blocks| blocks.contains(blob)));
        let missing: HashSet<BlobRef> = match &here.store {
            Some(store) => store.missing(wanted.collect())?.into_iter().collect(),
            None => wanted.collect(),
        };
        let place = |(file, whole): (&FileEntry, &Option<usize>)| match whole {
            Some(at) => Place::Whole(*at),
            None if blobs(file).any(|blob| missing.contains(&blob)) => Place::Nowhere,
            None => Place::Blocks(file.located_chunks().map(|(at, chunk)| at + u64::from(chunk.len)).collect()),
        };
        let places = list.files.iter().zip(&found).map(place).collect();
        Ok(Self { list, places, here })
    }

    /// Whether all of the version can be had.
    pub(super) fn is_complete(&self) -> bool {
        self.places.iter().all(|place| !matches!(place, Place::Nowhere))
    }
}

fn blobs(file: &FileEntry) -> impl Iterator<Item = BlobRef> + '_ {
    file.chunks.iter().map(|chunk| BlobRef { hash: chunk.hash, len: chunk.len })
}

impl FileTree for VersionFiles {
    fn open(&self, path: &RelPath) -> Result<Box<dyn TreeFile>> {
        let gone = || Error::new(ErrorKind::NotFound, format!("{path} of this version is not on this computer"));
        let index = self.list.files.binary_search_by(|file| file.path.cmp(path)).map_err(|_| gone())?;
        match (&self.places[index], &self.here.folder) {
            (Place::Whole(at), Some(folder)) => folder.root.open(&folder.found.files[*at].path),
            (Place::Blocks(ends), _) => Ok(Box::new(Assembled {
                list: self.list.clone(),
                index,
                ends: ends.clone(),
                here: self.here.clone(),
                at: 0,
                held: None,
            })),
            _ => Err(gone()),
        }
    }

    fn folder(&self) -> Option<&Path> {
        self.here.folder.as_ref().map(|folder| folder.root.path())
    }
}

/// A file put together from its blocks, one in memory at a time.
struct Assembled {
    list: Arc<Manifest>,
    /// Which file of the list it is.
    index: usize,
    /// Where each block ends.
    ends: Arc<[u64]>,
    here: Arc<Here>,
    at: u64,
    held: Option<(usize, Vec<u8>)>,
}

impl Read for Assembled {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        let block = self.ends.partition_point(|end| *end <= self.at);
        let Some(chunk) = self.list.files[self.index].chunks.get(block) else { return Ok(0) };
        if self.held.as_ref().is_none_or(|(held, _)| *held != block) {
            let blob = BlobRef { hash: chunk.hash, len: chunk.len };
            self.held = Some((block, self.here.read(&blob).map_err(io::Error::other)?));
        }
        let Some((_, bytes)) = &self.held else { return Ok(0) };
        let start = (self.at - (self.ends[block] - u64::from(chunk.len))) as usize;
        let count = into.len().min(bytes.len() - start);
        into[..count].copy_from_slice(&bytes[start..start + count]);
        self.at += count as u64;
        Ok(count)
    }
}

impl Seek for Assembled {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let at = match to {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::Current(by) => self.at.checked_add_signed(by),
            SeekFrom::End(by) => self.list.files[self.index].size.checked_add_signed(by),
        };
        self.at = at.ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        Ok(self.at)
    }
}

#[cfg(test)]
mod tests {
    use udm_core::testkit::{TEST_CHUNKING, Tree, random_bytes};

    use super::*;

    #[test]
    fn an_assembled_file_reads_like_the_file_at_any_position() {
        let content = random_bytes(3, 300_000);
        let old = Tree::new().file("f.bin", content.clone()).file("empty", "").file("gone", random_bytes(4, 9_000));
        // The folder has the same blocks in a longer file.
        let mut longer = content.clone();
        longer.extend(random_bytes(5, 50_000));
        let now = Tree::new().file("longer.bin", longer);
        let folder = now.materialize();
        let here = |store| {
            let found = Arc::new(now.manifest(TEST_CHUNKING));
            Arc::new(Here { folder: Some(Folder::new(folder.path(), found).unwrap()), store })
        };
        let list = Arc::new(old.manifest(TEST_CHUNKING));
        // Its last block is cut elsewhere, so the store has to have that one.
        let data = tempfile::tempdir().unwrap();
        let database = udm_storage::Database::open(&data.path().join("udm.db")).unwrap();
        let store = Arc::new(ChunkStore::open(&data.path().join("store"), &database).unwrap());
        let stored = VersionFiles::new(here(None), list.clone()).unwrap();
        assert!(!stored.is_complete());
        let path = RelPath::parse("f.bin").unwrap();
        assert_eq!(stored.open(&path).err().map(|error| error.kind()), Some(ErrorKind::NotFound));
        let last = blobs(list.file(&path).unwrap()).last().unwrap();
        udm_core::BlobSink::put(store.as_ref(), &last, &content[content.len() - last.len as usize..]).unwrap();

        let files = VersionFiles::new(here(Some(store)), list).unwrap();
        assert!(!files.is_complete(), "one file is nowhere");
        let mut file = files.open(&path).unwrap();
        let mut whole = Vec::new();
        file.read_to_end(&mut whole).unwrap();
        assert!(whole == content);
        for (at, len) in [(0, 1), (99_999, 70_000), (299_999, 1)] {
            let mut part = vec![0; len];
            file.seek(SeekFrom::Start(at)).unwrap();
            file.read_exact(&mut part).unwrap();
            assert!(part == content[at as usize..][..len], "{at}");
        }
        assert_eq!(file.read(&mut [0; 8]).unwrap(), 0, "the end");
        assert_eq!(files.open(&RelPath::parse("empty").unwrap()).unwrap().read(&mut [0; 8]).unwrap(), 0);
        for name in ["gone", "unknown"] {
            let other = RelPath::parse(name).unwrap();
            assert_eq!(files.open(&other).err().map(|error| error.kind()), Some(ErrorKind::NotFound), "{name}");
        }

        std::fs::write(folder.path().join("longer.bin"), b"something else").unwrap();
        let mut file = files.open(&path).unwrap();
        let error = file.read_to_end(&mut Vec::new()).unwrap_err();
        assert!(error.downcast::<Error>().is_ok(), "what went wrong is passed on");
    }
}
