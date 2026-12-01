//! `.akpak` game pack container.
//!
//! The container is little-endian. A 10-byte header holds the magic `APAK`, a
//! `u16` version, and a `u32` entry count. It is followed by one fixed 32-byte
//! table-of-contents entry per file: `path_offset: u64`, `data_offset: u64`,
//! `length: u64`, `compression: u8`, and seven reserved zero bytes, with
//! offsets measured from the start of the file. `length` is the stored length,
//! so for a compressed entry it is the size of the zstd frame, not of the
//! decompressed bytes (the frame embeds that size). The compression byte is 0
//! for a raw entry and 1 for a zstd frame; it was reserved zero in the
//! original v1 layout, so a raw pack is byte-for-byte unchanged and only a
//! pack that actually uses mode 1 needs a reader that knows it.
//! [`PackWriter::compress_entries`] zstd-compresses the entries a caller does
//! not exempt, on a worker pool; an entry never grows, so a frame smaller than
//! the raw bytes is required. The payload area then holds the NUL-terminated
//! UTF-8 paths in entry order, followed by the entry data. Entries whose
//! stored bytes and compression mode are identical share one blob: the data
//! is written once, at the first entry in entry order that has it, and every
//! later entry's table-of-contents range points back at it. Every other entry
//! is laid out in entry order with no padding. The reader only bounds-checks
//! each range, so ranges may coincide; a room folder copied between player
//! variants or stages therefore costs no extra data. Writers sort entries by
//! ASCII-lowercased path so output is byte-deterministic for a given libzstd
//! build; readers key entries by ASCII-lowercased path while preserving the
//! original path strings. Both the writer and the reader reject unsafe paths
//! (absolute, `..` components, backslashes, NUL bytes or empty), so a pack can
//! never name a file outside its pack root.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, anyhow, bail};

use crate::budget;
use crate::manifest;

/// Magic bytes at the start of every pack.
pub const MAGIC: [u8; 4] = *b"APAK";

/// Pack format version written and accepted by this module.
pub const VERSION: u16 = 1;

/// The zstd compression level `compress_entries` uses.
///
/// Fixed from an experiment over the RE1 pack's 518 MB of compressible
/// entries on the 4-core reference machine. Full-conversion wall clock: 2.0 s
/// raw (770.2 MB), 2.5 s at level 3 (487.7 MB), 3.8 s at level 6 (479.9 MB)
/// and 5.0 s at level 9 (478.5 MB). Higher levels buy almost nothing until
/// level 19, whose larger window saves 16 MB more for over a minute extra, so
/// six sits at the knee of the size/time curve. The container exposes no
/// strength knob.
pub const ZSTD_LEVEL: i32 = 6;

/// Size of the fixed pack header.
const HEADER_LEN: usize = 10;

/// Size of one table-of-contents entry.
const ENTRY_LEN: usize = 32;

/// How one entry's bytes are stored in the pack.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Compression {
    /// The entry is stored as-is (table-of-contents mode 0).
    None,
    /// The entry is a zstd frame (table-of-contents mode 1).
    Zstd,
}

impl Compression {
    /// The mode byte written to the table of contents.
    fn mode(self) -> u8 {
        match self {
            Self::None => 0,
            Self::Zstd => 1,
        }
    }

    /// Parse a table-of-contents mode byte.
    fn from_mode(mode: u8) -> Result<Self> {
        match mode {
            0 => Ok(Self::None),
            1 => Ok(Self::Zstd),
            other => bail!("unsupported compression mode {other}"),
        }
    }
}

/// One entry's compression result: its index and, when the frame paid for
/// itself, the compressed bytes. An `Err` aborts the compression pass.
type CompressResult = (usize, Result<Option<Vec<u8>>>);

/// Builds an `.akpak` pack from named byte blobs held in memory.
///
/// A pack too large to hold whose entry paths are known up front is written
/// with [`stream_pack`] instead, which lays out the same bytes.
#[derive(Debug, Default)]
pub struct PackWriter {
    entries: Vec<WriterEntry>,
    /// ASCII-lowercased entry paths, for O(1) duplicate detection.
    seen: HashSet<String>,
}

/// One entry being assembled.
#[derive(Debug)]
struct WriterEntry {
    path: String,
    /// The bytes as added; replaced by the zstd frame once compressed.
    /// Entries added through [`PackWriter::add_shared`] with one allocation
    /// share it, and are compressed once.
    data: Arc<Vec<u8>>,
    /// Plain (uncompressed) byte count, kept after compression replaces
    /// `data` so the conversion report can still name both sizes.
    plain_len: usize,
    compression: Compression,
}

/// Entry order and offsets of a serialized pack.
struct SerializeLayout {
    /// Number of entries, as written in the header.
    entry_count: u32,
    /// Lowercased path and entry index per output position.
    order: Vec<(String, usize)>,
    /// Per entry, the entry whose blob it shares, from [`PackWriter::sharing`].
    sharing: Vec<Option<usize>>,
    /// The fixed-size table of contents.
    toc: Vec<u8>,
}

/// One writer entry with both its plain and stored sizes, as reported by
/// [`PackWriter::entries`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WrittenEntry<'a> {
    path: &'a str,
    plain_len: usize,
    stored_len: usize,
    compressed: bool,
    shared_with: Option<&'a str>,
}

impl<'a> WrittenEntry<'a> {
    /// The entry path as added.
    pub fn path(self) -> &'a str {
        self.path
    }

    /// Plain (uncompressed) size in bytes.
    pub fn plain_len(self) -> usize {
        self.plain_len
    }

    /// Size in bytes as it will be stored: the zstd frame size for a
    /// compressed entry, the plain size for a raw one.
    pub fn stored_len(self) -> usize {
        self.stored_len
    }

    /// Whether the entry is stored as a zstd frame.
    pub fn compressed(self) -> bool {
        self.compressed
    }

    /// The path of the earlier entry whose identical blob this entry reuses,
    /// when its own bytes are not written.
    pub fn shared_with(self) -> Option<&'a str> {
        self.shared_with
    }
}

impl PackWriter {
    /// Create a writer with no entries.
    pub fn new() -> Self {
        Self::default()
    }

    /// Add one entry.
    ///
    /// Paths must be non-empty and relative, must not contain backslashes,
    /// NUL bytes or `..` components, and must be unique ignoring ASCII case.
    pub fn add(&mut self, path: &str, data: Vec<u8>) -> Result<()> {
        self.add_shared(path, Arc::new(data))
    }

    /// Add one entry as another pack stores it ([`Pack::read_stored`]): a
    /// zstd frame (`zstd`) is kept as it is, so copying a pack's entries never
    /// compresses them again, and [`Self::compress_entries`] skips it. Its
    /// plain size is the frame's declared content size, else its stored size.
    pub fn add_stored(&mut self, path: &str, data: Vec<u8>, zstd: bool) -> Result<()> {
        if !zstd {
            return self.add(path, data);
        }
        let plain_len = match zstd::zstd_safe::get_frame_content_size(&data) {
            Ok(Some(size)) => usize::try_from(size).unwrap_or(data.len()),
            _ => data.len(),
        };
        self.add(path, data)?;
        let entry = self.entries.last_mut().expect("the entry just added");
        entry.compression = Compression::Zstd;
        entry.plain_len = plain_len;
        Ok(())
    }

    /// Add one entry whose bytes may be shared with other entries: every
    /// entry added with a clone of the same `Arc` holds one copy in memory and
    /// is compressed once. The written pack is the same as adding each copy
    /// with [`PackWriter::add`], since identical blobs are shared on write
    /// either way.
    pub fn add_shared(&mut self, path: &str, data: Arc<Vec<u8>>) -> Result<()> {
        validate_path(path)?;
        if !self.seen.insert(path.to_ascii_lowercase()) {
            bail!("duplicate pack entry: {path}");
        }
        self.entries.push(WriterEntry {
            path: path.to_owned(),
            plain_len: data.len(),
            data,
            compression: Compression::None,
        });
        Ok(())
    }

    /// Compress every raw entry `keep_raw` does not exempt with zstd at
    /// [`ZSTD_LEVEL`], on up to `jobs` scoped workers (clamped to 1..=entries;
    /// entries already stored zstd are skipped).
    ///
    /// `keep_raw` names the paths whose data is already compressed (films,
    /// PNG and WebP images, `ogg` audio) and would only waste conversion time;
    /// it runs on the worker threads and is consulted only for raw entries. An
    /// entry is stored compressed only when the frame is smaller than the raw
    /// bytes and the plain data fits [`budget::MAX_ZSTD_OUTPUT`], the reader's
    /// decompression cap, so an entry can never grow and every written pack
    /// reads back. Returns how many entries ended up compressed.
    ///
    /// Workers run to completion before any entry is replaced, and the results
    /// are applied in entry order, so a failed pass leaves every entry raw and
    /// a successful one is byte-deterministic for a given libzstd build
    /// whatever the worker count or scheduling. The pass holds the raw entries
    /// and every compressed frame at once, so its peak memory is the plain
    /// pack size plus the compressed pack size.
    pub fn compress_entries(
        &mut self,
        jobs: usize,
        keep_raw: impl Fn(&str) -> bool + Sync,
    ) -> Result<usize> {
        self.compress_entries_reporting(jobs, keep_raw, |_| {})
    }

    /// [`PackWriter::compress_entries`] reporting the pass through `on_entry`:
    /// it is called on the worker threads, in completion order, once for every
    /// entry a worker claims — whether the entry was compressed or skipped
    /// (already zstd, exempt or over the cap), so a caller that begins a phase
    /// over [`PackWriter::len`] always reaches its total.
    pub fn compress_entries_reporting(
        &mut self,
        jobs: usize,
        keep_raw: impl Fn(&str) -> bool + Sync,
        on_entry: impl Fn(&str) + Sync,
    ) -> Result<usize> {
        self.compress_entries_capped(jobs, keep_raw, budget::MAX_ZSTD_OUTPUT, on_entry)
    }

    /// [`PackWriter::compress_entries`] with an explicit plain-size cap, for
    /// the unit tests, and a per-entry reporter.
    fn compress_entries_capped(
        &mut self,
        jobs: usize,
        keep_raw: impl Fn(&str) -> bool + Sync,
        cap: usize,
        on_entry: impl Fn(&str) + Sync,
    ) -> Result<usize> {
        if self.entries.is_empty() {
            return Ok(0);
        }
        let jobs = jobs.clamp(1, self.entries.len());
        // An entry sharing an earlier entry's allocation takes that entry's
        // frame instead of compressing the same bytes again.
        let mut first: HashMap<*const Vec<u8>, usize> = HashMap::new();
        let alias: Vec<Option<usize>> = self
            .entries
            .iter()
            .enumerate()
            .map(|(index, entry)| {
                let owner = *first.entry(Arc::as_ptr(&entry.data)).or_insert(index);
                (owner != index).then_some(owner)
            })
            .collect();
        let next = AtomicUsize::new(0);
        let results: Mutex<Vec<CompressResult>> = Mutex::new(Vec::new());
        std::thread::scope(|scope| {
            for _ in 0..jobs {
                scope.spawn(|| {
                    loop {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        let Some(entry) = self.entries.get(index) else {
                            return;
                        };
                        // The reader refuses to decompress beyond its cap, so
                        // an over-cap entry stays raw and keeps reading back;
                        // an exempt or already-compressed entry is left as-is.
                        if entry.compression == Compression::None
                            && alias[index].is_none()
                            && !keep_raw(&entry.path)
                            && entry.data.len() <= cap
                        {
                            let compressed = zstd_frame(&entry.data)
                                .with_context(|| format!("failed to zstd-compress {}", entry.path));
                            results
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner)
                                .push((index, compressed));
                        }
                        on_entry(&entry.path);
                    }
                });
            }
        });

        let mut count = 0;
        let mut results = results
            .into_inner()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        results.sort_by_key(|(index, _)| *index);
        // Move the frames out first: a failed pass leaves every entry exactly
        // as it was, because nothing is replaced until every result succeeded.
        let mut frames = Vec::with_capacity(results.len());
        for (index, result) in results {
            frames.push((index, result?));
        }
        for (index, frame) in frames {
            if let Some(frame) = frame {
                self.entries[index].data = Arc::new(frame);
                self.entries[index].compression = Compression::Zstd;
                count += 1;
            }
        }
        // Owners precede their aliases, so each owner is final by now.
        for (index, owner) in alias.into_iter().enumerate() {
            if let Some(owner) = owner
                && self.entries[owner].compression == Compression::Zstd
            {
                self.entries[index].data = Arc::clone(&self.entries[owner].data);
                self.entries[index].compression = Compression::Zstd;
                count += 1;
            }
        }
        Ok(count)
    }

    /// The number of entries added so far.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether no entries have been added.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Every entry in insertion order — the deterministic order the caller
    /// added them (`add` requires `&mut self`, so the order cannot race) and
    /// independent of worker scheduling — with its plain and stored sizes for
    /// reporting after compression.
    pub fn entries(&self) -> impl Iterator<Item = WrittenEntry<'_>> {
        let sharing = self.sharing();
        self.entries
            .iter()
            .zip(sharing)
            .map(|(entry, owner)| WrittenEntry {
                path: &entry.path,
                plain_len: entry.plain_len,
                stored_len: entry.data.len(),
                compressed: entry.compression != Compression::None,
                shared_with: owner.map(|owner| self.entries[owner].path.as_str()),
            })
    }

    /// Per entry, the index of the entry whose stored blob it reuses, or
    /// `None` when the entry's own bytes are written.
    ///
    /// Two entries share when their stored bytes and compression mode are
    /// identical; the blob belongs to the first of them in pack order, so the
    /// output stays byte-deterministic. Entries are first grouped by mode and
    /// stored length, so only the rare same-length groups have their bytes
    /// hashed and compared.
    fn sharing(&self) -> Vec<Option<usize>> {
        let order = pack_order(self.entries.iter().map(|entry| entry.path.as_str()));
        let mut groups: HashMap<(Compression, usize), Vec<usize>> = HashMap::new();
        for (_, index) in &order {
            let entry = &self.entries[*index];
            groups
                .entry((entry.compression, entry.data.len()))
                .or_default()
                .push(*index);
        }
        let mut sharing = vec![None; self.entries.len()];
        for group in groups.values().filter(|group| group.len() > 1) {
            // Each group keeps pack order, so the first index seen with given
            // bytes is the one that sorts first.
            let mut first: HashMap<&[u8], usize> = HashMap::with_capacity(group.len());
            for &index in group {
                let owner = *first
                    .entry(self.entries[index].data.as_slice())
                    .or_insert(index);
                if owner != index {
                    sharing[index] = Some(owner);
                }
            }
        }
        sharing
    }

    /// Stored bytes saved because entries share an identical blob, and how
    /// many entries reuse another entry's blob.
    pub fn shared(&self) -> (usize, usize) {
        let mut bytes = 0;
        let mut count = 0;
        for (entry, owner) in self.entries.iter().zip(&self.sharing()) {
            if owner.is_some() {
                bytes += entry.data.len();
                count += 1;
            }
        }
        (count, bytes)
    }

    /// Total size in bytes of the serialized pack.
    pub fn pack_size(&self) -> Result<usize> {
        let count = self.entries.len();
        u32::try_from(count).context("too many pack entries")?;
        let toc_len = count
            .checked_mul(ENTRY_LEN)
            .context("pack table of contents is too large")?;
        let mut total = HEADER_LEN
            .checked_add(toc_len)
            .context("pack table of contents is too large")?;
        for (entry, owner) in self.entries.iter().zip(&self.sharing()) {
            let stored = if owner.is_some() { 0 } else { entry.data.len() };
            total = total
                .checked_add(entry.path.len() + 1)
                .and_then(|size| size.checked_add(stored))
                .context("pack data exceeds addressable size")?;
        }
        Ok(total)
    }

    /// Compute the sorted entry order and table of contents.
    fn serialize_layout(&self) -> Result<SerializeLayout> {
        let count = self.entries.len();
        let entry_count = u32::try_from(count).context("too many pack entries")?;
        let toc_len = count
            .checked_mul(ENTRY_LEN)
            .context("pack table of contents is too large")?;
        let paths_start = HEADER_LEN
            .checked_add(toc_len)
            .context("pack table of contents is too large")?;

        let order = pack_order(self.entries.iter().map(|entry| entry.path.as_str()));

        let mut data_start = paths_start;
        for (_, index) in &order {
            data_start = data_start
                .checked_add(self.entries[*index].path.len() + 1)
                .context("pack paths exceed addressable size")?;
        }

        let sharing = self.sharing();
        let mut toc = Vec::with_capacity(toc_len);
        let mut path_offset = paths_start;
        let mut data_offset = data_start;
        // Where each entry's data landed, by entry index; an owner always
        // sorts before the entries that share its blob, so it is placed first.
        let mut placed = vec![None; count];
        for (_, index) in &order {
            let entry = &self.entries[*index];
            let offset = match sharing[*index] {
                Some(owner) => placed[owner].expect("a blob owner sorts before its sharers"),
                None => {
                    let offset = data_offset;
                    placed[*index] = Some(offset);
                    data_offset = data_offset
                        .checked_add(entry.data.len())
                        .context("pack data exceeds addressable size")?;
                    offset
                }
            };
            push_toc_entry(
                &mut toc,
                path_offset,
                offset,
                entry.data.len(),
                entry.compression,
            )?;
            path_offset += entry.path.len() + 1;
        }

        Ok(SerializeLayout {
            entry_count,
            order,
            sharing,
            toc,
        })
    }

    /// Write a prepared layout to `out`.
    fn write_layout(&self, layout: &SerializeLayout, out: &mut impl Write) -> Result<()> {
        write_header(out, layout.entry_count)?;
        out.write_all(&layout.toc)?;
        for (_, index) in &layout.order {
            out.write_all(self.entries[*index].path.as_bytes())?;
            out.write_all(&[0])?;
        }
        for (_, index) in &layout.order {
            if layout.sharing[*index].is_none() {
                out.write_all(&self.entries[*index].data)?;
            }
        }
        Ok(())
    }

    /// Write the pack to `out`, sorting entries by ASCII-lowercased path.
    ///
    /// Unlike [`PackWriter::to_bytes`] this never materializes a second copy
    /// of the entry data.
    pub fn stream_to(&self, out: &mut impl Write) -> Result<()> {
        let layout = self.serialize_layout()?;
        self.write_layout(&layout, out)
    }

    /// Serialize the pack, sorting entries by ASCII-lowercased path.
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        let size = self.pack_size()?;
        let mut out = Vec::with_capacity(size);
        self.stream_to(&mut out)?;
        debug_assert_eq!(out.len(), size);
        Ok(out)
    }

    /// Serialize the pack and write it to `path`.
    ///
    /// The layout is prepared before the file is created and the bytes land in
    /// a sibling temporary file that is renamed into place once complete, so a
    /// serialization or I/O error cannot leave a truncated or partial pack
    /// behind.
    pub fn write(&self, path: &Path) -> Result<()> {
        let layout = self.serialize_layout()?;
        write_atomically(path, |file| {
            let mut out = BufWriter::new(file);
            self.write_layout(&layout, &mut out)?;
            out.flush()?;
            Ok(())
        })
    }
}

/// Write the pack at `path` through `write`, which gets a sibling temporary
/// file that is renamed into place once `write` succeeds, so an error cannot
/// leave a truncated or partial pack behind.
fn write_atomically(path: &Path, write: impl FnOnce(&mut File) -> Result<()>) -> Result<()> {
    let temp = crate::atomic::temp_path(path)?;
    let mut file =
        File::create(&temp).with_context(|| format!("failed to write pack {}", path.display()))?;
    // Removes the temporary file on every way out short of the rename, a
    // panic included.
    let mut cleanup = RemoveOnDrop(Some(&temp));
    write(&mut file).with_context(|| format!("failed to write pack {}", path.display()))?;
    drop(file);
    std::fs::rename(&temp, path)
        .with_context(|| format!("failed to move the written pack into {}", path.display()))?;
    cleanup.0 = None;
    Ok(())
}

/// Removes the file it names, if any, when dropped.
struct RemoveOnDrop<'a>(Option<&'a Path>);

impl Drop for RemoveOnDrop<'_> {
    fn drop(&mut self) {
        if let Some(path) = self.0 {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Entry indices in pack order, each with the ASCII-lowercased path it is
/// sorted by.
fn pack_order<'a>(paths: impl Iterator<Item = &'a str>) -> Vec<(String, usize)> {
    let mut order: Vec<(String, usize)> = paths
        .enumerate()
        .map(|(index, path)| (path.to_ascii_lowercase(), index))
        .collect();
    order.sort_by(|a, b| a.0.cmp(&b.0));
    order
}

/// Write the pack header for `entry_count` entries.
fn write_header(out: &mut impl Write, entry_count: u32) -> Result<()> {
    out.write_all(&MAGIC)?;
    out.write_all(&VERSION.to_le_bytes())?;
    out.write_all(&entry_count.to_le_bytes())?;
    Ok(())
}

/// Append one table-of-contents entry to `toc`.
fn push_toc_entry(
    toc: &mut Vec<u8>,
    path_offset: usize,
    data_offset: usize,
    length: usize,
    compression: Compression,
) -> Result<()> {
    toc.extend_from_slice(&to_u64(path_offset)?.to_le_bytes());
    toc.extend_from_slice(&to_u64(data_offset)?.to_le_bytes());
    toc.extend_from_slice(&to_u64(length)?.to_le_bytes());
    toc.push(compression.mode());
    toc.extend_from_slice(&[0; 7]);
    Ok(())
}

/// Zstd-compress `data` at [`ZSTD_LEVEL`], or `None` when the frame does not
/// pay for itself: an entry is kept raw rather than allowed to grow, whatever
/// the caller's policy says.
fn zstd_frame(data: &[u8]) -> Result<Option<Vec<u8>>> {
    let frame = zstd::bulk::compress(data, ZSTD_LEVEL)?;
    Ok((frame.len() < data.len()).then_some(frame))
}

/// Write a pack straight to `path` whose entry paths are all known before any
/// entry's bytes are, which keeps a gigabyte pack out of memory without a
/// second copy on disk.
///
/// `paths` follows the same rules as [`PackWriter::add`]. The entries are
/// written in ASCII-lowercased path order, so the pack is byte-identical to the
/// one [`PackWriter`] writes for the same entries after
/// [`PackWriter::compress_entries`]: `produce(index)` is called on the calling
/// thread exactly once per entry, in that order, for the bytes of
/// `paths[index]`. Up to `jobs` workers (clamped to at least one)
/// zstd-compress the entries `keep_raw` does not exempt, under the same rules
/// as [`PackWriter::compress_entries`], and a writer thread appends them to the
/// pack in order, so at most about two entries per worker are held in memory
/// at once. The table of contents is written last, once every entry's stored
/// size is known.
///
/// The pack is assembled in a sibling temporary file and renamed into place
/// only when every entry was produced and written, so an error leaves no
/// partial pack behind.
pub fn stream_pack(
    path: &Path,
    paths: &[String],
    jobs: usize,
    keep_raw: impl Fn(&str) -> bool + Sync,
    mut produce: impl FnMut(usize) -> Result<Vec<u8>>,
) -> Result<()> {
    let mut seen = HashSet::with_capacity(paths.len());
    for entry in paths {
        validate_path(entry)?;
        if !seen.insert(entry.to_ascii_lowercase()) {
            bail!("duplicate pack entry: {entry}");
        }
    }
    let entry_count = u32::try_from(paths.len()).context("too many pack entries")?;
    let order = pack_order(paths.iter().map(String::as_str));

    let toc_len = paths
        .len()
        .checked_mul(ENTRY_LEN)
        .context("pack table of contents is too large")?;
    let paths_start = HEADER_LEN
        .checked_add(toc_len)
        .context("pack table of contents is too large")?;

    write_atomically(path, |file| {
        let mut out = BufWriter::new(file);
        write_header(&mut out, entry_count)?;
        // A placeholder table of contents, rewritten once the data is in.
        out.write_all(&vec![0; toc_len])?;
        let mut path_offsets = Vec::with_capacity(order.len());
        let mut offset = paths_start;
        for (_, index) in &order {
            path_offsets.push(offset);
            out.write_all(paths[*index].as_bytes())?;
            out.write_all(&[0])?;
            offset = offset
                .checked_add(paths[*index].len() + 1)
                .context("pack paths exceed addressable size")?;
        }

        let stored = stream_entries(
            &order,
            paths,
            jobs,
            &keep_raw,
            &mut produce,
            &mut out,
            offset,
        )?;

        let mut toc = Vec::with_capacity(toc_len);
        for (path_offset, (data_offset, length, compression)) in
            path_offsets.into_iter().zip(stored)
        {
            push_toc_entry(&mut toc, path_offset, data_offset, length, compression)?;
        }
        let file = out.into_inner().map_err(|err| err.into_error())?;
        file.seek(SeekFrom::Start(HEADER_LEN as u64))?;
        file.write_all(&toc)?;
        Ok(())
    })
}

/// The plain bytes [`stream_pack`] lets wait between being produced and being
/// written, beyond the one entry always allowed through. A film runs to
/// hundreds of megabytes and films sort together, so the cap is on bytes as
/// well as on entries.
const STREAM_IN_FLIGHT_BYTES: usize = 64 << 20;

/// One streamed entry as it landed in the pack: data offset, stored length
/// and how it is stored.
type StoredEntry = (usize, usize, Compression);

/// A compressed entry on its way to the writer: its position, plain size and
/// stored bytes with their [`blob_digest`].
type Compressed = (usize, usize, Result<(Vec<u8>, Compression, [u8; 32])>);

/// The entries and plain bytes between being produced and being written.
#[derive(Default)]
struct InFlight {
    state: Mutex<InFlightState>,
    changed: std::sync::Condvar,
}

#[derive(Default)]
struct InFlightState {
    entries: usize,
    bytes: usize,
    /// The writer stopped, so nothing in flight will ever be written.
    closed: bool,
}

impl InFlight {
    fn lock(&self) -> std::sync::MutexGuard<'_, InFlightState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Wait until another entry may be produced, or `false` once the writer
    /// stopped. An entry may always be produced when nothing is in flight.
    fn wait_for_room(&self, max_entries: usize) -> bool {
        let mut state = self.lock();
        loop {
            if state.closed {
                return false;
            }
            if state.entries == 0
                || (state.entries < max_entries && state.bytes < STREAM_IN_FLIGHT_BYTES)
            {
                return true;
            }
            state = self
                .changed
                .wait(state)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
    }

    fn produced(&self, bytes: usize) {
        let mut state = self.lock();
        state.entries += 1;
        state.bytes += bytes;
    }

    fn written(&self, bytes: usize) {
        let mut state = self.lock();
        state.entries -= 1;
        state.bytes -= bytes;
        self.changed.notify_all();
    }

    fn close(&self) {
        self.lock().closed = true;
        self.changed.notify_all();
    }
}

/// Closes an [`InFlight`] when dropped, so a writer that stops for any
/// reason, a panic included, releases a producer waiting for room.
struct CloseOnDrop<'a>(&'a InFlight);

impl Drop for CloseOnDrop<'_> {
    fn drop(&mut self) {
        self.0.close();
    }
}

/// Produce, compress and append every entry of `order` to `out`, whose data
/// area starts at `data_start`, returning where each one landed in `order`
/// order.
///
/// The calling thread produces entries in order and hands them to the
/// compression workers; a writer thread puts the finished entries back in
/// order and appends them. [`InFlight`] bounds the entries and bytes between
/// being produced and being written, and every thread stops as soon as any
/// other one fails, because each sees its channel close or the writer close
/// the in-flight count.
fn stream_entries(
    order: &[(String, usize)],
    paths: &[String],
    jobs: usize,
    keep_raw: &(impl Fn(&str) -> bool + Sync),
    produce: &mut impl FnMut(usize) -> Result<Vec<u8>>,
    out: &mut (impl Write + Send),
    data_start: usize,
) -> Result<Vec<StoredEntry>> {
    use std::sync::mpsc::sync_channel;

    let jobs = jobs.clamp(1, order.len().max(1));
    let max_entries = jobs * 2;
    let in_flight = InFlight::default();
    let (work_tx, work_rx) = sync_channel::<(usize, Vec<u8>)>(jobs);
    let work_rx = Mutex::new(work_rx);
    let (done_tx, done_rx) = sync_channel::<Compressed>(max_entries);

    std::thread::scope(|scope| {
        for _ in 0..jobs {
            let done_tx = done_tx.clone();
            let work_rx = &work_rx;
            scope.spawn(move || {
                loop {
                    let next = work_rx
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .recv();
                    let Ok((position, data)) = next else {
                        return;
                    };
                    let entry = &paths[order[position].1];
                    let plain_len = data.len();
                    // A panic becomes this entry's error: the writer waits
                    // for every position in order, so a worker that died
                    // holding one would stall the whole pack.
                    // The digest is taken here too, keeping the hashing off
                    // the single writer thread.
                    let stored = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        compress_streamed(entry, data, keep_raw).map(|(data, compression)| {
                            let digest = blob_digest(&data, compression);
                            (data, compression, digest)
                        })
                    }))
                    .unwrap_or_else(|_| Err(anyhow!("compression panicked")))
                    .with_context(|| format!("failed to zstd-compress {entry}"));
                    if done_tx.send((position, plain_len, stored)).is_err() {
                        return;
                    }
                }
            });
        }
        drop(done_tx);

        let in_flight = &in_flight;
        let writer = scope.spawn(move || {
            let _close = CloseOnDrop(in_flight);
            write_in_order(order.len(), done_rx, in_flight, out, data_start)
        });

        // Produce on this thread; a closed channel or in-flight count means a
        // worker or the writer stopped, and the writer's result says why.
        let mut produced: Result<()> = Ok(());
        for (position, (_, index)) in order.iter().enumerate() {
            if !in_flight.wait_for_room(max_entries) {
                break;
            }
            match produce(*index) {
                Ok(data) => {
                    in_flight.produced(data.len());
                    if work_tx.send((position, data)).is_err() {
                        break;
                    }
                }
                Err(err) => {
                    produced = Err(err);
                    break;
                }
            }
        }
        drop(work_tx);
        let written = writer
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
        produced?;
        written
    })
}

/// The bytes to store for `entry` and how they are stored.
fn compress_streamed(
    entry: &str,
    data: Vec<u8>,
    keep_raw: &impl Fn(&str) -> bool,
) -> Result<(Vec<u8>, Compression)> {
    // The reader refuses to decompress beyond its cap, so an over-cap entry
    // stays raw and keeps reading back.
    if !keep_raw(entry)
        && data.len() <= budget::MAX_ZSTD_OUTPUT
        && let Some(frame) = zstd_frame(&data)?
    {
        return Ok((frame, Compression::Zstd));
    }
    Ok((data, Compression::None))
}

/// Append the `count` entries arriving on `done` to `out` in position order,
/// releasing each one from `in_flight` once written.
///
/// An entry whose stored bytes and compression mode match an earlier one's is
/// not written again but pointed at that entry's blob, as
/// [`PackWriter`] does. The earlier bytes are gone by then, so blobs are
/// matched by the SHA-256 digest the workers took rather than compared.
fn write_in_order(
    count: usize,
    done: std::sync::mpsc::Receiver<Compressed>,
    in_flight: &InFlight,
    out: &mut impl Write,
    data_start: usize,
) -> Result<Vec<StoredEntry>> {
    let mut stored = Vec::with_capacity(count);
    let mut waiting = HashMap::new();
    let mut blobs: HashMap<[u8; 32], usize> = HashMap::new();
    let mut offset = data_start;
    while stored.len() < count {
        let position = stored.len();
        let (plain_len, data, compression, digest) = match waiting.remove(&position) {
            Some(entry) => entry,
            None => {
                let Ok((arrived, plain_len, entry)) = done.recv() else {
                    // Production stopped early; its error is reported instead.
                    bail!("pack entries stopped arriving");
                };
                let (data, compression, digest) = entry?;
                if arrived != position {
                    waiting.insert(arrived, (plain_len, data, compression, digest));
                    continue;
                }
                (plain_len, data, compression, digest)
            }
        };
        if let Some(&owner) = blobs.get(&digest) {
            stored.push(stored[owner]);
        } else {
            blobs.insert(digest, position);
            out.write_all(&data)?;
            stored.push((offset, data.len(), compression));
            offset = offset
                .checked_add(data.len())
                .context("pack data exceeds addressable size")?;
        }
        in_flight.written(plain_len);
    }
    Ok(stored)
}

/// SHA-256 of one stored blob and its compression mode, the identity
/// [`write_in_order`] shares blobs by.
fn blob_digest(data: &[u8], compression: Compression) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update([compression.mode()]);
    hasher.update(data);
    hasher.finalize().into()
}

/// One entry of a pack, as reported by [`Pack::entries`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PackEntry<'a> {
    path: &'a str,
    size: usize,
}

impl<'a> PackEntry<'a> {
    /// The entry path with its original case and `/` separators.
    pub fn path(self) -> &'a str {
        self.path
    }

    /// The entry size in bytes as stored in the pack: the zstd frame size for
    /// a compressed entry, not the decompressed size.
    pub fn size(self) -> usize {
        self.size
    }
}

/// One table-of-contents entry resolved against the pack data.
#[derive(Debug)]
struct Entry {
    path: String,
    offset: usize,
    length: usize,
    compression: Compression,
    /// The backing file for a directory-backed pack; `None` reads `data`.
    file: Option<PathBuf>,
    /// The entry's own bytes, for one given to an open pack
    /// ([`Pack::set_files`]); read before anything else.
    held: Option<Vec<u8>>,
}

/// The asset classes a stem lookup resolves, with their replacement formats.
///
/// A loader looks an asset up by its *stem* (the entry path without its
/// extension) and one of these classes. The winning layer is decided by
/// `(load_order, id)` exactly like an exact-path lookup; within that layer the
/// first extension of the class present wins, so a higher layer's PNG beats a
/// lower layer's WebP and a mod's WebP beats its own PNG.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssetClass {
    /// Replacement art, highest priority first: `webp > png > bmp > tim > pix`.
    Image,
    /// Replacement audio, highest priority first: `ogg > wav`.
    Audio,
    /// Films, highest priority first: `mp4 > avi > mpg`. An AVI is either
    /// the shipped RE1 Cinepak film or an H.264/AAC replacement at the same
    /// path; an MPG is a shipped RE2 MPEG-1 film.
    Movie,
}

impl AssetClass {
    /// The accepted extensions, highest priority first.
    pub const fn extensions(self) -> &'static [&'static str] {
        match self {
            Self::Image => &["webp", "png", "bmp", "tim", "pix"],
            Self::Audio => &["ogg", "wav"],
            Self::Movie => &["mp4", "avi", "mpg"],
        }
    }
}

/// One resolved copy of an asset entry: its path and readable bytes.
#[derive(Debug)]
pub struct AssetCopy<'a> {
    path: &'a str,
    data: Cow<'a, [u8]>,
}

impl<'a> AssetCopy<'a> {
    /// The entry path with its original case and `/` separators.
    pub fn path(&self) -> &'a str {
        self.path
    }

    /// The readable bytes: borrowed when raw, decompressed when zstd.
    pub fn data(&self) -> &[u8] {
        &self.data
    }

    /// The entry's extension in ASCII lowercase, without the dot.
    pub fn extension(&self) -> String {
        extension_of(self.path)
    }
}

/// An asset resolved by stem through [`Pack::read_asset`].
///
/// The winning copy is the first the layered lookup finds; `shadowed` is the
/// next copy in resolution order, when one exists, so a decoder that must keep
/// the shipped geometry can read it.
#[derive(Debug)]
pub struct PackAsset<'a> {
    winner: AssetCopy<'a>,
    shadowed: Option<(&'a Pack, &'a Entry)>,
}

impl<'a> PackAsset<'a> {
    /// The winning entry's path, with its original case and extension.
    pub fn path(&self) -> &'a str {
        self.winner.path
    }

    /// The winning entry's readable bytes.
    pub fn data(&self) -> &[u8] {
        self.winner.data()
    }

    /// The winning entry's extension in ASCII lowercase, without the dot.
    pub fn extension(&self) -> String {
        self.winner.extension()
    }

    /// Read the shadowed copy the winner replaces, decompressing it on demand.
    ///
    /// The copy is the next candidate in resolution order: the winning layer's
    /// next-priority extension, or a lower layer's best, or nothing when the
    /// winner is the only copy.
    pub fn shadowed(&self) -> Result<Option<AssetCopy<'a>>> {
        let Some((layer, entry)) = self.shadowed else {
            return Ok(None);
        };
        let data = layer
            .entry_bytes(entry)
            .with_context(|| format!("failed to read asset entry {}", entry.path))?;
        Ok(Some(AssetCopy {
            path: &entry.path,
            data,
        }))
    }
}

/// The extension of an entry path in ASCII lowercase, without the dot.
///
/// Only the last path component is considered, so a directory with a dot in
/// its name cannot be mistaken for an extension.
pub fn extension_of(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    match name.rfind('.') {
        Some(dot) if dot != 0 && dot + 1 < name.len() => name[dot + 1..].to_ascii_lowercase(),
        _ => String::new(),
    }
}

/// One requested mod layer: an `.akpak` image or a mod source directory.
#[derive(Debug, Clone, Copy)]
pub struct ModLayer<'a> {
    /// The pack image or mod source directory.
    pub path: &'a Path,
    /// Explicit `--mod` layers apply even when the config disables their id.
    pub explicit: bool,
}

/// The user configuration's selection and order for discovered mods.
///
/// Explicit [`ModLayer`]s bypass the enabled/disabled filter; the order still
/// applies to every layer. A layer not named by [`LayerOptions::order`] sorts
/// after the named ones by its manifest `(load_order, id)`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LayerOptions {
    /// When `Some`, only these discovered mod ids apply; `None` applies every
    /// discovered mod not in [`LayerOptions::disabled`].
    pub enabled: Option<Vec<String>>,
    /// Discovered mod ids that never apply.
    pub disabled: Vec<String>,
    /// Mod ids in application order, first applied first.
    pub order: Vec<String>,
}

impl LayerOptions {
    /// Whether a discovered mod with `id` is selected.
    fn allows(&self, id: &str) -> bool {
        !self.disabled.iter().any(|disabled| disabled == id)
            && self
                .enabled
                .as_ref()
                .is_none_or(|enabled| enabled.iter().any(|enabled| enabled == id))
    }

    /// The configured application rank of `id`, when it is named.
    fn rank(&self, id: &str) -> Option<usize> {
        self.order.iter().position(|ordered| ordered == id)
    }
}

/// Read only a pack image's `manifest.toml`, without loading the asset
/// payload. The launcher lists a directory of packs and needs their id,
/// name, version and conversion revision; opening a 486 MB image just for
/// that would be wasteful.
pub fn read_manifest(path: &Path) -> Result<Option<manifest::Manifest>> {
    let mut file = std::fs::File::open(path)
        .with_context(|| format!("failed to read pack {}", path.display()))?;
    let len = file
        .metadata()
        .with_context(|| format!("failed to read pack {}", path.display()))?
        .len();
    if len < HEADER_LEN as u64 {
        bail!("pack is smaller than the header");
    }
    let mut header = [0u8; HEADER_LEN];
    file.read_exact(&mut header)
        .with_context(|| format!("failed to read pack {}", path.display()))?;
    if header[..4] != MAGIC {
        bail!("pack magic is not APAK");
    }
    let version = u16::from_le_bytes([header[4], header[5]]);
    if version != VERSION {
        bail!("unsupported pack version {version}");
    }
    let entry_count = u32::from_le_bytes([header[6], header[7], header[8], header[9]]) as usize;
    budget::check_len(entry_count, budget::MAX_PACK_ENTRIES, "pack entry count")?;
    let toc_len = entry_count
        .checked_mul(ENTRY_LEN)
        .context("pack entry count overflows the address space")?;
    if (HEADER_LEN + toc_len) as u64 > len {
        bail!("pack table of contents is truncated");
    }
    let mut toc = vec![0u8; toc_len];
    file.read_exact(&mut toc)
        .with_context(|| format!("failed to read pack {}", path.display()))?;

    // Paths sit in the payload area, NUL-terminated; a path this long is
    // already invalid for the container.
    const MAX_PATH_BYTES: u64 = 4096;
    let mut found = None;
    for index in 0..entry_count {
        let entry = &toc[index * ENTRY_LEN..(index + 1) * ENTRY_LEN];
        let path_offset = read_u64(entry, 0)?;
        let data_offset = read_u64(entry, 8)?;
        let length = budget::check_len_u64(
            read_u64(entry, 16)?,
            budget::MAX_ENTRY_BYTES,
            &format!("entry {index} length"),
        )?;
        let length = usize::try_from(length).context("entry length does not fit in memory")?;
        let compression =
            Compression::from_mode(entry[24]).map_err(|err| anyhow!("entry {index} has {err}"))?;
        if path_offset >= len {
            bail!("entry {index} path offset {path_offset} is out of bounds");
        }
        let available = (len - path_offset).min(MAX_PATH_BYTES);
        let mut text = vec![0u8; available as usize];
        file.seek(SeekFrom::Start(path_offset))
            .with_context(|| format!("failed to read pack {}", path.display()))?;
        file.read_exact(&mut text)
            .with_context(|| format!("failed to read pack {}", path.display()))?;
        let Some(nul) = text.iter().position(|&byte| byte == 0) else {
            bail!("entry {index} path is not NUL-terminated");
        };
        let name = std::str::from_utf8(&text[..nul])
            .with_context(|| format!("entry {index} path is not valid UTF-8"))?;
        if name.eq_ignore_ascii_case(manifest::ENTRY) {
            found = Some((data_offset, length, compression));
            break;
        }
    }

    let Some((data_offset, length, compression)) = found else {
        return Ok(None);
    };
    let end = data_offset
        .checked_add(length as u64)
        .with_context(|| "manifest.toml data range overflows")?;
    if end > len {
        bail!("manifest.toml data range {data_offset}..{end} is out of bounds");
    }
    let mut data = vec![0u8; length];
    file.seek(SeekFrom::Start(data_offset))
        .with_context(|| format!("failed to read pack {}", path.display()))?;
    file.read_exact(&mut data)
        .with_context(|| format!("failed to read pack {}", path.display()))?;
    let data = match compression {
        Compression::None => data,
        Compression::Zstd => {
            zstd::decode_all(data.as_slice()).context("manifest.toml is not a valid zstd frame")?
        }
    };
    let text = std::str::from_utf8(&data).context("manifest.toml is not valid UTF-8")?;
    Ok(Some(
        manifest::Manifest::parse(text).context("invalid manifest.toml")?,
    ))
}

/// The installed game pack whose id is `id`, ignoring case: the first
/// `games/*.akpak` under the data roots ([`crate::paths::data_roots`], in
/// their search order) whose manifest names it, or, for a pack without a
/// readable manifest, whose file stem is `id`. The launcher picks a game's
/// installed pack the same way.
pub fn find_installed(id: &str) -> Option<PathBuf> {
    find_installed_in(&crate::paths::data_roots(), id)
}

/// [`find_installed`] over the given data roots.
pub fn find_installed_in(roots: &[PathBuf], id: &str) -> Option<PathBuf> {
    roots.iter().find_map(|root| {
        let entries = std::fs::read_dir(crate::paths::games_dir(root)).ok()?;
        let mut files: Vec<PathBuf> = entries
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .filter(|path| {
                path.is_file()
                    && path
                        .extension()
                        .is_some_and(|extension| extension.eq_ignore_ascii_case("akpak"))
            })
            .collect();
        files.sort();
        files.into_iter().find(|path| {
            let pack_id = match read_manifest(path) {
                Ok(Some(manifest)) => manifest.id,
                _ => path
                    .file_stem()
                    .map(|stem| stem.to_string_lossy().into_owned())
                    .unwrap_or_default(),
            };
            pack_id.eq_ignore_ascii_case(id)
        })
    })
}

/// Whether `name` reads as a pack id (`re1`, `biorand-123456`) rather than a
/// path: letters, digits, `-` and `_` only.
pub fn is_pack_id(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// The game pack `name` names: an existing path as given, else, when it
/// reads as a pack id, the installed pack with that id ([`find_installed`]).
/// Anything else is returned as given, for the open to report.
pub fn resolve_game_pack(name: &Path) -> Result<PathBuf> {
    if name.exists() {
        return Ok(name.to_path_buf());
    }
    let Some(id) = name.to_str().filter(|name| is_pack_id(name)) else {
        return Ok(name.to_path_buf());
    };
    let roots = crate::paths::data_roots();
    find_installed_in(&roots, id).ok_or_else(|| {
        let dirs: Vec<String> = roots
            .iter()
            .map(|root| crate::paths::games_dir(root).display().to_string())
            .collect();
        anyhow!(
            "no game pack `{id}` is installed (looked in {}); install it with the launcher, \
             set ARKLAY_DATA, or pass the pack's path",
            dirs.join(", ")
        )
    })
}

/// Read one entry of the pack at `path` (an image or a directory) without
/// loading the rest, as the launcher does for a pack's thumbnail. `None`
/// when the pack has no such entry.
pub fn read_entry(path: &Path, entry: &str) -> Result<Option<Vec<u8>>> {
    let metadata = std::fs::metadata(path)
        .with_context(|| format!("failed to read pack {}", path.display()))?;
    if metadata.is_dir() {
        validate_path(entry)?;
        let file = path.join(entry);
        return match std::fs::read(&file) {
            Ok(data) => Ok(Some(data)),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err).with_context(|| format!("failed to read {}", file.display())),
        };
    }
    let pack = Pack::open_streamed(path, metadata.len())
        .with_context(|| format!("failed to read pack {}", path.display()))?;
    if !pack.contains(entry) {
        return Ok(None);
    }
    Ok(Some(pack.read(entry)?.into_owned()))
}

/// A parsed `.akpak` pack or directory pack, optionally layered over by mods.
///
/// A plain [`Pack::open`] holds one pack image or indexes one directory;
/// [`Pack::open_layered`] adds an owned list of mod layers. Every lookup then
/// resolves the overlays last to first and the base last, so a mod can shadow
/// any entry without any loader changing. A pack with no overlays follows
/// exactly the single-pack path.
#[derive(Debug)]
pub struct Pack {
    /// The whole image, or for a streamed pack only its header, table of
    /// contents and paths.
    data: Vec<u8>,
    /// A streamed pack's image file: its entries are read from here on
    /// demand instead of from `data`.
    image: Option<std::fs::File>,
    entries: Vec<Entry>,
    lookup: HashMap<String, usize>,
    /// Parsed `manifest.toml`, when the pack carries one.
    manifest: Option<manifest::Manifest>,
    /// Filesystem origin, when opened from disk.
    source: Option<PathBuf>,
    /// Mod layers in applied order; the last one wins.
    overlays: Vec<Pack>,
    /// Non-fatal problems found while layering.
    warnings: Vec<String>,
    /// Requested display language (`--language`); the string catalog resolves
    /// it, falling back to the OS locale and then `en-US`.
    language: Option<String>,
    /// `hires/` replacements across the pack and its layers, indexed on
    /// first use.
    hires: std::sync::OnceLock<crate::hires::HdTable>,
    /// Each room's origin across the pack and its layers, scanned on first
    /// use ([`Pack::room_origins`]).
    room_origins: std::sync::OnceLock<crate::state::RoomOrigins>,
}

impl Pack {
    /// Read and parse a pack from disk.
    ///
    /// A directory is treated as a pack whose entries are its regular files,
    /// named by their directory-relative `/`-separated path. Those entries are
    /// read lazily; the directory is only indexed here. A file is an `.akpak`
    /// image. An image larger than [`budget::STREAM_PACK_BYTES`], and every
    /// mod, is streamed: only its header, table of contents and paths are
    /// held in memory and each entry is read from the file when it is asked
    /// for, so processes opening the same large pack share the page cache
    /// instead of each holding a private copy of the whole image. A smaller
    /// base pack is read into memory whole, which the size check against
    /// [`budget::MAX_PACK_BYTES`] bounds before anything is allocated. Nothing
    /// in the engine needs the whole image once the table is parsed, so the
    /// two paths read identically.
    ///
    /// A streamed pack keeps its file open, so the pack must be replaced by
    /// renaming a new file over it (as the converter and the mod builder do),
    /// never rewritten in place.
    pub fn open(path: &Path) -> Result<Self> {
        Self::open_with_threshold(path, budget::STREAM_PACK_BYTES)
    }

    /// [`Pack::open`] with the size above which a base image is streamed.
    fn open_with_threshold(path: &Path, stream_above: u64) -> Result<Self> {
        let metadata = std::fs::metadata(path)
            .with_context(|| format!("failed to read pack {}", path.display()))?;
        let mut pack = if metadata.is_dir() {
            Self::open_dir(path)?
        } else {
            Self::open_image(path, &metadata, stream_above)?
        };
        // An RE2 pack converted without the engine's checked-in files takes
        // them from the folder its development switch names.
        crate::convert_re2::layer_sources(&mut pack)
            .with_context(|| format!("failed to read pack {}", path.display()))?;
        Ok(pack)
    }

    /// Open the `.akpak` image at `path`, streamed when it is a mod or
    /// larger than `stream_above`.
    fn open_image(path: &Path, metadata: &std::fs::Metadata, stream_above: u64) -> Result<Self> {
        // A mod (HD art, films) can be gigabytes and is mostly never read in
        // one session, so it is streamed, as is a large base pack: most of
        // its image is never touched, and a private in-memory copy per
        // process adds up. A small base pack stays in memory.
        let streamed = metadata.len() > stream_above
            || read_manifest(path)
                .ok()
                .flatten()
                .is_some_and(|manifest| manifest.is_mod());
        let mut pack = if streamed {
            Self::open_streamed(path, metadata.len())
        } else {
            std::fs::read(path)
                .with_context(|| format!("failed to read pack {}", path.display()))
                .and_then(Self::from_bytes)
        }
        .with_context(|| format!("failed to read pack {}", path.display()))?;
        pack.source = Some(path.to_path_buf());
        Ok(pack)
    }

    /// Open an image whose entries are read from the file on demand: only
    /// the header, table of contents and paths are read here.
    fn open_streamed(path: &Path, len: u64) -> Result<Self> {
        budget::check_len_u64(len, budget::MAX_STREAMED_PACK_BYTES, "pack file size")?;
        let file = std::fs::File::open(path)?;
        let header = read_at(&file, 0, HEADER_LEN.min(len as usize))?;
        if header.len() < HEADER_LEN {
            bail!("pack is smaller than the header");
        }
        let entry_count = u32::from_le_bytes([header[6], header[7], header[8], header[9]]) as usize;
        budget::check_len(entry_count, budget::MAX_PACK_ENTRIES, "pack entry count")?;
        let toc_end = (HEADER_LEN + entry_count * ENTRY_LEN) as u64;
        if toc_end > len {
            bail!("pack table of contents is truncated");
        }
        let toc = read_at(&file, 0, toc_end as usize)?;
        // The paths follow the table of contents and precede every entry's
        // data, so they end where the first data range starts.
        let paths_end = (0..entry_count)
            .map(|index| read_u64(&toc[HEADER_LEN + index * ENTRY_LEN..], 8))
            .collect::<Result<Vec<_>>>()?
            .into_iter()
            .filter(|&offset| offset >= toc_end)
            .min()
            .unwrap_or(toc_end)
            .min(len);
        budget::check_len_u64(paths_end, budget::MAX_PACK_BYTES, "pack table of contents")?;
        let prefix = read_at(&file, 0, paths_end as usize)?;
        let mut pack = Self::parse_image(prefix, len)?;
        pack.image = Some(file);
        pack.manifest = pack.read_manifest()?;
        Ok(pack)
    }

    /// Index every regular file below `root` as a lazily read pack entry.
    fn open_dir(root: &Path) -> Result<Self> {
        let mut entries = Vec::new();
        collect_directory(root, "", &mut entries)?;
        budget::check_len(entries.len(), budget::MAX_PACK_ENTRIES, "pack entry count")?;
        entries.sort_by(|a, b| {
            a.path
                .to_ascii_lowercase()
                .cmp(&b.path.to_ascii_lowercase())
                .then_with(|| a.path.cmp(&b.path))
        });
        let mut lookup = HashMap::new();
        budget::reserve_map(&mut lookup, entries.len(), "pack lookup table")?;
        for (index, entry) in entries.iter().enumerate() {
            let key = entry.path.to_ascii_lowercase();
            if lookup.insert(key, index).is_some() {
                bail!("duplicate pack entry: {}", entry.path);
            }
        }
        let mut pack = Self {
            data: Vec::new(),
            image: None,
            entries,
            lookup,
            manifest: None,
            source: Some(root.to_path_buf()),
            overlays: Vec::new(),
            warnings: Vec::new(),
            language: None,
            hires: std::sync::OnceLock::new(),
            room_origins: std::sync::OnceLock::new(),
        };
        pack.manifest = pack.read_manifest()?;
        Ok(pack)
    }

    /// Open `base` and layer the `mods` packs over it.
    ///
    /// Each mod must carry a valid mod manifest whose `base` matches the
    /// base's declared id (when the base declares one). Mods are applied in
    /// `(load_order, id)` order, so later layers win a shared entry. Duplicate
    /// mod ids and duplicate layer paths are rejected. A base without a
    /// manifest is tolerated as `id = <pack stem>`, `kind = base`, RE1
    /// dialects, with a warning.
    pub fn open_layered(base: &Path, mods: &[PathBuf]) -> Result<Self> {
        let layers: Vec<ModLayer<'_>> = mods
            .iter()
            .map(|path| ModLayer {
                path,
                explicit: true,
            })
            .collect();
        Self::open_layered_with(base, &layers, &LayerOptions::default())
    }

    /// Open `base` and layer the requested `layers` over it, applying the
    /// user configuration's enable/disable selection and application order.
    ///
    /// Explicit [`ModLayer`]s always apply; non-explicit ones are skipped when
    /// [`LayerOptions`] does not select their manifest id. Mods named by
    /// `options.order` apply first in that order, then the rest by their
    /// manifest `(load_order, id)`. Everything else matches
    /// [`Pack::open_layered`].
    pub fn open_layered_with(
        base: &Path,
        layers: &[ModLayer<'_>],
        options: &LayerOptions,
    ) -> Result<Self> {
        let mut pack = Self::open(base)?;
        let mut warnings = Vec::new();
        let base_declared = pack.manifest.is_some();
        if !base_declared {
            let id = pack_stem(base);
            warnings.push(format!(
                "base pack {} has no {}; treating it as id \"{id}\", kind base",
                base.display(),
                manifest::ENTRY
            ));
            pack.manifest = Some(manifest::Manifest::base(id));
        }
        let base_id = pack
            .manifest
            .as_ref()
            .expect("a base manifest always exists here")
            .id
            .clone();
        // A generated pack (a randomizer's) runs the game it was made from
        // under its own id, so that game's mods layer over it as well.
        let generated_from = pack
            .manifest
            .as_ref()
            .and_then(manifest::Manifest::generated_from)
            .map(str::to_owned);

        let mut applied = Vec::with_capacity(layers.len());
        let mut discovered_ids: HashSet<String> = HashSet::new();
        let mut ids: HashMap<String, PathBuf> = HashMap::new();
        let mut paths: HashSet<PathBuf> = HashSet::new();
        for layer in layers {
            let path = layer.path;
            let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
            if !paths.insert(canonical) {
                bail!("duplicate mod layer path {}", path.display());
            }
            let opened = Self::open(path)
                .with_context(|| format!("failed to open mod {}", path.display()))?;
            let Some(manifest) = opened.manifest.clone() else {
                bail!(
                    "mod {} has no {} entry and cannot be layered",
                    path.display(),
                    manifest::ENTRY
                );
            };
            if manifest.kind != manifest::PackKind::Mod {
                bail!(
                    "mod {} declares kind {}, expected mod",
                    path.display(),
                    manifest.kind
                );
            }
            // The declared base must match the base pack's id whether that id
            // was declared or derived from the pack's stem, exactly like the
            // mod builder's check.
            if let Some(declared) = &manifest.base
                && declared != &base_id
                && generated_from.as_deref() != Some(declared.as_str())
                && !opened.only_hd_textures()
            {
                // A shared mods folder holds every game's mods; an explicit
                // --mod naming the wrong base is still a hard error.
                if layer.explicit {
                    bail!(
                        "mod {} declares base \"{declared}\" but the base pack declares \"{base_id}\"",
                        path.display()
                    );
                }
                warnings.push(format!(
                    "skipping mod {} for base \"{declared}\" (this pack is \"{base_id}\")",
                    path.display()
                ));
                continue;
            }
            discovered_ids.insert(manifest.id.clone());
            if !layer.explicit && !options.allows(&manifest.id) {
                continue;
            }
            if layer.explicit && !options.allows(&manifest.id) {
                warnings.push(format!(
                    "explicit mod \"{}\" is disabled by the config; applying it anyway",
                    manifest.id
                ));
            }
            if let Some(previous) = ids.insert(manifest.id.clone(), path.to_path_buf()) {
                bail!(
                    "duplicate mod id \"{}\": {} and {}",
                    manifest.id,
                    previous.display(),
                    path.display()
                );
            }
            applied.push((manifest, opened));
        }
        if let Some(enabled) = &options.enabled {
            for id in enabled {
                if !discovered_ids.contains(id) {
                    warnings.push(format!(
                        "configured mod \"{id}\" is enabled but was not discovered"
                    ));
                }
            }
        }
        applied.sort_by(|a, b| {
            let a_rank = options.rank(&a.0.id).unwrap_or(usize::MAX);
            let b_rank = options.rank(&b.0.id).unwrap_or(usize::MAX);
            a_rank
                .cmp(&b_rank)
                .then_with(|| a.0.load_order.cmp(&b.0.load_order))
                .then_with(|| a.0.id.cmp(&b.0.id))
        });
        pack.overlays = applied.into_iter().map(|(_, layer)| layer).collect();
        pack.hires = std::sync::OnceLock::new();
        pack.room_origins = std::sync::OnceLock::new();
        pack.warnings = warnings;
        Ok(pack)
    }

    /// Whether the pack holds HD textures and nothing else. They replace by
    /// pixel hash, so they fit any game with the same art and name no base.
    fn only_hd_textures(&self) -> bool {
        let mut files = self
            .own_paths()
            .filter(|path| *path != manifest::ENTRY)
            .peekable();
        files.peek().is_some() && files.all(|path| path.starts_with(crate::hires::ROOT))
    }

    /// Parse a pack from an in-memory image.
    pub fn from_bytes(data: Vec<u8>) -> Result<Self> {
        let len = data.len() as u64;
        let mut pack = Self::parse_image(data, len)?;
        pack.manifest = pack.read_manifest()?;
        Ok(pack)
    }

    /// Parse an image's table of contents. `data` starts at the image's
    /// first byte and holds at least its header, table of contents and
    /// paths; `len` is the whole image's length, which bounds the data
    /// ranges.
    fn parse_image(data: Vec<u8>, len: u64) -> Result<Self> {
        budget::check_len_u64(data.len() as u64, budget::MAX_PACK_BYTES, "pack size")?;
        if data.len() < HEADER_LEN {
            bail!("pack is smaller than the header");
        }
        if data[..4] != MAGIC {
            bail!("pack magic is not APAK");
        }
        let version = u16::from_le_bytes([data[4], data[5]]);
        if version != VERSION {
            bail!("unsupported pack version {version}");
        }
        let entry_count = u32::from_le_bytes([data[6], data[7], data[8], data[9]]) as usize;
        budget::check_len(entry_count, budget::MAX_PACK_ENTRIES, "pack entry count")?;
        let toc_end = entry_count
            .checked_mul(ENTRY_LEN)
            .and_then(|size| size.checked_add(HEADER_LEN))
            .context("pack entry count overflows the address space")?;
        if toc_end > data.len() {
            bail!("pack table of contents is truncated");
        }

        let mut entries = budget::alloc::<Entry>(entry_count, "pack table of contents")?;
        let mut lookup = HashMap::new();
        budget::reserve_map(&mut lookup, entry_count, "pack lookup table")?;
        for index in 0..entry_count {
            let toc = &data[HEADER_LEN + index * ENTRY_LEN..HEADER_LEN + (index + 1) * ENTRY_LEN];
            let path_offset = read_u64(toc, 0)?;
            let data_offset = read_u64(toc, 8)?;
            let length = budget::check_len_u64(
                read_u64(toc, 16)?,
                budget::MAX_ENTRY_BYTES,
                &format!("entry {index} length"),
            )?;
            let compression = Compression::from_mode(toc[24])
                .map_err(|err| anyhow!("entry {index} has {err}"))?;
            let path_offset =
                usize::try_from(path_offset).context("pack path offset does not fit in memory")?;
            let data_offset =
                usize::try_from(data_offset).context("pack data offset does not fit in memory")?;
            let length =
                usize::try_from(length).context("pack entry length does not fit in memory")?;
            if path_offset >= data.len() {
                bail!("entry {index} path offset {path_offset} is out of bounds");
            }
            let nul = data[path_offset..]
                .iter()
                .position(|&byte| byte == 0)
                .with_context(|| format!("entry {index} path is not NUL-terminated"))?;
            let path = std::str::from_utf8(&data[path_offset..path_offset + nul])
                .with_context(|| format!("entry {index} path is not valid UTF-8"))?;
            if path.is_empty() {
                bail!("entry {index} has an empty path");
            }
            validate_path(path)
                .map_err(|err| anyhow!("entry {index} has an unsafe path: {err}"))?;
            let path = current_name(path);
            let path = path.as_ref();
            let key = path.to_ascii_lowercase();
            if lookup.contains_key(&key) {
                bail!("duplicate pack entry: {path}");
            }
            let end = data_offset
                .checked_add(length)
                .with_context(|| format!("entry {index} data range overflows"))?;
            if end as u64 > len {
                bail!("entry {index} data range {data_offset}..{end} is out of bounds");
            }
            lookup.insert(key, entries.len());
            entries.push(Entry {
                path: path.to_owned(),
                offset: data_offset,
                length,
                compression,
                file: None,
                held: None,
            });
        }

        Ok(Self {
            data,
            image: None,
            entries,
            lookup,
            manifest: None,
            source: None,
            overlays: Vec::new(),
            warnings: Vec::new(),
            language: None,
            hires: std::sync::OnceLock::new(),
            room_origins: std::sync::OnceLock::new(),
        })
    }

    /// Read this pack's own `manifest.toml` entry, when it has one.
    fn read_manifest(&self) -> Result<Option<manifest::Manifest>> {
        let Some(&index) = self.lookup.get(&manifest::ENTRY.to_ascii_lowercase()) else {
            return Ok(None);
        };
        let bytes = self.entry_bytes(&self.entries[index])?;
        let text = std::str::from_utf8(&bytes).context("manifest.toml is not valid UTF-8")?;
        Ok(Some(
            manifest::Manifest::parse(text).context("invalid manifest.toml")?,
        ))
    }

    /// The readable bytes of one entry: read from disk for a directory or
    /// streamed pack, borrowed when an in-memory image's entry is raw,
    /// decompressed when it is zstd.
    fn entry_bytes<'a>(&'a self, entry: &'a Entry) -> Result<Cow<'a, [u8]>> {
        if let Some(held) = &entry.held {
            return Ok(Cow::Borrowed(held));
        }
        if let Some(image) = &self.image {
            let stored = read_at(image, entry.offset as u64, entry.length)
                .with_context(|| format!("failed to read pack entry {}", entry.path))?;
            return Ok(match entry.compression {
                Compression::None => Cow::Owned(stored),
                Compression::Zstd => Cow::Owned(decompress_zstd(&stored, &entry.path)?),
            });
        }
        if let Some(file) = &entry.file {
            let metadata = std::fs::metadata(file)
                .with_context(|| format!("failed to read pack entry {}", entry.path))?;
            budget::check_len_u64(
                metadata.len(),
                budget::MAX_ENTRY_BYTES,
                &format!("pack entry {} size", entry.path),
            )?;
            let data = std::fs::read(file)
                .with_context(|| format!("failed to read pack entry {}", entry.path))?;
            return Ok(Cow::Owned(data));
        }
        entry_bytes(&self.data, entry)
    }

    /// This pack's own entry `path` as stored, and whether the bytes are a
    /// zstd frame, for copying it into another pack with
    /// [`PackWriter::add_stored`] without decompressing it. Mod layers are not
    /// consulted; a directory pack's entries read raw.
    pub fn read_stored(&self, path: &str) -> Result<(Cow<'_, [u8]>, bool)> {
        let index = self
            .lookup
            .get(&path.to_ascii_lowercase())
            .copied()
            .ok_or_else(|| anyhow!("pack entry not found: {path}"))?;
        let entry = &self.entries[index];
        if entry.file.is_some() || entry.held.is_some() {
            return Ok((self.entry_bytes(entry)?, false));
        }
        if let Some(image) = &self.image {
            let stored = read_at(image, entry.offset as u64, entry.length)
                .with_context(|| format!("failed to read pack entry {}", entry.path))?;
            return Ok((Cow::Owned(stored), entry.compression == Compression::Zstd));
        }
        let stored = &self.data[entry.offset..entry.offset + entry.length];
        Ok((
            Cow::Borrowed(stored),
            entry.compression == Compression::Zstd,
        ))
    }

    /// Give this pack's own table the entries `files`, each held in memory
    /// and read as it is. One replaces the entry of its path, and a new one
    /// takes its place in pack order, so the pack reads as an image written
    /// with them would. The manifest is read again, as it may be among them.
    pub(crate) fn set_files(&mut self, files: Vec<(String, Vec<u8>)>) -> Result<()> {
        for (path, data) in files {
            validate_path(&path)?;
            let key = path.to_ascii_lowercase();
            let entry = Entry {
                path,
                offset: 0,
                length: data.len(),
                compression: Compression::None,
                file: None,
                held: Some(data),
            };
            match self.lookup.get(&key) {
                Some(&index) => self.entries[index] = entry,
                None => {
                    self.lookup.insert(key, self.entries.len());
                    self.entries.push(entry);
                }
            }
        }
        budget::check_len(
            self.entries.len(),
            budget::MAX_PACK_ENTRIES,
            "pack entry count",
        )?;
        self.entries
            .sort_by_cached_key(|entry| entry.path.to_ascii_lowercase());
        for (index, entry) in self.entries.iter().enumerate() {
            self.lookup.insert(entry.path.to_ascii_lowercase(), index);
        }
        self.manifest = self.read_manifest()?;
        Ok(())
    }

    /// The parsed `manifest.toml`, when the pack carries one.
    pub fn manifest(&self) -> Option<&manifest::Manifest> {
        self.manifest.as_ref()
    }

    /// The mod layers in applied order (first applied first, winner last).
    pub fn overrides(&self) -> impl Iterator<Item = &Pack> {
        self.overlays.iter()
    }

    /// Whether any mod layer is applied.
    pub fn is_layered(&self) -> bool {
        !self.overlays.is_empty()
    }

    /// Non-fatal problems found while layering, e.g. a base without a
    /// manifest defaulting to its pack stem.
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// The filesystem pack that provides `path` in the merged view, for
    /// diagnostics. A pack parsed from memory has no path.
    pub fn layer_of(&self, path: &str) -> Option<&Path> {
        self.winner(path).and_then(|layer| layer.source.as_deref())
    }

    /// The filesystem path this pack was opened from, or `None` when it was
    /// parsed from memory.
    pub fn source(&self) -> Option<&Path> {
        self.source.as_deref()
    }

    /// Select the display language tag the string catalog resolves first.
    ///
    /// `None` leaves the catalog to the OS locale and then `en-US`.
    pub fn set_language(&mut self, language: Option<&str>) {
        self.language = language.map(str::to_string);
    }

    /// The requested display language, if any.
    pub fn language(&self) -> Option<&str> {
        self.language.as_deref()
    }

    /// The layer whose entry wins `path`: the last overlay that has it, or the
    /// base, or nothing.
    fn winner(&self, path: &str) -> Option<&Pack> {
        let key = path.to_ascii_lowercase();
        for layer in self.overlays.iter().rev() {
            if layer.lookup.contains_key(&key) {
                return Some(layer);
            }
        }
        self.lookup.contains_key(&key).then_some(self)
    }

    /// How deep in the layers the copy of `path` that wins sits: 0 for the
    /// base, `n` for the `n`th mod applied, `None` without one.
    /// Test helper: `self` with `layer` applied over it as a mod.
    #[cfg(test)]
    pub(crate) fn with_overlay(mut self, layer: Pack) -> Pack {
        self.overlays.push(layer);
        self
    }

    pub fn depth_of(&self, path: &str) -> Option<usize> {
        let key = path.to_ascii_lowercase();
        (0..self.overlays.len())
            .rev()
            .find(|&index| self.overlays[index].lookup.contains_key(&key))
            .map(|index| index + 1)
            .or_else(|| self.lookup.contains_key(&key).then_some(0))
    }

    /// Whether an entry with this path exists, ignoring ASCII case.
    pub fn contains(&self, path: &str) -> bool {
        self.winner(path).is_some()
    }

    /// Whether any layer holds a copy of the asset stem `stem` in `class`.
    ///
    /// This is the existence test of [`Pack::read_asset`] without reading the
    /// bytes, so a caller can pick between fallbacks without paying for a
    /// decompression it may not use.
    pub fn has_asset(&self, stem: &str, class: AssetClass) -> bool {
        let stem = stem.to_ascii_lowercase();
        self.asset_layers()
            .into_iter()
            .any(|layer| layer.class_entry(&stem, class).is_some())
    }

    /// Read the winning copy of the asset stem `stem` in `class`.
    ///
    /// The stem is the entry path without its extension (`room/1000/cut/00`,
    /// `bgm/013`). Layers resolve last to first exactly like [`Pack::read`],
    /// so a mod's copy wins whatever its format; within the winning layer the
    /// class's extension priority decides, so a layer that ships both
    /// `x.png` and `x.webp` resolves to the WebP. `Ok(None)` means no layer
    /// holds the stem in this class.
    ///
    /// The resolved asset also carries the next copy in that same order — the
    /// winning layer's next-priority extension or a lower layer's best — so a
    /// decoder that must keep the shipped geometry can read it.
    pub fn read_asset(&self, stem: &str, class: AssetClass) -> Result<Option<PackAsset<'_>>> {
        let stem = stem.to_ascii_lowercase();
        let mut winner: Option<AssetCopy<'_>> = None;
        let mut shadowed: Option<(&Pack, &Entry)> = None;
        'candidates: for layer in self.asset_layers() {
            for extension in class.extensions() {
                let Some(entry) = layer.stem_entry(&stem, extension) else {
                    continue;
                };
                if winner.is_none() {
                    let data = layer
                        .entry_bytes(entry)
                        .with_context(|| format!("failed to read asset entry {}", entry.path))?;
                    winner = Some(AssetCopy {
                        path: &entry.path,
                        data,
                    });
                } else {
                    shadowed = Some((layer, entry));
                    break 'candidates;
                }
            }
        }
        Ok(winner.map(|winner| PackAsset { winner, shadowed }))
    }

    /// The layers in lookup order: overlays last-applied first, then the base.
    fn asset_layers(&self) -> Vec<&Pack> {
        let mut layers: Vec<&Pack> = Vec::with_capacity(1 + self.overlays.len());
        layers.extend(self.overlays.iter().rev());
        layers.push(self);
        layers
    }

    /// The entry `stem` resolves to in this single layer for one extension.
    fn stem_entry(&self, stem: &str, extension: &str) -> Option<&Entry> {
        // The caller has lowercased the stem, and the class's extensions are
        // lowercase literals, so the key needs no further normalisation.
        debug_assert!(!stem.bytes().any(|byte| byte.is_ascii_uppercase()));
        let key = format!("{stem}.{extension}");
        self.lookup.get(&key).map(|&index| &self.entries[index])
    }

    /// The entry a whole class resolves to in this single layer.
    fn class_entry(&self, stem: &str, class: AssetClass) -> Option<&Entry> {
        class
            .extensions()
            .iter()
            .find_map(|extension| self.stem_entry(stem, extension))
    }

    /// Read an entry's data, looking the path up ignoring ASCII case.
    ///
    /// A raw entry borrows directly from the pack image; a zstd entry is
    /// decompressed into an owned buffer, so it costs CPU and an allocation
    /// per call. The decompressed size is capped by
    /// [`budget::MAX_ZSTD_OUTPUT`] whatever the frame claims.
    pub fn read(&self, path: &str) -> Result<Cow<'_, [u8]>> {
        let Some(layer) = self.winner(path) else {
            bail!("no pack entry named {path}");
        };
        let index = *layer
            .lookup
            .get(&path.to_ascii_lowercase())
            .expect("the winning layer holds the entry");
        layer.entry_bytes(&layer.entries[index])
    }

    /// Every layer's copy of `path`, base first and overlays in applied order.
    ///
    /// [`Pack::read`] resolves the winning copy only; a text file that merges
    /// per key (a language file) needs the whole stack, so this exposes it.
    pub fn read_stack(&self, path: &str) -> Vec<Cow<'_, [u8]>> {
        let key = path.to_ascii_lowercase();
        let mut stack = Vec::new();
        let mut layers: Vec<&Pack> = Vec::with_capacity(1 + self.overlays.len());
        layers.push(self);
        layers.extend(self.overlays.iter());
        for layer in layers {
            if let Some(index) = layer.lookup.get(&key)
                && let Ok(bytes) = layer.entry_bytes(&layer.entries[*index])
            {
                stack.push(bytes);
            }
        }
        stack
    }

    /// The merged entries: shadowed base entries hidden, later layers winning,
    /// in lowercased-path order. A single pack keeps its table-of-contents
    /// order.
    fn merged_entries(&self) -> Vec<(&str, usize)> {
        if self.overlays.is_empty() {
            return self
                .entries
                .iter()
                .map(|entry| (entry.path.as_str(), entry.length))
                .collect();
        }
        let mut merged: HashMap<String, (&str, usize)> = HashMap::with_capacity(self.entries.len());
        for entry in &self.entries {
            merged.insert(
                entry.path.to_ascii_lowercase(),
                (entry.path.as_str(), entry.length),
            );
        }
        for layer in &self.overlays {
            for entry in &layer.entries {
                merged.insert(
                    entry.path.to_ascii_lowercase(),
                    (entry.path.as_str(), entry.length),
                );
            }
        }
        let mut merged: Vec<(String, &str, usize)> = merged
            .into_iter()
            .map(|(key, (path, size))| (key, path, size))
            .collect();
        merged.sort_by(|a, b| a.0.cmp(&b.0));
        merged
            .into_iter()
            .map(|(_, path, size)| (path, size))
            .collect()
    }

    /// This pack's own entry paths, ignoring any layers: a layered base's own
    /// table of contents where [`Pack::paths`] is the merged view.
    pub fn own_paths(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(|entry| entry.path.as_str())
    }

    /// Where each room of the pack and its layers was made from
    /// ([`crate::room::scan_origins`]).
    pub fn room_origins(&self) -> &crate::state::RoomOrigins {
        self.room_origins
            .get_or_init(|| crate::room::scan_origins(self))
    }

    /// The `hires/` replacements this pack and its layers carry.
    pub fn hires(&self) -> &crate::hires::HdTable {
        self.hires.get_or_init(|| crate::hires::HdTable::scan(self))
    }

    /// Original-case entry paths in table-of-contents order, or the merged
    /// view in lowercased-path order when layered.
    pub fn paths(&self) -> impl Iterator<Item = &str> {
        self.merged_entries().into_iter().map(|(path, _)| path)
    }

    /// Every entry in table-of-contents order, or the merged view in
    /// lowercased-path order when layered.
    pub fn entries(&self) -> impl Iterator<Item = PackEntry<'_>> {
        self.merged_entries()
            .into_iter()
            .map(|(path, size)| PackEntry { path, size })
    }

    /// Number of entries in the pack, or in the merged view when layered.
    pub fn len(&self) -> usize {
        if self.overlays.is_empty() {
            return self.entries.len();
        }
        self.merged_entries().len()
    }

    /// Whether the pack (or merged view) has no entries.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// The default id of a pack without a manifest: its file stem, or `pack`.
fn pack_stem(path: &Path) -> String {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("pack")
        .to_string()
}

/// Collect every regular file below `dir` as a directory-pack entry.
///
/// Symlinked files are followed, but symlinked directories are not, so a loop
/// cannot make the scan run forever. Entry paths use `/` separators and are
/// validated exactly like an image's table of contents.
fn collect_directory(dir: &Path, prefix: &str, out: &mut Vec<Entry>) -> Result<()> {
    let mut entries: Vec<std::fs::DirEntry> = std::fs::read_dir(dir)
        .with_context(|| format!("failed to read pack directory {}", dir.display()))?
        .collect::<std::io::Result<_>>()
        .with_context(|| format!("failed to read pack directory {}", dir.display()))?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            bail!(
                "file name {:?} under {} is not valid UTF-8",
                name,
                dir.display()
            );
        };
        let relative = if prefix.is_empty() {
            name.to_string()
        } else {
            format!("{prefix}/{name}")
        };
        let file_type = entry
            .file_type()
            .with_context(|| format!("failed to inspect {}", entry.path().display()))?;
        if file_type.is_dir() {
            collect_directory(&entry.path(), &relative, out)?;
            continue;
        }
        let file = entry.path();
        if file_type.is_symlink() {
            let metadata = std::fs::metadata(&file)
                .with_context(|| format!("failed to inspect {}", file.display()))?;
            if !metadata.is_file() {
                continue;
            }
        } else if !file_type.is_file() {
            continue;
        }
        validate_path(&relative)?;
        let metadata = std::fs::metadata(&file)
            .with_context(|| format!("failed to inspect {}", file.display()))?;
        let length = usize::try_from(budget::check_len_u64(
            metadata.len(),
            budget::MAX_ENTRY_BYTES,
            &format!("pack entry {relative} size"),
        )?)
        .context("pack entry size does not fit in memory")?;
        out.push(Entry {
            path: current_name(&relative).into_owned(),
            offset: 0,
            length,
            compression: Compression::None,
            file: Some(file),
            held: None,
        });
        budget::check_len(out.len(), budget::MAX_PACK_ENTRIES, "pack entry count")?;
    }
    Ok(())
}

/// Validate an entry path for safe use on disk.
///
/// Paths must be non-empty and relative, must not contain backslashes, NUL
/// bytes or `..` components. Both the writer and the reader enforce these
/// rules, so an untrusted pack can never escape an extraction root.
/// The HD texture folder's name before it was `hires/`; packs built with
/// it still load.
const LEGACY_HIRES_ROOT: &str = "htexture/";

/// `path` under the names this build reads: an entry under the old
/// [`LEGACY_HIRES_ROOT`] moves to [`crate::hires::ROOT`].
fn current_name(path: &str) -> Cow<'_, str> {
    match path.get(..LEGACY_HIRES_ROOT.len()) {
        Some(prefix) if prefix.eq_ignore_ascii_case(LEGACY_HIRES_ROOT) => Cow::Owned(format!(
            "{}{}",
            crate::hires::ROOT,
            &path[LEGACY_HIRES_ROOT.len()..]
        )),
        _ => Cow::Borrowed(path),
    }
}

fn validate_path(path: &str) -> Result<()> {
    if path.is_empty() {
        bail!("pack entry path is empty");
    }
    if path.contains('\0') {
        bail!("pack entry path contains a NUL byte");
    }
    if path.contains('\\') {
        bail!("pack entry path contains a backslash: {path}");
    }
    let candidate = Path::new(path);
    if candidate.is_absolute() {
        bail!("pack entry path must be relative: {path}");
    }
    for component in candidate.components() {
        match component {
            Component::ParentDir => bail!("pack entry path contains a `..` component: {path}"),
            Component::RootDir | Component::Prefix(_) => {
                bail!("pack entry path must be relative: {path}");
            }
            Component::CurDir | Component::Normal(_) => {}
        }
    }
    Ok(())
}

/// Convert an in-memory offset to its on-disk `u64` representation.
fn to_u64(value: usize) -> Result<u64> {
    u64::try_from(value).context("pack offset does not fit in a u64")
}

/// Read a little-endian `u64` from a fixed-offset slice.
fn read_u64(bytes: &[u8], at: usize) -> Result<u64> {
    let raw: [u8; 8] = bytes[at..at + 8]
        .try_into()
        .context("table-of-contents entry is truncated")?;
    Ok(u64::from_le_bytes(raw))
}

/// The readable bytes of one entry: borrowed when raw, decompressed when zstd.
/// Read `len` bytes at `offset` of `file` without moving a shared cursor,
/// so concurrent readers of one streamed pack never race.
fn read_at(file: &std::fs::File, offset: u64, len: usize) -> Result<Vec<u8>> {
    let mut buffer = budget::alloc::<u8>(len, "pack entry read")?;
    buffer.resize(len, 0);
    let mut done = 0;
    while done < len {
        #[cfg(unix)]
        let read =
            std::os::unix::fs::FileExt::read_at(file, &mut buffer[done..], offset + done as u64)?;
        #[cfg(windows)]
        let read = std::os::windows::fs::FileExt::seek_read(
            file,
            &mut buffer[done..],
            offset + done as u64,
        )?;
        if read == 0 {
            bail!(
                "pack image ends at {} of a {len} byte read at {offset}",
                offset + done as u64
            );
        }
        done += read;
    }
    Ok(buffer)
}

fn entry_bytes<'a>(data: &'a [u8], entry: &Entry) -> Result<Cow<'a, [u8]>> {
    let stored = &data[entry.offset..entry.offset + entry.length];
    match entry.compression {
        Compression::None => Ok(Cow::Borrowed(stored)),
        Compression::Zstd => Ok(Cow::Owned(decompress_zstd(stored, &entry.path)?)),
    }
}

/// Decompress one stored zstd entry, bounded by [`budget::MAX_ZSTD_OUTPUT`].
///
/// A frame that declares a larger decompressed size is refused before any
/// buffer grows, and one that produces more is cut off at the cap and
/// rejected, so a malicious pack cannot expand a small entry without bound.
/// The output is reserved with `try_reserve` in 64 KiB steps, so the transient
/// allocation never exceeds the cap.
fn decompress_zstd(stored: &[u8], path: &str) -> Result<Vec<u8>> {
    decompress_zstd_with_cap(stored, path, budget::MAX_ZSTD_OUTPUT)
}

/// [`decompress_zstd`] with an explicit output cap, for the unit tests.
fn decompress_zstd_with_cap(stored: &[u8], path: &str, cap: usize) -> Result<Vec<u8>> {
    if let Ok(Some(size)) = zstd::zstd_safe::get_frame_content_size(stored)
        && size > cap as u64
    {
        bail!("entry {path} declares {size} decompressed bytes, over the {cap} byte limit");
    }
    let mut decoder = zstd::stream::read::Decoder::new(stored)
        .with_context(|| format!("entry {path} is not a valid zstd frame"))?;
    let mut out = Vec::new();
    let mut chunk = [0u8; 64 << 10];
    loop {
        let read = decoder
            .read(&mut chunk)
            .with_context(|| format!("failed to decompress entry {path}"))?;
        if read == 0 {
            return Ok(out);
        }
        if out.len() + read > cap {
            bail!("entry {path} decompresses beyond the {cap} byte limit");
        }
        out.try_reserve(read)
            .map_err(|_| anyhow!("entry {path}: failed to reserve decompression space"))?;
        out.extend_from_slice(&chunk[..read]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty_pack() -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&MAGIC);
        out.extend_from_slice(&VERSION.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out
    }

    fn single_entry_pack(path: &str, data: &[u8]) -> Vec<u8> {
        let header_len = HEADER_LEN + ENTRY_LEN;
        let path_offset = header_len as u64;
        let data_offset = (header_len + path.len() + 1) as u64;
        let mut out = Vec::new();
        out.extend_from_slice(&MAGIC);
        out.extend_from_slice(&VERSION.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&path_offset.to_le_bytes());
        out.extend_from_slice(&data_offset.to_le_bytes());
        out.extend_from_slice(&(data.len() as u64).to_le_bytes());
        out.push(0);
        out.extend_from_slice(&[0; 7]);
        out.extend_from_slice(path.as_bytes());
        out.push(0);
        out.extend_from_slice(data);
        out
    }

    fn write_u64(bytes: &mut [u8], at: usize, value: u64) {
        bytes[at..at + 8].copy_from_slice(&value.to_le_bytes());
    }

    fn multi_entry_pack(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let toc_len = entries.len() * ENTRY_LEN;
        let paths_start = HEADER_LEN + toc_len;
        let data_start = paths_start
            + entries
                .iter()
                .map(|(path, _)| path.len() + 1)
                .sum::<usize>();
        let mut toc = Vec::new();
        let mut path_offset = paths_start;
        let mut data_offset = data_start;
        for (path, data) in entries {
            toc.extend_from_slice(&(path_offset as u64).to_le_bytes());
            toc.extend_from_slice(&(data_offset as u64).to_le_bytes());
            toc.extend_from_slice(&(data.len() as u64).to_le_bytes());
            toc.push(0);
            toc.extend_from_slice(&[0; 7]);
            path_offset += path.len() + 1;
            data_offset += data.len();
        }

        let mut out = Vec::new();
        out.extend_from_slice(&MAGIC);
        out.extend_from_slice(&VERSION.to_le_bytes());
        out.extend_from_slice(&(entries.len() as u32).to_le_bytes());
        out.extend_from_slice(&toc);
        for (path, _) in entries {
            out.extend_from_slice(path.as_bytes());
            out.push(0);
        }
        for (_, data) in entries {
            out.extend_from_slice(data);
        }
        out
    }

    #[test]
    fn roundtrip_several_entries() {
        let mut writer = PackWriter::new();
        writer.add("room/1000.rdt", vec![1, 2, 3]).unwrap();
        writer.add("roomcut/100_000.bmp", vec![9; 64]).unwrap();
        writer.add("MixEd.TxT", b"hello".to_vec()).unwrap();
        assert!(!writer.is_empty());

        let pack = Pack::from_bytes(writer.to_bytes().unwrap()).unwrap();
        assert_eq!(pack.len(), 3);
        assert!(!pack.is_empty());
        assert_eq!(&*pack.read("room/1000.rdt").unwrap(), &[1, 2, 3]);
        assert_eq!(&*pack.read("roomcut/100_000.bmp").unwrap(), &[9; 64]);
        assert_eq!(&*pack.read("MixEd.TxT").unwrap(), b"hello");
        let paths: Vec<&str> = pack.paths().collect();
        assert_eq!(paths, ["MixEd.TxT", "room/1000.rdt", "roomcut/100_000.bmp"]);
    }

    #[test]
    fn writer_header_layout() {
        let mut writer = PackWriter::new();
        writer.add("a.txt", vec![1]).unwrap();
        writer.add("b.txt", vec![2, 3]).unwrap();
        let bytes = writer.to_bytes().unwrap();
        assert_eq!(&bytes[..4], b"APAK");
        assert_eq!(u16::from_le_bytes([bytes[4], bytes[5]]), VERSION);
        assert_eq!(u32::from_le_bytes(bytes[6..10].try_into().unwrap()), 2);
    }

    #[test]
    fn writer_golden_bytes() {
        let mut writer = PackWriter::new();
        writer.add("b.txt", vec![0xDE, 0xAD]).unwrap();
        writer.add("a.bin", vec![0x01, 0x02, 0x03]).unwrap();

        let mut expected = Vec::new();
        expected.extend_from_slice(b"APAK");
        expected.extend_from_slice(&VERSION.to_le_bytes());
        expected.extend_from_slice(&2u32.to_le_bytes());
        // Entry 0 (a.bin): path at 74, data at 86, length 3.
        expected.extend_from_slice(&74u64.to_le_bytes());
        expected.extend_from_slice(&86u64.to_le_bytes());
        expected.extend_from_slice(&3u64.to_le_bytes());
        expected.push(0);
        expected.extend_from_slice(&[0; 7]);
        // Entry 1 (b.txt): path at 80, data at 89, length 2.
        expected.extend_from_slice(&80u64.to_le_bytes());
        expected.extend_from_slice(&89u64.to_le_bytes());
        expected.extend_from_slice(&2u64.to_le_bytes());
        expected.push(0);
        expected.extend_from_slice(&[0; 7]);
        expected.extend_from_slice(b"a.bin\0b.txt\0");
        expected.extend_from_slice(&[0x01, 0x02, 0x03, 0xDE, 0xAD]);

        assert_eq!(writer.to_bytes().unwrap(), expected);
    }

    #[test]
    fn streaming_matches_in_memory_serialization() {
        let mut writer = PackWriter::new();
        writer.add("room/1000.rdt", vec![1, 2, 3]).unwrap();
        writer.add("roomcut/100_000.bmp", vec![9; 64]).unwrap();
        writer.add("MixEd.TxT", b"hello".to_vec()).unwrap();

        let bytes = writer.to_bytes().unwrap();
        assert_eq!(writer.pack_size().unwrap(), bytes.len());

        let mut streamed = Vec::new();
        writer.stream_to(&mut streamed).unwrap();
        assert_eq!(streamed, bytes);
    }

    #[test]
    fn streaming_an_empty_pack_is_just_the_header() {
        let writer = PackWriter::new();
        let mut out = Vec::new();
        writer.stream_to(&mut out).unwrap();
        assert_eq!(out, empty_pack());
        assert_eq!(writer.pack_size().unwrap(), HEADER_LEN);
    }

    #[test]
    fn sorted_toc_is_deterministic() {
        let mut first = PackWriter::new();
        first.add("z.txt", vec![1]).unwrap();
        first.add("Alpha.txt", vec![2]).unwrap();
        first.add("beta.txt", vec![3]).unwrap();

        let mut second = PackWriter::new();
        second.add("beta.txt", vec![3]).unwrap();
        second.add("z.txt", vec![1]).unwrap();
        second.add("Alpha.txt", vec![2]).unwrap();

        assert_eq!(first.to_bytes().unwrap(), second.to_bytes().unwrap());
        let pack = Pack::from_bytes(first.to_bytes().unwrap()).unwrap();
        let paths: Vec<&str> = pack.paths().collect();
        assert_eq!(paths, ["Alpha.txt", "beta.txt", "z.txt"]);
    }

    #[test]
    fn lookups_are_case_insensitive() {
        let mut writer = PackWriter::new();
        writer.add("Data/Room.RDT", b"room".to_vec()).unwrap();
        let pack = Pack::from_bytes(writer.to_bytes().unwrap()).unwrap();
        assert!(pack.contains("data/room.rdt"));
        assert!(pack.contains("DATA/ROOM.RDT"));
        assert!(!pack.contains("data/other.rdt"));
        assert_eq!(&*pack.read("dAtA/rOoM.rdT").unwrap(), b"room");
        assert!(pack.read("missing").is_err());
    }

    #[test]
    fn duplicate_paths_rejected() {
        let mut writer = PackWriter::new();
        writer.add("room/1000.rdt", vec![]).unwrap();
        assert!(writer.add("ROOM/1000.RDT", vec![]).is_err());
        assert!(writer.add("room/1000.rdt", vec![]).is_err());
    }

    #[test]
    fn reader_rejects_empty_path() {
        let bytes = multi_entry_pack(&[("", b"x")]);
        let err = Pack::from_bytes(bytes).unwrap_err().to_string();
        assert!(err.contains("empty path"), "{err}");
    }

    #[test]
    fn reader_rejects_case_insensitive_duplicates() {
        let bytes = multi_entry_pack(&[("room/a.bin", b"a"), ("ROOM/A.BIN", b"b")]);
        let err = Pack::from_bytes(bytes).unwrap_err().to_string();
        assert!(err.contains("duplicate"), "{err}");
    }

    #[test]
    fn invalid_paths_rejected() {
        let mut writer = PackWriter::new();
        assert!(writer.add("", vec![]).is_err());
        assert!(writer.add("/absolute", vec![]).is_err());
        assert!(writer.add("back\\slash", vec![]).is_err());
        assert!(writer.add("nul\0byte", vec![]).is_err());
        assert!(writer.add("..", vec![]).is_err());
        assert!(writer.add("../escape", vec![]).is_err());
        assert!(writer.add("room/../../escape", vec![]).is_err());
        assert!(writer.is_empty());
    }

    #[test]
    fn reader_rejects_parent_directory_paths() {
        for path in ["..", "../up.bin", "room/../../escape.bin"] {
            let err = Pack::from_bytes(multi_entry_pack(&[(path, b"x")]))
                .unwrap_err()
                .to_string();
            assert!(err.contains("`..` component"), "{path}: {err}");
        }
    }

    #[test]
    fn reader_rejects_absolute_and_backslash_paths() {
        for path in ["/etc/passwd", "back\\slash.bin"] {
            let err = Pack::from_bytes(multi_entry_pack(&[(path, b"x")]))
                .unwrap_err()
                .to_string();
            assert!(err.contains("unsafe path"), "{path}: {err}");
        }
    }

    #[test]
    fn entries_expose_paths_and_sizes() {
        let mut writer = PackWriter::new();
        writer.add("room/1000.rdt", vec![1, 2, 3]).unwrap();
        writer.add("bgm/013.wav", vec![0; 100]).unwrap();
        let pack = Pack::from_bytes(writer.to_bytes().unwrap()).unwrap();
        let entries: Vec<(&str, usize)> = pack
            .entries()
            .map(|entry| (entry.path(), entry.size()))
            .collect();
        assert_eq!(entries, [("bgm/013.wav", 100), ("room/1000.rdt", 3)]);
    }

    #[test]
    fn rejects_bad_magic() {
        let mut bytes = empty_pack();
        bytes[0] = 0;
        assert!(Pack::from_bytes(bytes).is_err());
    }

    #[test]
    fn rejects_wrong_version() {
        let mut bytes = empty_pack();
        bytes[4] = 2;
        assert!(Pack::from_bytes(bytes).is_err());
    }

    #[test]
    fn rejects_unsupported_compression_mode() {
        let mut bytes = single_entry_pack("a.txt", b"x");
        bytes[HEADER_LEN + 24] = 2;
        let err = Pack::from_bytes(bytes).unwrap_err().to_string();
        assert!(err.contains("compression mode"), "{err}");
    }

    #[test]
    fn compress_entries_round_trips() {
        let rdt = vec![7u8; 64 * 1024];
        let film = vec![1u8, 2, 3, 4];
        let mut writer = PackWriter::new();
        writer.add("room/1000.rdt", rdt.clone()).unwrap();
        writer.add("movie/oj.avi", film.clone()).unwrap();

        let compressed = writer
            .compress_entries(2, |path| path.ends_with(".avi"))
            .unwrap();
        assert_eq!(compressed, 1);

        let bytes = writer.to_bytes().unwrap();
        // Sorted order is movie/oj.avi then room/1000.rdt: the film is mode 0
        // (exempt), the RDT is mode 1.
        assert_eq!(bytes[HEADER_LEN + 24], 0);
        assert_eq!(bytes[HEADER_LEN + ENTRY_LEN + 24], 1);

        let pack = Pack::from_bytes(bytes).unwrap();
        assert_eq!(&*pack.read("room/1000.rdt").unwrap(), rdt.as_slice());
        assert_eq!(&*pack.read("movie/oj.avi").unwrap(), film.as_slice());
    }

    #[test]
    fn compress_entries_keeps_small_entries_raw() {
        let mut writer = PackWriter::new();
        writer.add("a.txt", b"x".to_vec()).unwrap();
        assert_eq!(writer.compress_entries(1, |_| false).unwrap(), 0);
        let bytes = writer.to_bytes().unwrap();
        assert_eq!(bytes[HEADER_LEN + 24], 0);
        let pack = Pack::from_bytes(bytes).unwrap();
        assert_eq!(&*pack.read("a.txt").unwrap(), b"x");
    }

    #[test]
    fn compress_entries_is_deterministic() {
        let entries = [
            ("room/1000.rdt", vec![3u8; 9_000]),
            (
                "roomcut/100_000.bmp",
                (0..=255u8).cycle().take(4_096).collect(),
            ),
            ("bgm/013.wav", vec![0u8; 1_000]),
        ];
        let mut one = PackWriter::new();
        let mut many = PackWriter::new();
        for (path, data) in &entries {
            one.add(path, data.clone()).unwrap();
            many.add(path, data.clone()).unwrap();
        }
        assert_eq!(one.compress_entries(1, |_| false).unwrap(), 3);
        assert_eq!(many.compress_entries(4, |_| false).unwrap(), 3);
        assert_eq!(one.to_bytes().unwrap(), many.to_bytes().unwrap());
    }

    #[test]
    fn shared_entries_compress_once_and_match_separate_copies() {
        let data = vec![5u8; 32 * 1024];
        let paths = [
            "room/1000/cut/00.bmp",
            "room/1000/cut/01.bmp",
            "room/a000/cut/00.bmp",
        ];
        let mut shared = PackWriter::new();
        let mut copies = PackWriter::new();
        let blob = Arc::new(data.clone());
        for path in paths {
            shared.add_shared(path, Arc::clone(&blob)).unwrap();
            copies.add(path, data.clone()).unwrap();
        }
        drop(blob);
        assert_eq!(shared.compress_entries(2, |_| false).unwrap(), 3);
        assert_eq!(copies.compress_entries(2, |_| false).unwrap(), 3);
        // Every alias holds the owner's frame, not a copy of it.
        let frames: Vec<_> = shared
            .entries
            .iter()
            .map(|entry| Arc::as_ptr(&entry.data))
            .collect();
        assert!(frames.iter().all(|frame| *frame == frames[0]));
        assert_eq!(shared.to_bytes().unwrap(), copies.to_bytes().unwrap());
        let pack = Pack::from_bytes(shared.to_bytes().unwrap()).unwrap();
        for path in paths {
            assert_eq!(&*pack.read(path).unwrap(), data.as_slice());
        }
    }

    #[test]
    fn reader_rejects_a_corrupt_zstd_entry() {
        let mut bytes = single_entry_pack("a.txt", b"not a zstd frame");
        bytes[HEADER_LEN + 24] = 1;
        let pack = Pack::from_bytes(bytes).unwrap();
        let err = pack.read("a.txt").unwrap_err().to_string();
        assert!(err.contains("a.txt"), "{err}");
    }

    #[test]
    fn a_compressed_manifest_is_still_parsed() {
        let manifest = manifest::Manifest::base("demo");
        let mut writer = PackWriter::new();
        writer
            .add(manifest::ENTRY, manifest.render().into_bytes())
            .unwrap();
        writer.add("room/1000.rdt", vec![5u8; 32 * 1024]).unwrap();
        // The manifest is tiny, so it may or may not shrink; either way the
        // reader must parse it.
        writer.compress_entries(2, |_| false).unwrap();
        let pack = Pack::from_bytes(writer.to_bytes().unwrap()).unwrap();
        assert_eq!(pack.manifest(), Some(&manifest));
    }

    #[test]
    fn decompression_refuses_a_declared_size_over_the_cap() {
        // A hand-built frame header that declares 4096 bytes with no blocks.
        let frame = [0x28, 0xB5, 0x2F, 0xFD, 0xA0, 0x00, 0x10, 0x00, 0x00];
        assert_eq!(
            zstd::zstd_safe::get_frame_content_size(&frame).unwrap(),
            Some(4096)
        );
        let err = decompress_zstd_with_cap(&frame, "a.bin", 1024)
            .unwrap_err()
            .to_string();
        assert!(err.contains("limit"), "{err}");
    }

    #[test]
    fn decompression_refuses_output_over_the_cap() {
        // A streaming encoder writes no content size, so the cap is enforced
        // by the read loop rather than the declared-size check.
        let mut encoder = zstd::stream::write::Encoder::new(Vec::new(), 1).unwrap();
        encoder.write_all(&[7u8; 4096]).unwrap();
        let frame = encoder.finish().unwrap();
        assert_eq!(
            zstd::zstd_safe::get_frame_content_size(&frame).unwrap(),
            None
        );
        assert_eq!(
            decompress_zstd_with_cap(&frame, "a.bin", 4096)
                .unwrap()
                .len(),
            4096
        );
        let err = decompress_zstd_with_cap(&frame, "a.bin", 1024)
            .unwrap_err()
            .to_string();
        assert!(err.contains("limit"), "{err}");
    }

    #[test]
    fn over_cap_entries_are_kept_raw() {
        let mut writer = PackWriter::new();
        writer.add("a.bin", vec![3u8; 4096]).unwrap();
        assert_eq!(
            writer
                .compress_entries_capped(1, |_| false, 1024, |_| {})
                .unwrap(),
            0
        );
        let bytes = writer.to_bytes().unwrap();
        assert_eq!(bytes[HEADER_LEN + 24], 0);
        // Raised to the entry's own size, the same entry compresses.
        assert_eq!(
            writer
                .compress_entries_capped(1, |_| false, 4096, |_| {})
                .unwrap(),
            1
        );
    }

    #[test]
    fn compress_reports_every_claimed_entry() {
        let mut writer = PackWriter::new();
        writer.add("room/1000.rdt", vec![3u8; 4096]).unwrap();
        writer.add("movie/oj.avi", vec![1u8, 2, 3, 4]).unwrap();
        writer.add("tiny.bin", b"x".to_vec()).unwrap();
        writer.add("over-cap.bin", vec![5u8; 8192]).unwrap();

        let reported = Mutex::new(Vec::new());
        let compressed = writer
            .compress_entries_capped(
                2,
                |path| path.ends_with(".avi"),
                4096,
                |path| {
                    reported
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .push(path.to_string());
                },
            )
            .unwrap();
        assert_eq!(compressed, 1, "only the RDT fits the cap and shrinks");

        let mut reported = reported
            .into_inner()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        reported.sort();
        assert_eq!(
            reported,
            ["movie/oj.avi", "over-cap.bin", "room/1000.rdt", "tiny.bin"],
            "exempt, over-cap and unprofitable entries are reported too"
        );
    }

    #[test]
    fn rejects_truncated_toc() {
        let bytes = single_entry_pack("a.txt", b"x");
        assert!(Pack::from_bytes(bytes[..20].to_vec()).is_err());

        let mut counted = empty_pack();
        counted[6..10].copy_from_slice(&3u32.to_le_bytes());
        assert!(Pack::from_bytes(counted).is_err());
    }

    #[test]
    fn rejects_an_entry_count_over_the_cap_before_allocating() {
        let mut counted = empty_pack();
        let huge = u32::try_from(budget::MAX_PACK_ENTRIES + 1).unwrap();
        counted[6..10].copy_from_slice(&huge.to_le_bytes());
        let message = budget::assert_cap_error(Pack::from_bytes(counted));
        assert!(message.contains("entry count"), "{message}");
    }

    #[test]
    fn rejects_an_entry_length_over_the_cap() {
        let mut bytes = single_entry_pack("a.txt", b"xyz");
        write_u64(&mut bytes, HEADER_LEN + 16, budget::MAX_ENTRY_BYTES + 1);
        let message = budget::assert_cap_error(Pack::from_bytes(bytes));
        assert!(message.contains("length"), "{message}");
    }

    #[test]
    fn rejects_out_of_bounds_data() {
        let mut bytes = single_entry_pack("a.txt", b"xyz");
        let len = bytes.len() as u64;
        write_u64(&mut bytes, HEADER_LEN + 8, len - 2);
        assert!(Pack::from_bytes(bytes).is_err());

        let mut bytes = single_entry_pack("a.txt", b"xyz");
        let len = bytes.len() as u64;
        write_u64(&mut bytes, HEADER_LEN + 16, len + 1);
        assert!(Pack::from_bytes(bytes).is_err());

        let mut bytes = single_entry_pack("a.txt", b"xyz");
        write_u64(&mut bytes, HEADER_LEN + 8, u64::MAX);
        write_u64(&mut bytes, HEADER_LEN + 16, u64::MAX);
        assert!(Pack::from_bytes(bytes).is_err());
    }

    #[test]
    fn rejects_path_without_nul_terminator() {
        let mut bytes = single_entry_pack("a.txt", b"xyz");
        let data_offset = (HEADER_LEN + ENTRY_LEN + "a.txt".len() + 1) as u64;
        write_u64(&mut bytes, HEADER_LEN, data_offset);
        assert!(Pack::from_bytes(bytes).is_err());
    }

    #[test]
    fn rejects_invalid_utf8_path() {
        let mut bytes = single_entry_pack("a.txt", b"x");
        bytes[HEADER_LEN + ENTRY_LEN] = 0xFF;
        assert!(Pack::from_bytes(bytes).is_err());
    }

    #[test]
    fn rejects_huge_u64_offsets() {
        let mut bytes = single_entry_pack("a.txt", b"xyz");
        write_u64(&mut bytes, HEADER_LEN, u64::MAX);
        assert!(Pack::from_bytes(bytes).is_err());

        let mut bytes = single_entry_pack("a.txt", b"xyz");
        write_u64(&mut bytes, HEADER_LEN + 8, u64::MAX - 1);
        write_u64(&mut bytes, HEADER_LEN + 16, 8);
        assert!(Pack::from_bytes(bytes).is_err());
    }

    #[test]
    fn write_then_open() {
        let path = std::env::temp_dir().join(format!(
            "arklay-pack-{}-write-then-open.akpak",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(path.parent().unwrap());
        let mut writer = PackWriter::new();
        writer.add("a.bin", vec![7, 8, 9]).unwrap();
        writer.write(&path).unwrap();
        let pack = Pack::open(&path).unwrap();
        assert_eq!(&*pack.read("A.BIN").unwrap(), &[7, 8, 9]);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn hd_art_under_the_old_htexture_name_reads_as_hires() {
        let mut writer = PackWriter::new();
        writer
            .add("htexture/bgd/0259741A.webp", b"art".to_vec())
            .unwrap();
        let pack = Pack::from_bytes(writer.to_bytes().unwrap()).unwrap();
        assert!(pack.contains("hires/bgd/0259741A.webp"));
        assert!(!pack.contains("htexture/bgd/0259741A.webp"));
        assert_eq!(*pack.read("hires/bgd/0259741a.webp").unwrap(), *b"art");
        assert_eq!(current_name("room/htexture/x"), "room/htexture/x");
    }

    #[test]
    fn a_mod_image_is_streamed_and_reads_like_one_in_memory() {
        let dir = TempDir::new("streamed");
        let path = dir.join("mod.akpak");
        let mut writer = PackWriter::new();
        writer
            .add(manifest::ENTRY, mod_manifest("hd", "re1", 10))
            .unwrap();
        writer.add("movie/00.mp4", vec![5; 4096]).unwrap();
        writer
            .add("hires/bgd/0259741A.webp", b"art".repeat(500))
            .unwrap();
        writer.add("same.bin", b"art".repeat(500)).unwrap();
        writer
            .compress_entries(1, |path| path.ends_with(".mp4"))
            .unwrap();
        writer.write(&path).unwrap();

        let streamed = Pack::open(&path).unwrap();
        let memory = Pack::from_bytes(std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            read_entry(&path, "movie/00.mp4").unwrap(),
            Some(vec![5; 4096])
        );
        assert_eq!(read_entry(&path, "missing.webp").unwrap(), None);
        assert!(streamed.image.is_some() && memory.image.is_none());
        assert!(streamed.data.len() < memory.data.len());
        assert_eq!(streamed.manifest(), memory.manifest());
        assert_eq!(
            streamed.entries().collect::<Vec<_>>(),
            memory.entries().collect::<Vec<_>>()
        );
        for path in memory.paths() {
            assert_eq!(
                *streamed.read(path).unwrap(),
                *memory.read(path).unwrap(),
                "{path}"
            );
        }

        // A small base pack is still held in memory.
        let base = dir.join("base.akpak");
        let mut writer = PackWriter::new();
        writer
            .add(
                manifest::ENTRY,
                manifest::Manifest::base("re1").render().into_bytes(),
            )
            .unwrap();
        writer.add("a.bin", vec![1, 2, 3]).unwrap();
        writer.write(&base).unwrap();
        assert!(Pack::open(&base).unwrap().image.is_none());
    }

    /// Files given to an open pack read as entries an image written with
    /// them holds: a replaced entry, new ones in pack order, whether the
    /// image is in memory or streamed, and the manifest when it is one.
    #[test]
    fn files_given_to_an_open_pack_read_as_its_own_entries() {
        let dir = TempDir::new("set-files");
        let manifest = |hash: &str| {
            let mut manifest = manifest::Manifest::base("re2");
            manifest.source_hash = Some(hash.to_owned());
            manifest.render().into_bytes()
        };
        let write = |name: &str, files: &[(&str, &[u8])]| {
            let path = dir.join(name);
            let mut writer = PackWriter::new();
            for (entry, data) in files {
                writer.add(entry, data.to_vec()).unwrap();
            }
            writer.compress_entries(1, |_| false).unwrap();
            writer.write(&path).unwrap();
            path
        };
        let room: &[u8] = &[7; 3000];
        let whole = write(
            "whole.akpak",
            &[
                (manifest::ENTRY, &manifest("new")),
                ("room/1000/room.rdt", room),
                ("Game/new_game.lua", b"return 2"),
                ("language/en-US.txt", b"B = \"b\"\nA = \"a\"\n"),
                ("ui/title.lua", b"return 3"),
            ],
        );
        let bare = write(
            "bare.akpak",
            &[
                (manifest::ENTRY, &manifest("old")),
                ("room/1000/room.rdt", room),
                ("language/en-US.txt", b"A = \"a\"\n"),
            ],
        );
        let files = || {
            vec![
                ("ui/title.lua".to_owned(), b"return 3".to_vec()),
                (manifest::ENTRY.to_owned(), manifest("new")),
                (
                    "language/en-US.txt".to_owned(),
                    b"B = \"b\"\nA = \"a\"\n".to_vec(),
                ),
                ("Game/new_game.lua".to_owned(), b"return 2".to_vec()),
            ]
        };
        let whole = Pack::open(&whole).unwrap();
        let len = std::fs::metadata(&bare).unwrap().len();
        for stream_above in [len, 0] {
            let mut pack = Pack::open_with_threshold(&bare, stream_above).unwrap();
            assert_eq!(pack.image.is_some(), stream_above == 0);
            pack.set_files(files()).unwrap();
            assert_eq!(
                pack.paths().collect::<Vec<_>>(),
                whole.paths().collect::<Vec<_>>()
            );
            for path in whole.paths() {
                assert_eq!(*pack.read(path).unwrap(), *whole.read(path).unwrap());
            }
            assert_eq!(pack.manifest(), whole.manifest());
            assert_eq!(*pack.read("game/NEW_GAME.lua").unwrap(), *b"return 2");
            let (stored, zstd) = pack.read_stored("ui/title.lua").unwrap();
            assert_eq!((&*stored, zstd), (&b"return 3"[..], false));
            assert!(!pack.is_layered());
        }
        let mut pack = Pack::open(&bare).unwrap();
        assert!(
            pack.set_files(vec![("../escape.lua".to_owned(), Vec::new())])
                .is_err()
        );
    }

    #[test]
    fn a_base_image_above_the_threshold_is_streamed_and_reads_like_one_in_memory() {
        let dir = TempDir::new("streamed-base");
        let path = dir.join("base.akpak");
        let mut writer = PackWriter::new();
        writer
            .add(
                manifest::ENTRY,
                manifest::Manifest::base("re2").render().into_bytes(),
            )
            .unwrap();
        writer.add("room/1000/room.rdt", vec![7; 3000]).unwrap();
        writer.add("movie/00.mp4", b"film".repeat(2000)).unwrap();
        writer.add("a.bin", vec![1, 2, 3]).unwrap();
        writer
            .compress_entries(1, |path| path.ends_with(".mp4"))
            .unwrap();
        writer.write(&path).unwrap();
        let len = std::fs::metadata(&path).unwrap().len();

        let memory = Pack::open_with_threshold(&path, len).unwrap();
        let streamed = Pack::open_with_threshold(&path, len - 1).unwrap();
        assert!(memory.image.is_none() && streamed.image.is_some());
        assert!(streamed.data.len() < memory.data.len());
        assert_eq!(streamed.manifest(), memory.manifest());
        assert_eq!(streamed.source.as_deref(), Some(path.as_path()));
        assert!(
            streamed
                .entries
                .iter()
                .any(|entry| entry.compression == Compression::Zstd)
                && streamed
                    .entries
                    .iter()
                    .any(|entry| entry.compression == Compression::None)
        );
        assert_eq!(
            streamed.entries().collect::<Vec<_>>(),
            memory.entries().collect::<Vec<_>>()
        );
        for path in memory.paths() {
            assert_eq!(
                *streamed.read(path).unwrap(),
                *memory.read(path).unwrap(),
                "{path}"
            );
            let (stored, zstd) = streamed.read_stored(path).unwrap();
            let (memory_stored, memory_zstd) = memory.read_stored(path).unwrap();
            assert_eq!((&*stored, zstd), (&*memory_stored, memory_zstd), "{path}");
        }
        assert_eq!(
            *streamed.read("movie/00.mp4").unwrap(),
            b"film".repeat(2000)
        );
        assert_eq!(*streamed.read("a.bin").unwrap(), [1, 2, 3]);

        // Renaming a new image over the path leaves the open pack reading the
        // old file.
        let mut replacement = PackWriter::new();
        replacement.add("a.bin", vec![9]).unwrap();
        replacement.write(&path).unwrap();
        assert_eq!(*streamed.read("a.bin").unwrap(), [1, 2, 3]);
    }

    #[test]
    fn a_streamed_image_cut_short_fails_to_open_or_read() {
        let dir = TempDir::new("streamed-short");
        let path = dir.join("mod.akpak");
        let mut writer = PackWriter::new();
        writer
            .add(manifest::ENTRY, mod_manifest("hd", "re1", 10))
            .unwrap();
        writer.add("z.bin", vec![9; 64]).unwrap();
        writer.write(&path).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        std::fs::write(&path, &bytes[..bytes.len() - 1]).unwrap();
        assert!(Pack::open_streamed(&path, bytes.len() as u64 - 1).is_err());
    }

    #[test]
    fn a_directory_pack_indexes_and_reads_regular_files_lazily() {
        let dir = TempDir::new("directory");
        std::fs::create_dir_all(dir.join("room")).unwrap();
        std::fs::create_dir_all(dir.join("bgm")).unwrap();
        std::fs::write(
            dir.join("manifest.toml"),
            manifest::Manifest::base("re1").render(),
        )
        .unwrap();
        std::fs::write(dir.join("room/1000.rdt"), b"rdt").unwrap();
        std::fs::write(dir.join("bgm/013.wav"), b"wav").unwrap();

        let pack = Pack::open(&dir.path).unwrap();
        assert_eq!(pack.source(), Some(dir.path.as_path()));
        assert_eq!(pack.manifest().unwrap().id, "re1");
        assert_eq!(
            pack.paths().collect::<Vec<_>>(),
            ["bgm/013.wav", "manifest.toml", "room/1000.rdt"]
        );
        assert_eq!(
            pack.entries().map(|entry| entry.size()).collect::<Vec<_>>(),
            [3, manifest::Manifest::base("re1").render().len(), 3]
        );
        assert!(pack.contains("ROOM/1000.RDT"));
        assert_eq!(&*pack.read("room/1000.rdt").unwrap(), b"rdt");
        assert_eq!(&*pack.read("BGM/013.WAV").unwrap(), b"wav");
        assert_eq!(pack.layer_of("room/1000.rdt"), Some(dir.path.as_path()));

        // Directory entries are read on demand, not copied into the pack.
        std::fs::remove_file(dir.join("room/1000.rdt")).unwrap();
        assert!(pack.read("room/1000.rdt").is_err());
    }

    #[test]
    fn a_directory_mod_layer_shadows_a_pack() {
        let dir = TempDir::new("directory-layer");
        let base = dir.join("base.akpak");
        write_pack(
            &base,
            &[
                (
                    manifest::ENTRY,
                    &manifest::Manifest::base("base").render().into_bytes(),
                ),
                ("x.txt", b"base"),
            ],
        );
        let layer = dir.join("mod");
        write_mod_dir(&layer, "dir-mod", "base", 10, b"layer");

        let layered = Pack::open_layered(&base, std::slice::from_ref(&layer)).unwrap();
        assert_eq!(&*layered.read("x.txt").unwrap(), b"layer");
        assert_eq!(layered.layer_of("x.txt"), Some(layer.as_path()));
        assert_eq!(layered.depth_of("X.TXT"), Some(1));
        assert_eq!(layered.depth_of("missing.txt"), None);
        assert_eq!(Pack::open(&base).unwrap().depth_of("x.txt"), Some(0));
        assert!(layered.warnings().is_empty());
    }

    #[test]
    fn layer_options_filter_and_order_discovered_mods() {
        let dir = TempDir::new("layer-options");
        let base = dir.join("base.akpak");
        let base_manifest = manifest::Manifest::base("base").render().into_bytes();
        write_pack(
            &base,
            &[(manifest::ENTRY, &base_manifest), ("x.txt", b"base")],
        );
        let a = dir.join("a");
        let b = dir.join("b");
        let c = dir.join("c");
        write_mod_dir(&a, "a", "base", 30, b"a");
        write_mod_dir(&b, "b", "base", 20, b"b");
        write_mod_dir(&c, "c", "base", 10, b"c");
        let layers = [
            ModLayer {
                path: &a,
                explicit: false,
            },
            ModLayer {
                path: &b,
                explicit: false,
            },
            ModLayer {
                path: &c,
                explicit: false,
            },
        ];

        // The configured order puts a and b before the unlisted c; c's lower
        // manifest load_order only breaks ties after the configured ranks.
        let layered = Pack::open_layered_with(
            &base,
            &layers,
            &LayerOptions {
                order: vec!["b".into(), "a".into()],
                ..LayerOptions::default()
            },
        )
        .unwrap();
        let ids: Vec<&str> = layered
            .overrides()
            .map(|layer| layer.manifest().unwrap().id.as_str())
            .collect();
        assert_eq!(ids, ["b", "a", "c"]);
        assert_eq!(&*layered.read("x.txt").unwrap(), b"c");

        // `enabled` narrows the discovered set, and `disabled` wins over it.
        let layered = Pack::open_layered_with(
            &base,
            &layers,
            &LayerOptions {
                enabled: Some(vec!["a".into(), "b".into()]),
                disabled: vec!["b".into()],
                ..LayerOptions::default()
            },
        )
        .unwrap();
        let ids: Vec<&str> = layered
            .overrides()
            .map(|layer| layer.manifest().unwrap().id.as_str())
            .collect();
        assert_eq!(ids, ["a"]);
        assert!(layered.warnings().is_empty());
    }

    #[test]
    fn an_explicit_layer_bypasses_the_config_filter_with_a_warning() {
        let dir = TempDir::new("explicit-layer");
        let base = dir.join("base.akpak");
        let base_manifest = manifest::Manifest::base("base").render().into_bytes();
        write_pack(
            &base,
            &[(manifest::ENTRY, &base_manifest), ("x.txt", b"base")],
        );
        let a = dir.join("a");
        write_mod_dir(&a, "a", "base", 0, b"a");
        let layers = [ModLayer {
            path: &a,
            explicit: true,
        }];
        let layered = Pack::open_layered_with(
            &base,
            &layers,
            &LayerOptions {
                enabled: Some(Vec::new()),
                disabled: vec!["a".into()],
                ..LayerOptions::default()
            },
        )
        .unwrap();
        assert_eq!(&*layered.read("x.txt").unwrap(), b"a");
        assert!(
            layered.warnings()[0].contains("explicit mod \"a\" is disabled"),
            "{:?}",
            layered.warnings()
        );

        // An enabled id that was not discovered is reported once.
        let layered = Pack::open_layered_with(
            &base,
            &[],
            &LayerOptions {
                enabled: Some(vec!["missing".into()]),
                ..LayerOptions::default()
            },
        )
        .unwrap();
        assert!(
            layered.warnings()[0].contains("enabled but was not discovered"),
            "{:?}",
            layered.warnings()
        );
    }

    /// Write a directory mod source with one `x.txt` entry.
    fn write_mod_dir(path: &Path, id: &str, base: &str, load_order: i32, data: &[u8]) {
        std::fs::create_dir_all(path).unwrap();
        std::fs::write(
            path.join(manifest::ENTRY),
            mod_manifest(id, base, load_order),
        )
        .unwrap();
        std::fs::write(path.join("x.txt"), data).unwrap();
    }

    /// Entries in unsorted, mixed-case order: compressible, exempt,
    /// incompressible, tiny and empty.
    fn stream_entries() -> Vec<(String, Vec<u8>)> {
        vec![
            ("room/1000.rdt".into(), vec![3u8; 1_000]),
            ("movie/oj.avi".into(), vec![5u8; 4_096]),
            ("big.tim".into(), vec![1u8; 8_192]),
            ("A.txt".into(), b"x".to_vec()),
            ("empty.bin".into(), Vec::new()),
            (
                "roomcut/100_000.bmp".into(),
                (0..=255u8).cycle().take(4_096).collect(),
            ),
        ]
    }

    /// The pack the in-memory writer produces for `entries`, compressed as
    /// `pack convert mod` compresses them.
    fn in_memory_pack(entries: &[(String, Vec<u8>)]) -> Vec<u8> {
        let mut writer = PackWriter::new();
        for (path, data) in entries {
            writer.add(path, data.clone()).unwrap();
        }
        writer
            .compress_entries(3, |path| path.ends_with(".avi"))
            .unwrap();
        writer.to_bytes().unwrap()
    }

    /// Stream `entries` to `out` with `jobs` workers.
    fn stream(out: &Path, entries: &[(String, Vec<u8>)], jobs: usize) -> Result<()> {
        let paths: Vec<String> = entries.iter().map(|(path, _)| path.clone()).collect();
        stream_pack(
            out,
            &paths,
            jobs,
            |path| path.ends_with(".avi"),
            |index| Ok(entries[index].1.clone()),
        )
    }

    #[test]
    fn a_streamed_pack_matches_the_in_memory_writer() {
        let dir = TempDir::new("stream-identical");
        let entries = stream_entries();
        let expected = in_memory_pack(&entries);
        for jobs in [0, 1, 3, 16] {
            let out = dir.join(&format!("out-{jobs}.akpak"));
            stream(&out, &entries, jobs).unwrap();
            assert_eq!(std::fs::read(&out).unwrap(), expected, "jobs {jobs}");
        }
        let pack = Pack::open(&dir.join("out-1.akpak")).unwrap();
        for (path, data) in &entries {
            assert_eq!(*pack.read(path).unwrap(), **data, "{path}");
        }
    }

    #[test]
    fn a_streamed_pack_produces_each_entry_once_in_path_order() {
        let dir = TempDir::new("stream-order");
        let entries = stream_entries();
        let paths: Vec<String> = entries.iter().map(|(path, _)| path.clone()).collect();
        let mut produced = Vec::new();
        stream_pack(
            &dir.join("out.akpak"),
            &paths,
            4,
            |_| false,
            |index| {
                produced.push(paths[index].to_ascii_lowercase());
                Ok(entries[index].1.clone())
            },
        )
        .unwrap();
        let mut sorted: Vec<String> = paths.iter().map(|path| path.to_ascii_lowercase()).collect();
        sorted.sort();
        assert_eq!(produced, sorted);
    }

    #[test]
    fn a_streamed_pack_matches_with_many_entries_and_workers() {
        let dir = TempDir::new("stream-many");
        let entries: Vec<(String, Vec<u8>)> = (0..300u32)
            .rev()
            .map(|index| {
                let data = (0..(index % 37) * 211)
                    .map(|byte| (byte * index % 7) as u8)
                    .collect();
                (format!("dir{}/entry{index:03}.bin", index % 5), data)
            })
            .collect();
        let out = dir.join("out.akpak");
        stream(&out, &entries, 8).unwrap();
        assert_eq!(std::fs::read(&out).unwrap(), in_memory_pack(&entries));
    }

    #[test]
    fn a_streamed_pack_lets_entries_larger_than_the_in_flight_cap_through() {
        let dir = TempDir::new("stream-large");
        // Exempt from compression so the test stays fast.
        let entries: Vec<(String, Vec<u8>)> = (0..3u8)
            .map(|index| {
                (
                    format!("movie/{index}.avi"),
                    vec![index; STREAM_IN_FLIGHT_BYTES + 1],
                )
            })
            .collect();
        let out = dir.join("out.akpak");
        stream(&out, &entries, 2).unwrap();
        let pack = Pack::open(&out).unwrap();
        for (path, data) in &entries {
            assert_eq!(*pack.read(path).unwrap(), **data, "{path}");
        }
    }

    #[test]
    fn an_empty_streamed_pack_matches_the_in_memory_writer() {
        let dir = TempDir::new("stream-empty");
        let out = dir.join("out.akpak");
        stream(&out, &[], 4).unwrap();
        assert_eq!(
            std::fs::read(&out).unwrap(),
            PackWriter::new().to_bytes().unwrap()
        );
    }

    #[test]
    fn a_streamed_pack_rejects_bad_paths_before_writing() {
        let dir = TempDir::new("stream-paths");
        let out = dir.join("out.akpak");
        let duplicate = vec![
            ("a.bin".to_string(), vec![1]),
            ("A.BIN".to_string(), vec![2]),
        ];
        assert!(stream(&out, &duplicate, 2).is_err());
        assert!(stream(&out, &[("../x".to_string(), vec![1])], 2).is_err());
        assert_eq!(std::fs::read_dir(&dir.path).unwrap().count(), 0);
    }

    #[test]
    fn a_panicking_compression_fails_the_pack_instead_of_hanging() {
        let dir = TempDir::new("stream-worker-panic");
        let out = dir.join("out.akpak");
        let entries: Vec<(String, Vec<u8>)> = (0..50u32)
            .map(|index| (format!("e{index:03}.bin"), vec![index as u8; 512]))
            .collect();
        let paths: Vec<String> = entries.iter().map(|(path, _)| path.clone()).collect();
        let err = stream_pack(
            &out,
            &paths,
            2,
            |path| {
                assert!(path != "e010.bin", "keep_raw panicked");
                false
            },
            |index| Ok(entries[index].1.clone()),
        )
        .unwrap_err();
        assert!(format!("{err:#}").contains("e010.bin"), "{err:#}");
        assert_eq!(std::fs::read_dir(&dir.path).unwrap().count(), 0);
    }

    #[test]
    fn a_panicking_producer_leaves_no_temporary_file() {
        let dir = TempDir::new("stream-produce-panic");
        let out = dir.join("out.akpak");
        let paths = vec!["a.bin".to_string(), "b.bin".to_string()];
        let panicked = std::panic::catch_unwind(|| {
            stream_pack(
                &out,
                &paths,
                2,
                |_| false,
                |index| {
                    assert!(index == 0, "produce panicked");
                    Ok(vec![1; 64])
                },
            )
        });
        assert!(panicked.is_err());
        assert_eq!(std::fs::read_dir(&dir.path).unwrap().count(), 0);
    }

    #[test]
    fn a_failed_entry_leaves_no_pack_behind() {
        let dir = TempDir::new("stream-fail");
        let out = dir.join("out.akpak");
        std::fs::write(&out, b"previous").unwrap();
        let entries = stream_entries();
        let paths: Vec<String> = entries.iter().map(|(path, _)| path.clone()).collect();
        for jobs in [1, 4] {
            let err = stream_pack(
                &out,
                &paths,
                jobs,
                |_| false,
                |index| {
                    if paths[index] == "movie/oj.avi" {
                        bail!("cannot read the film");
                    }
                    Ok(entries[index].1.clone())
                },
            )
            .unwrap_err();
            assert!(
                format!("{err:#}").contains("cannot read the film"),
                "{err:#}"
            );
            // The previous pack is untouched and no temporary file is left.
            assert_eq!(std::fs::read(&out).unwrap(), b"previous");
            assert_eq!(std::fs::read_dir(&dir.path).unwrap().count(), 1);
        }
    }

    /// Self-deleting temporary directory unique to this process and label.
    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("arklay-pack-{}-{label}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self { path }
        }

        fn join(&self, name: &str) -> PathBuf {
            self.path.join(name)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    /// Write a pack of raw entries to `path`.
    fn write_pack(path: &Path, entries: &[(&str, &[u8])]) {
        let mut writer = PackWriter::new();
        for (entry, data) in entries {
            writer.add(entry, data.to_vec()).unwrap();
        }
        writer.write(path).unwrap();
    }

    /// A pack holding exactly these entries.
    fn pack_of(entries: &[(&str, &[u8])]) -> Pack {
        let mut writer = PackWriter::new();
        for (entry, data) in entries {
            writer.add(entry, data.to_vec()).unwrap();
        }
        Pack::from_bytes(writer.to_bytes().unwrap()).unwrap()
    }

    /// The rendered bytes of a mod manifest.
    fn mod_manifest(id: &str, base: &str, load_order: i32) -> Vec<u8> {
        manifest::Manifest {
            format: manifest::FORMAT,
            id: id.to_string(),
            name: None,
            version: None,
            description: None,
            kind: manifest::PackKind::Mod,
            base: Some(base.to_string()),
            load_order,
            language: None,
            engine: None,
            convert_version: None,
            source_hash: None,
            lua: Vec::new(),
            start_room: None,
            start_pos: None,
            start_angle: None,
            start_health: None,
            seed: None,
            generator_version: None,
            biorand_flags: None,
            plan_version: None,
            setup: Default::default(),
            character: None,
            region: None,
            ..manifest::Manifest::base("")
        }
        .render()
        .into_bytes()
    }

    #[test]
    fn read_stack_keeps_every_layer_in_order() {
        let dir = TempDir::new("read-stack");
        let base = dir.join("base.akpak");
        let mod_a = dir.join("mod-a.akpak");
        let base_manifest = manifest::Manifest::base("base").render().into_bytes();
        write_pack(
            &base,
            &[
                (manifest::ENTRY, &base_manifest),
                ("language/en-US.txt", b"base copy"),
                ("language/ja-JP.txt", b"base only"),
            ],
        );
        write_pack(
            &mod_a,
            &[
                (manifest::ENTRY, &mod_manifest("a", "base", 0)),
                ("language/en-US.txt", b"mod copy"),
            ],
        );

        let layered = Pack::open_layered(&base, &[mod_a]).unwrap();
        let copies = layered.read_stack("LANGUAGE/en-us.TXT");
        let stack: Vec<&[u8]> = copies.iter().map(|copy| &**copy).collect();
        assert_eq!(stack, [b"base copy".as_slice(), b"mod copy".as_slice()]);
        assert_eq!(layered.read_stack("language/ja-JP.txt").len(), 1);
        assert!(layered.read_stack("language/missing.txt").is_empty());
    }

    #[test]
    fn layers_shadow_entries_case_insensitively() {
        let dir = TempDir::new("layers");
        let base = dir.join("base.akpak");
        let mod_a = dir.join("mod-a.akpak");
        let mod_b = dir.join("mod-b.akpak");
        let base_manifest = manifest::Manifest::base("base").render().into_bytes();
        write_pack(
            &base,
            &[
                (manifest::ENTRY, &base_manifest),
                ("room/1000.rdt", b"base-room"),
                ("bgm/013.wav", b"music"),
            ],
        );
        write_pack(
            &mod_a,
            &[
                (manifest::ENTRY, &mod_manifest("a", "base", 0)),
                ("ROOM/1000.RDT", b"mod-a"),
            ],
        );
        write_pack(
            &mod_b,
            &[
                (manifest::ENTRY, &mod_manifest("b", "base", 10)),
                ("room/1000.rdt", b"mod-b"),
                ("new/file.bin", b"new"),
            ],
        );

        let layered = Pack::open_layered(&base, &[mod_a, mod_b.clone()]).unwrap();
        assert!(layered.is_layered());
        assert!(layered.warnings().is_empty());
        assert_eq!(layered.manifest().unwrap().id, "base");
        assert_eq!(&*layered.read("room/1000.rdt").unwrap(), b"mod-b");
        assert_eq!(&*layered.read("ROOM/1000.RDT").unwrap(), b"mod-b");
        assert_eq!(&*layered.read("BgM/013.WaV").unwrap(), b"music");
        assert!(layered.contains("new/file.bin"));
        assert!(!layered.contains("missing.bin"));
        assert!(layered.read("missing.bin").is_err());
        assert_eq!(
            layered.paths().collect::<Vec<_>>(),
            [
                "bgm/013.wav",
                "manifest.toml",
                "new/file.bin",
                "room/1000.rdt"
            ]
        );
        assert_eq!(layered.len(), 4);
        assert_eq!(
            layered
                .entries()
                .map(|entry| entry.size())
                .collect::<Vec<_>>(),
            [5, mod_manifest("b", "base", 10).len(), 3, 5]
        );
        assert_eq!(layered.layer_of("room/1000.rdt"), Some(mod_b.as_path()));
        assert_eq!(layered.layer_of("bgm/013.wav"), Some(base.as_path()));
        assert_eq!(layered.layer_of("missing.bin"), None);
        assert_eq!(layered.overrides().count(), 2);
    }

    #[test]
    fn a_mod_layer_shadows_a_compressed_entry() {
        let dir = TempDir::new("compressed-layer");
        let base = dir.join("base.akpak");
        let mod_a = dir.join("mod.akpak");

        let mut writer = PackWriter::new();
        writer.add("bgm/013.wav", vec![2u8; 16 * 1024]).unwrap();
        writer.add("room/1000.rdt", vec![1u8; 32 * 1024]).unwrap();
        writer.compress_entries(2, |_| false).unwrap();
        writer.write(&base).unwrap();

        let layer_bytes = vec![9u8; 8 * 1024];
        let mut writer = PackWriter::new();
        writer
            .add(manifest::ENTRY, mod_manifest("mod", "base", 0))
            .unwrap();
        writer.add("room/1000.rdt", layer_bytes.clone()).unwrap();
        writer
            .compress_entries(1, |path| path == manifest::ENTRY)
            .unwrap();
        writer.write(&mod_a).unwrap();

        let layered = Pack::open_layered(&base, &[mod_a]).unwrap();
        assert_eq!(
            &*layered.read("room/1000.rdt").unwrap(),
            layer_bytes.as_slice()
        );
        assert_eq!(&*layered.read("bgm/013.wav").unwrap(), &[2u8; 16 * 1024]);
    }

    #[test]
    fn later_layers_win_and_sort_by_load_order_then_id() {
        let dir = TempDir::new("order");
        let base = dir.join("base.akpak");
        let first = dir.join("first.akpak");
        let second = dir.join("second.akpak");
        let third = dir.join("third.akpak");
        write_pack(&base, &[("x.txt", b"base")]);
        write_pack(
            &first,
            &[
                (manifest::ENTRY, &mod_manifest("first", "base", 10)),
                ("x.txt", b"first"),
            ],
        );
        write_pack(
            &second,
            &[
                (manifest::ENTRY, &mod_manifest("second", "base", 10)),
                ("X.TXT", b"second"),
            ],
        );
        write_pack(
            &third,
            &[
                (manifest::ENTRY, &mod_manifest("third", "base", 0)),
                ("x.txt", b"third"),
            ],
        );

        // Passed out of order: load_order first, then id, decides application.
        let layered = Pack::open_layered(&base, &[first, second, third]).unwrap();
        let order: Vec<&str> = layered
            .overrides()
            .map(|layer| layer.manifest().unwrap().id.as_str())
            .collect();
        assert_eq!(order, ["third", "first", "second"]);
        assert_eq!(&*layered.read("x.txt").unwrap(), b"second");
        assert_eq!(&*layered.read("X.TXT").unwrap(), b"second");
    }

    #[test]
    fn hd_textures_apply_to_any_game_and_other_mods_do_not() {
        let dir = TempDir::new("hd-any-game");
        let base = dir.join("biorand-000042.akpak");
        write_pack(
            &base,
            &[(
                manifest::ENTRY,
                manifest::Manifest::base("biorand-000042")
                    .render()
                    .into_bytes()
                    .as_slice(),
            )],
        );
        let hd = dir.join("hd.akpak");
        write_pack(
            &hd,
            &[
                (manifest::ENTRY, &mod_manifest("hd", "re1", 0)),
                ("hires/bgd/0a1b2c3d.webp", b"pixels"),
            ],
        );
        let pack = Pack::open_layered(&base, &[hd]).unwrap();
        assert!(pack.contains("hires/bgd/0a1b2c3d.webp"));

        let rooms = dir.join("rooms.akpak");
        write_pack(
            &rooms,
            &[
                (manifest::ENTRY, &mod_manifest("rooms", "re1", 0)),
                ("hires/bgd/0a1b2c3d.webp", b"pixels"),
                ("room/100/room.scd", b"script"),
            ],
        );
        let err = Pack::open_layered(&base, &[rooms]).unwrap_err().to_string();
        assert!(err.contains("declares base"), "{err}");

        // A mod with nothing in it isn't an HD pack.
        let empty = dir.join("empty.akpak");
        write_pack(
            &empty,
            &[(manifest::ENTRY, &mod_manifest("empty", "re1", 0))],
        );
        assert!(Pack::open_layered(&base, &[empty]).is_err());
    }

    #[test]
    fn a_generated_pack_layers_the_mods_of_the_game_it_was_made_from() {
        let dir = TempDir::new("generated");
        let layer = |name: &str, base: &str| {
            let path = dir.join(&format!("{name}.akpak"));
            write_pack(
                &path,
                &[
                    (manifest::ENTRY, mod_manifest(name, base, 0).as_slice()),
                    ("x.txt", name.as_bytes()),
                ],
            );
            path
        };
        let base_pack = |name: &str, seed: Option<u32>, from: Option<&str>| {
            let mut manifest = manifest::Manifest::base(name);
            manifest.seed = seed;
            manifest.base = from.map(str::to_owned);
            let path = dir.join(&format!("{name}.akpak"));
            write_pack(
                &path,
                &[
                    (manifest::ENTRY, manifest.render().as_bytes()),
                    ("x.txt", b"base".as_slice()),
                ],
            );
            path
        };
        let layered = |base: &Path, layer: PathBuf| {
            Pack::open_layered(base, &[layer]).map(|pack| pack.read("x.txt").unwrap().into_owned())
        };

        // A seeded pack written before the generator recorded its base is
        // BioRand's, so RE 1's.
        let old = base_pack("biorand-000007", Some(7), None);
        assert_eq!(layered(&old, layer("one", "re1")).unwrap(), b"one");
        assert!(layered(&old, layer("two", "re2")).is_err());
        // One that names its base layers that game's mods, and its own id's.
        let named = base_pack("biorand-000042", Some(42), Some("re2"));
        assert_eq!(layered(&named, layer("three", "re2")).unwrap(), b"three");
        assert_eq!(
            layered(&named, layer("four", "biorand-000042")).unwrap(),
            b"four"
        );
        assert!(layered(&named, layer("five", "re1")).is_err());
        // Without a seed, `base` on a base pack changes nothing.
        let ordinary = base_pack("plain", None, Some("re1"));
        let err = layered(&ordinary, layer("six", "re1"))
            .unwrap_err()
            .to_string();
        assert!(err.contains("declares base"), "{err}");
    }

    #[test]
    fn layered_validation_reports_named_failures() {
        let dir = TempDir::new("validation");
        let base = dir.join("base.akpak");
        let base_manifest = manifest::Manifest::base("base").render().into_bytes();
        write_pack(
            &base,
            &[(manifest::ENTRY, &base_manifest), ("x.txt", b"base")],
        );

        let bare = dir.join("bare.akpak");
        write_pack(&bare, &[("x.txt", b"bare")]);
        let err = Pack::open_layered(&base, std::slice::from_ref(&bare))
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("bare.akpak") && err.contains("manifest.toml"),
            "{err}"
        );

        let wrong = dir.join("wrong.akpak");
        write_pack(
            &wrong,
            &[(manifest::ENTRY, &mod_manifest("wrong", "other", 0))],
        );
        let err = Pack::open_layered(&base, &[wrong]).unwrap_err().to_string();
        assert!(
            err.contains("\"other\"") && err.contains("\"base\""),
            "{err}"
        );

        let duplicate_a = dir.join("duplicate-a.akpak");
        let duplicate_b = dir.join("duplicate-b.akpak");
        write_pack(
            &duplicate_a,
            &[(manifest::ENTRY, &mod_manifest("same", "base", 0))],
        );
        write_pack(
            &duplicate_b,
            &[(manifest::ENTRY, &mod_manifest("same", "base", 1))],
        );
        let err = Pack::open_layered(&base, &[duplicate_a, duplicate_b.clone()])
            .unwrap_err()
            .to_string();
        assert!(err.contains("duplicate mod id"), "{err}");

        let err = Pack::open_layered(&base, &[duplicate_b.clone(), duplicate_b])
            .unwrap_err()
            .to_string();
        assert!(err.contains("duplicate mod layer path"), "{err}");

        let other_base = dir.join("other-base.akpak");
        write_pack(
            &other_base,
            &[(
                manifest::ENTRY,
                manifest::Manifest::base("x")
                    .render()
                    .into_bytes()
                    .as_slice(),
            )],
        );
        let err = Pack::open_layered(&base, &[other_base])
            .unwrap_err()
            .to_string();
        assert!(err.contains("expected mod"), "{err}");

        // A base without a manifest still checks a mod's declared base
        // against the stem id it adopts.
        let bare_mod = dir.join("bare-mod.akpak");
        write_pack(
            &bare_mod,
            &[(manifest::ENTRY, &mod_manifest("bare-mod", "other", 0))],
        );
        let err = Pack::open_layered(&bare, &[bare_mod])
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("\"other\"") && err.contains("\"bare\""),
            "{err}"
        );
    }

    #[test]
    fn base_without_manifest_defaults_to_its_stem() {
        let dir = TempDir::new("default-base");
        let base = dir.join("re1.akpak");
        write_pack(&base, &[("x.txt", b"base")]);

        let layered = Pack::open_layered(&base, &[]).unwrap();
        let manifest = layered.manifest().unwrap();
        assert_eq!(manifest.id, "re1");
        assert_eq!(manifest.kind, manifest::PackKind::Base);
        assert!(!layered.is_layered());
        assert_eq!(layered.warnings().len(), 1);
        assert!(
            layered.warnings()[0].contains("manifest.toml"),
            "{:?}",
            layered.warnings()
        );
    }

    #[test]
    fn single_pack_view_is_unchanged_by_layering() {
        let dir = TempDir::new("single");
        let base = dir.join("base.akpak");
        write_pack(
            &base,
            &[("b.txt", b"bb"), ("A.txt", b"aa"), ("c/C.bin", b"cc")],
        );

        let plain = Pack::open(&base).unwrap();
        let layered = Pack::open_layered(&base, &[]).unwrap();
        assert_eq!(
            plain.paths().collect::<Vec<_>>(),
            layered.paths().collect::<Vec<_>>()
        );
        assert_eq!(
            plain
                .entries()
                .map(|e| (e.path(), e.size()))
                .collect::<Vec<_>>(),
            layered
                .entries()
                .map(|e| (e.path(), e.size()))
                .collect::<Vec<_>>()
        );
        assert_eq!(plain.len(), layered.len());
        for path in plain.paths() {
            assert_eq!(
                plain.read(path).unwrap(),
                layered.read(path).unwrap(),
                "{path}"
            );
        }

        let memory = Pack::from_bytes(std::fs::read(&base).unwrap()).unwrap();
        assert_eq!(
            plain.paths().collect::<Vec<_>>(),
            memory.paths().collect::<Vec<_>>()
        );
        assert_eq!(plain.manifest(), None);
        assert!(memory.manifest().is_none());
    }

    #[test]
    fn asset_stems_resolve_by_extension_priority() {
        let pack = pack_of(&[
            ("roomcut/100_000.bmp", b"bmp"),
            ("roomcut/100_000.png", b"png"),
            ("roomcut/100_000.webp", b"webp"),
            ("roomcut/100_001.bmp", b"bmp-only"),
            ("roomcut/100_002.tim", b"tim"),
            ("roomcut/100_002.pix", b"pix"),
        ]);
        let asset = pack
            .read_asset("roomcut/100_000", AssetClass::Image)
            .unwrap()
            .unwrap();
        assert_eq!(asset.path(), "roomcut/100_000.webp");
        assert_eq!(asset.data(), b"webp");
        assert_eq!(asset.extension(), "webp");
        // The shadowed copy is the next candidate in the same order.
        assert_eq!(
            asset.shadowed().unwrap().unwrap().path(),
            "roomcut/100_000.png"
        );
        assert_eq!(
            pack.read_asset("roomcut/100_001", AssetClass::Image)
                .unwrap()
                .unwrap()
                .data(),
            b"bmp-only"
        );
        // A lower-priority extension still resolves when it is the only one.
        let asset = pack
            .read_asset("roomcut/100_002", AssetClass::Image)
            .unwrap()
            .unwrap();
        assert_eq!(asset.path(), "roomcut/100_002.tim");
        assert_eq!(
            asset.shadowed().unwrap().unwrap().path(),
            "roomcut/100_002.pix"
        );
        assert!(
            pack.read_asset("roomcut/999", AssetClass::Image)
                .unwrap()
                .is_none()
        );
        // Case is ignored on the stem as everywhere else.
        assert_eq!(
            pack.read_asset("ROOMCUT/100_000", AssetClass::Image)
                .unwrap()
                .unwrap()
                .path(),
            "roomcut/100_000.webp"
        );
        // An entry of another class does not resolve.
        assert!(
            pack.read_asset("roomcut/100_000", AssetClass::Audio)
                .unwrap()
                .is_none()
        );
        assert!(pack.has_asset("roomcut/100_000", AssetClass::Image));
        assert!(!pack.has_asset("roomcut/100_003", AssetClass::Image));
    }

    #[test]
    fn layers_win_before_extension_priority() {
        let dir = TempDir::new("asset-layers");
        let base = dir.join("base.akpak");
        let mod_a = dir.join("mod.akpak");
        let base_manifest = manifest::Manifest::base("base").render().into_bytes();
        write_pack(
            &base,
            &[
                (manifest::ENTRY, &base_manifest),
                ("roomcut/100_000.webp", b"base-webp"),
                ("bgm/013.wav", b"base-wav"),
            ],
        );
        write_pack(
            &mod_a,
            &[
                (manifest::ENTRY, &mod_manifest("a", "base", 0)),
                ("roomcut/100_000.bmp", b"mod-bmp"),
                ("bgm/013.ogg", b"mod-ogg"),
            ],
        );

        let layered = Pack::open_layered(&base, &[mod_a]).unwrap();
        // The mod's lower-priority BMP beats the base's WebP: the override is
        // decided per layer first.
        let asset = layered
            .read_asset("roomcut/100_000", AssetClass::Image)
            .unwrap()
            .unwrap();
        assert_eq!(asset.path(), "roomcut/100_000.bmp");
        assert_eq!(
            asset.shadowed().unwrap().unwrap().path(),
            "roomcut/100_000.webp"
        );
        let asset = layered
            .read_asset("bgm/013", AssetClass::Audio)
            .unwrap()
            .unwrap();
        assert_eq!(asset.path(), "bgm/013.ogg");
        assert_eq!(asset.shadowed().unwrap().unwrap().path(), "bgm/013.wav");
        // `has_asset` sees the same resolution without reading any bytes.
        assert!(layered.has_asset("bgm/013", AssetClass::Audio));
        assert!(!layered.has_asset("bgm/999", AssetClass::Audio));
    }

    #[test]
    fn an_unreadable_asset_entry_is_an_error() {
        let mut bytes = single_entry_pack("a.webp", b"not a zstd frame");
        bytes[HEADER_LEN + 24] = 1;
        let pack = Pack::from_bytes(bytes).unwrap();
        assert!(pack.read_asset("a", AssetClass::Image).is_err());
    }

    #[test]
    fn pack_surfaces_and_validates_the_manifest() {
        let manifest = manifest::Manifest {
            kind: manifest::PackKind::Mod,
            base: Some("re1".to_string()),
            ..manifest::Manifest::base("demo")
        };
        let mut writer = PackWriter::new();
        writer
            .add(manifest::ENTRY, manifest.render().into_bytes())
            .unwrap();
        let pack = Pack::from_bytes(writer.to_bytes().unwrap()).unwrap();
        assert_eq!(pack.manifest(), Some(&manifest));
        assert!(pack.manifest().unwrap().is_mod());
        assert_eq!(pack.len(), 1);

        let mut writer = PackWriter::new();
        writer
            .add(manifest::ENTRY, b"this is not toml".to_vec())
            .unwrap();
        let err = Pack::from_bytes(writer.to_bytes().unwrap())
            .unwrap_err()
            .to_string();
        assert!(err.contains("invalid manifest.toml"), "{err}");
    }

    #[test]
    fn an_installed_pack_is_found_by_its_manifest_id_in_root_order() {
        let dir =
            std::env::temp_dir().join(format!("arklay-find-installed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (first, second) = (dir.join("local"), dir.join("install"));
        let pack_with_id = |path: &Path, id: &str| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let mut writer = PackWriter::new();
            writer
                .add(
                    manifest::ENTRY,
                    manifest::Manifest::base(id).render().into_bytes(),
                )
                .unwrap();
            writer.write(path).unwrap();
        };
        // The file name does not matter: the manifest's id does.
        pack_with_id(&second.join("games/biohazard.akpak"), "re1");
        pack_with_id(&second.join("games/re2.akpak"), "re2");
        let roots = vec![first.clone(), second.clone()];
        assert_eq!(
            find_installed_in(&roots, "re1"),
            Some(second.join("games/biohazard.akpak"))
        );
        assert_eq!(
            find_installed_in(&roots, "RE2"),
            Some(second.join("games/re2.akpak")),
            "ids match ignoring case"
        );
        assert_eq!(find_installed_in(&roots, "re3"), None);
        // An earlier root shadows a later one, as in the launcher; a pack
        // with no readable manifest goes by its file stem.
        std::fs::create_dir_all(first.join("games")).unwrap();
        std::fs::write(first.join("games/re1.akpak"), b"not a pack").unwrap();
        assert_eq!(
            find_installed_in(&roots, "re1"),
            Some(first.join("games/re1.akpak"))
        );

        assert!(is_pack_id("re1"));
        assert!(is_pack_id("biorand-123456"));
        assert!(!is_pack_id("re1.akpak"));
        assert!(!is_pack_id("games/re1"));
        assert!(!is_pack_id(""));
        // An existing path wins over an id, and a path is never looked up.
        let existing = first.join("games/re1.akpak");
        assert_eq!(resolve_game_pack(&existing).unwrap(), existing);
        let missing = dir.join("missing.akpak");
        assert_eq!(resolve_game_pack(&missing).unwrap(), missing);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_manifest_skips_the_payload_and_handles_zstd() {
        let dir = std::env::temp_dir().join(format!("arklay-manifest-read-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("re1.akpak");
        let manifest = manifest::Manifest {
            convert_version: Some(7),
            ..manifest::Manifest::base("re1")
        };
        let mut writer = PackWriter::new();
        writer
            .add(manifest::ENTRY, manifest.render().into_bytes())
            .unwrap();
        writer.add("room/1000.rdt", vec![0x5a; 64 * 1024]).unwrap();
        writer.compress_entries(2, |_| false).unwrap();
        writer.write(&path).unwrap();

        assert_eq!(read_manifest(&path).unwrap(), Some(manifest.clone()));

        let mut plain = PackWriter::new();
        plain
            .add(manifest::ENTRY, manifest.render().into_bytes())
            .unwrap();
        plain.write(&dir.join("plain.akpak")).unwrap();
        assert_eq!(
            read_manifest(&dir.join("plain.akpak")).unwrap(),
            Some(manifest)
        );

        let mut empty = PackWriter::new();
        empty.add("a.txt", b"x".to_vec()).unwrap();
        empty.write(&dir.join("empty.akpak")).unwrap();
        assert!(read_manifest(&dir.join("empty.akpak")).unwrap().is_none());

        let err = read_manifest(&dir.join("missing.akpak"))
            .unwrap_err()
            .to_string();
        assert!(err.contains("failed to read pack"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn identical_entries_share_one_blob() {
        let mut writer = PackWriter::new();
        writer.add("b.txt", vec![0xDE, 0xAD]).unwrap();
        writer.add("a.bin", vec![0x01, 0x02, 0x03]).unwrap();
        writer.add("c.txt", vec![0xDE, 0xAD]).unwrap();
        assert_eq!(writer.shared(), (1, 2));

        let mut expected = Vec::new();
        expected.extend_from_slice(b"APAK");
        expected.extend_from_slice(&VERSION.to_le_bytes());
        expected.extend_from_slice(&3u32.to_le_bytes());
        // Entry 0 (a.bin): path at 106, data at 124, length 3.
        expected.extend_from_slice(&106u64.to_le_bytes());
        expected.extend_from_slice(&124u64.to_le_bytes());
        expected.extend_from_slice(&3u64.to_le_bytes());
        expected.extend_from_slice(&[0; 8]);
        // Entry 1 (b.txt): path at 112, data at 127, length 2.
        expected.extend_from_slice(&112u64.to_le_bytes());
        expected.extend_from_slice(&127u64.to_le_bytes());
        expected.extend_from_slice(&2u64.to_le_bytes());
        expected.extend_from_slice(&[0; 8]);
        // Entry 2 (c.txt): path at 118, sharing b.txt's data at 127.
        expected.extend_from_slice(&118u64.to_le_bytes());
        expected.extend_from_slice(&127u64.to_le_bytes());
        expected.extend_from_slice(&2u64.to_le_bytes());
        expected.extend_from_slice(&[0; 8]);
        expected.extend_from_slice(b"a.bin\0b.txt\0c.txt\0");
        expected.extend_from_slice(&[0x01, 0x02, 0x03, 0xDE, 0xAD]);

        let bytes = writer.to_bytes().unwrap();
        assert_eq!(bytes, expected);
        assert_eq!(writer.pack_size().unwrap(), bytes.len());

        let pack = Pack::from_bytes(bytes).unwrap();
        assert_eq!(pack.len(), 3);
        assert_eq!(&*pack.read("a.bin").unwrap(), &[0x01, 0x02, 0x03]);
        assert_eq!(&*pack.read("b.txt").unwrap(), &[0xDE, 0xAD]);
        assert_eq!(&*pack.read("c.txt").unwrap(), &[0xDE, 0xAD]);
        let sizes: Vec<usize> = pack.entries().map(|entry| entry.size()).collect();
        assert_eq!(sizes, [3, 2, 2]);
    }

    #[test]
    fn shared_blobs_belong_to_the_first_entry_in_pack_order() {
        // Added in reverse order, the blob still lands at the entry that
        // sorts first, so insertion order cannot change the bytes.
        let data = vec![4u8; 100];
        let mut forward = PackWriter::new();
        let mut reverse = PackWriter::new();
        let paths = [
            "room/1000/cut/00.bmp",
            "room/1001/cut/00.bmp",
            "room/6000/cut/00.bmp",
        ];
        for path in paths {
            forward.add(path, data.clone()).unwrap();
        }
        for path in paths.iter().rev() {
            reverse.add(path, data.clone()).unwrap();
        }
        let bytes = forward.to_bytes().unwrap();
        assert_eq!(reverse.to_bytes().unwrap(), bytes);
        assert_eq!(forward.shared(), (2, 200));

        let data_start =
            HEADER_LEN + 3 * ENTRY_LEN + paths.iter().map(|path| path.len() + 1).sum::<usize>();
        assert_eq!(bytes.len(), data_start + data.len());
        for index in 0..3 {
            let toc = &bytes[HEADER_LEN + index * ENTRY_LEN..];
            assert_eq!(read_u64(toc, 8).unwrap(), data_start as u64);
        }
    }

    #[test]
    fn compressed_entries_share_and_raw_copies_stay_apart() {
        let rdt = vec![7u8; 64 * 1024];
        let mut writer = PackWriter::new();
        writer.add("room/1000/room.rdt", rdt.clone()).unwrap();
        writer.add("room/1001/room.rdt", rdt.clone()).unwrap();
        // The same plain bytes kept raw store differently, so they do not
        // share the zstd frame.
        writer.add("room/1002/room.avi", rdt.clone()).unwrap();
        writer
            .compress_entries(2, |path| path.ends_with(".avi"))
            .unwrap();
        let frame_len = writer.entries().next().unwrap().stored_len();
        assert_eq!(writer.shared(), (1, frame_len));

        let bytes = writer.to_bytes().unwrap();
        assert_eq!(writer.pack_size().unwrap(), bytes.len());
        let first = &bytes[HEADER_LEN..];
        let second = &bytes[HEADER_LEN + ENTRY_LEN..];
        assert_eq!(read_u64(first, 8).unwrap(), read_u64(second, 8).unwrap());
        assert_eq!(second[24], 1);

        let pack = Pack::from_bytes(bytes).unwrap();
        for path in [
            "room/1000/room.rdt",
            "room/1001/room.rdt",
            "room/1002/room.avi",
        ] {
            assert_eq!(*pack.read(path).unwrap(), *rdt, "{path}");
        }
    }

    #[test]
    fn adding_after_sizing_recomputes_sharing() {
        let mut writer = PackWriter::new();
        writer.add("a.bin", vec![1; 10]).unwrap();
        writer.add("b.bin", vec![2; 10]).unwrap();
        assert_eq!(writer.shared(), (0, 0));
        writer.add("c.bin", vec![1; 10]).unwrap();
        assert_eq!(writer.shared(), (1, 10));
        let bytes = writer.to_bytes().unwrap();
        assert_eq!(writer.pack_size().unwrap(), bytes.len());
        let pack = Pack::from_bytes(bytes).unwrap();
        assert_eq!(&*pack.read("c.bin").unwrap(), &[1; 10]);
    }

    #[test]
    fn a_streamed_pack_shares_blobs_like_the_in_memory_writer() {
        let dir = TempDir::new("stream-shared");
        let cut: Vec<u8> = (0..=255u8).cycle().take(4_096).collect();
        let entries: Vec<(String, Vec<u8>)> = vec![
            ("room/1001/cut/00.bmp".into(), cut.clone()),
            ("room/1000/cut/00.bmp".into(), cut.clone()),
            ("room/1000/movie.avi".into(), cut.clone()),
            ("room/1001/movie.avi".into(), cut.clone()),
            ("room/1000/room.rdt".into(), vec![3u8; 1_000]),
            ("a.bin".into(), Vec::new()),
            ("b.bin".into(), Vec::new()),
        ];
        let expected = in_memory_pack(&entries);
        let unshared = HEADER_LEN
            + entries.len() * ENTRY_LEN
            + entries
                .iter()
                .map(|(path, data)| path.len() + 1 + data.len())
                .sum::<usize>();
        assert!(expected.len() < unshared - 2 * cut.len());
        for jobs in [1, 4] {
            let out = dir.join(&format!("out-{jobs}.akpak"));
            stream(&out, &entries, jobs).unwrap();
            assert_eq!(std::fs::read(&out).unwrap(), expected, "jobs {jobs}");
        }
        let pack = Pack::open(&dir.join("out-1.akpak")).unwrap();
        for (path, data) in &entries {
            assert_eq!(*pack.read(path).unwrap(), **data, "{path}");
        }
    }

    #[test]
    fn layered_packs_read_shared_blobs() {
        let dir = TempDir::new("shared-layer");
        let base = dir.join("base.akpak");
        let mod_a = dir.join("mod.akpak");

        let cut = vec![2u8; 16 * 1024];
        let mut writer = PackWriter::new();
        writer.add("room/1000/cut/00.bmp", cut.clone()).unwrap();
        writer.add("room/1001/cut/00.bmp", cut.clone()).unwrap();
        writer
            .add("room/1000/room.rdt", vec![1u8; 32 * 1024])
            .unwrap();
        writer.compress_entries(2, |_| false).unwrap();
        writer.write(&base).unwrap();

        // The mod overrides one sharer and shares a blob of its own.
        let layer_bytes = vec![9u8; 8 * 1024];
        let mut writer = PackWriter::new();
        writer
            .add(manifest::ENTRY, mod_manifest("mod", "base", 0))
            .unwrap();
        writer
            .add("room/1000/cut/00.bmp", layer_bytes.clone())
            .unwrap();
        writer
            .add("room/1000/room.rdt", layer_bytes.clone())
            .unwrap();
        writer
            .compress_entries(1, |path| path == manifest::ENTRY)
            .unwrap();
        assert_eq!(writer.shared().0, 1);
        writer.write(&mod_a).unwrap();

        let layered = Pack::open_layered(&base, &[mod_a]).unwrap();
        assert_eq!(
            &*layered.read("room/1000/cut/00.bmp").unwrap(),
            layer_bytes.as_slice()
        );
        assert_eq!(
            &*layered.read("room/1000/room.rdt").unwrap(),
            layer_bytes.as_slice()
        );
        assert_eq!(
            &*layered.read("room/1001/cut/00.bmp").unwrap(),
            cut.as_slice()
        );
    }

    #[test]
    fn compressing_recomputes_sharing() {
        let rdt = vec![7u8; 64 * 1024];
        let mut writer = PackWriter::new();
        writer.add("room/1000/room.rdt", rdt.clone()).unwrap();
        writer.add("room/1001/room.rdt", rdt.clone()).unwrap();
        assert_eq!(writer.shared(), (1, rdt.len()));
        // Compressing only one copy leaves the two stored blobs different.
        writer
            .compress_entries(1, |path| path.starts_with("room/1001/"))
            .unwrap();
        assert_eq!(writer.shared(), (0, 0));
        assert!(writer.entries().all(|entry| entry.shared_with().is_none()));
        let bytes = writer.to_bytes().unwrap();
        assert_eq!(writer.pack_size().unwrap(), bytes.len());
        let pack = Pack::from_bytes(bytes).unwrap();
        assert_eq!(*pack.read("room/1000/room.rdt").unwrap(), *rdt);
        assert_eq!(*pack.read("room/1001/room.rdt").unwrap(), *rdt);
    }

    #[test]
    fn written_entries_name_the_blob_they_share() {
        let mut writer = PackWriter::new();
        writer.add("room/1001/cut/00.bmp", vec![4; 10]).unwrap();
        writer.add("room/1000/cut/00.bmp", vec![4; 10]).unwrap();
        let shared: Vec<Option<&str>> = writer.entries().map(|entry| entry.shared_with()).collect();
        assert_eq!(shared, [Some("room/1000/cut/00.bmp"), None]);
    }

    #[test]
    fn reader_accepts_coinciding_and_overlapping_ranges() {
        let mut bytes = multi_entry_pack(&[("a.bin", b"head"), ("b.bin", b"tail")]);
        let data_start = HEADER_LEN + 2 * ENTRY_LEN + "a.bin\0b.bin\0".len();
        // a.bin points forward at b.bin's blob; b.bin straddles both blobs.
        write_u64(&mut bytes, HEADER_LEN + 8, data_start as u64 + 4);
        write_u64(
            &mut bytes,
            HEADER_LEN + ENTRY_LEN + 8,
            data_start as u64 + 2,
        );
        let pack = Pack::from_bytes(bytes).unwrap();
        assert_eq!(&*pack.read("a.bin").unwrap(), b"tail");
        assert_eq!(&*pack.read("b.bin").unwrap(), b"adta");
    }

    #[test]
    fn a_streamed_sharer_arriving_early_still_shares() {
        // The owner is slow to compress and tiny entries sit between it and
        // its sharer, so with several workers later positions usually reach
        // the writer first and wait their turn.
        let dir = TempDir::new("stream-shared-early");
        let big: Vec<u8> = (0..4u32 << 20)
            .map(|byte| (byte.wrapping_mul(2_654_435_761) >> 29) as u8)
            .collect();
        let mut entries: Vec<(String, Vec<u8>)> = vec![("a/big.bin".into(), big.clone())];
        for index in 0..16 {
            entries.push((format!("b/{index:02}.bin"), vec![index as u8; 64]));
        }
        entries.push(("c/big.bin".into(), big));
        let expected = in_memory_pack(&entries);
        let out = dir.join("out.akpak");
        stream(&out, &entries, 8).unwrap();
        assert_eq!(std::fs::read(&out).unwrap(), expected);
        let pack = Pack::open(&out).unwrap();
        for (path, data) in &entries {
            assert_eq!(*pack.read(path).unwrap(), **data, "{path}");
        }
    }
}
