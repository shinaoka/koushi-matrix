//! Narrow HMAC-verified reader for Tantivy segment membership metadata (#2770).
//!
//! Reads only `meta.json`, `.del`, `.fast`, and the `original_event_id` slices
//! of `.term`/`.idx` for changed or new segments. Never constructs a full-text
//! `IndexReader`, never opens `.pos`, `.store`, or `.fieldnorm`, and preserves
//! full-file HMAC-SHA256 + per-4KB block-hash integrity verification matching
//! `EncryptedMmapDirectory` / `RangedComponent`.

use std::{
    fmt, io,
    ops::Range,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use aes::{
    Aes256,
    cipher::{KeyIvInit, StreamCipher, StreamCipherSeek},
};
use hkdf::Hkdf;
use hmac::{Hmac, KeyInit, Mac};
use pbkdf2::pbkdf2;
use sha2::{Digest, Sha256, Sha512};
use tantivy::{
    DocId, DocSet, HasLen, Index, IndexMeta, SegmentReader, TERMINATED,
    directory::{
        Directory, DirectoryLock, FileHandle, FileSlice, Lock, MmapDirectory, OwnedBytes,
        RamDirectory, WatchCallback, WatchHandle, WritePtr,
        error::{DeleteError, LockError, OpenReadError, OpenWriteError},
    },
    fastfield::AliveBitSet,
    schema::IndexRecordOption,
};
use zeroize::Zeroizing;

type Aes256Ctr = ctr::Ctr128BE<Aes256>;

const KEYFILE: &str = "seshat-index.key";
const VERSION: u8 = 1;
const IV_SIZE: usize = 16;
const SALT_SIZE: usize = 16;
const KEY_SIZE: usize = 32;
const MAC_LENGTH: usize = 32;
const RANGED_THRESHOLD_BYTES: usize = 1024 * 1024;
const INTEGRITY_BLOCK_BYTES: usize = 4096;
const MEMBERSHIP_HKDF_INFO: &[u8] = b"koushi-search-membership-v1";

fn empty_positions_for_field(field: tantivy::schema::Field) -> Vec<u8> {
    let ram = RamDirectory::create();
    let writer = ram.open_write(Path::new("pos")).expect("ram open_write");
    let mut composite = tantivy::directory::CompositeWrite::wrap(writer);
    let _ = composite.for_field(field);
    composite.close().expect("empty pos close");
    let body = ram.atomic_read(Path::new("pos")).expect("ram atomic_read");
    with_tantivy_footer(&body)
}
const TANTIVY_FOOTER_MAGIC: u32 = 1337;

fn with_tantivy_footer(body: &[u8]) -> Vec<u8> {
    let footer = tantivy::directory::footer::Footer {
        version: tantivy::version().clone(),
        crc: 0,
    };
    let footer_json = serde_json::to_vec(&footer).expect("tantivy Footer serializes");
    let mut out = Vec::with_capacity(body.len() + footer_json.len() + 8);
    out.extend_from_slice(body);
    out.extend_from_slice(&footer_json);
    out.extend_from_slice(&(footer_json.len() as u32).to_le_bytes());
    out.extend_from_slice(&TANTIVY_FOOTER_MAGIC.to_le_bytes());
    out
}

/// Keys derived from a room's `seshat-index.key`. Zeroized on drop.
#[derive(Clone)]
pub(super) struct RoomCryptoKeys {
    pub(super) tantivy_enc_key: Zeroizing<[u8; KEY_SIZE]>,
    pub(super) tantivy_mac_key: Zeroizing<[u8; KEY_SIZE]>,
    pub(super) membership_aead_key: Zeroizing<[u8; KEY_SIZE]>,
    pub(super) membership_hash_key: Zeroizing<[u8; KEY_SIZE]>,
}

/// Protection mode for a room's on-disk Tantivy index.
#[derive(Clone)]
pub(super) enum RoomProtection {
    Encrypted(Arc<RoomCryptoKeys>),
    Unencrypted,
}

/// Summary of one committed Tantivy segment from `meta.json`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct CommittedSegmentInfo {
    pub(super) segment_id: String,
    pub(super) max_doc: u32,
    pub(super) del_opstamp: Option<u64>,
    pub(super) num_deleted_docs: u32,
}

/// Parsed `meta.json` needed for incremental segment syncing.
pub(super) struct ParsedIndexMeta {
    pub(super) meta_json_plaintext: Arc<Vec<u8>>,
    pub(super) original_event_id_field: tantivy::schema::Field,
    pub(super) segments: Vec<CommittedSegmentInfo>,
}

/// Aggregate I/O counters for one narrow segment sync pass.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct SegmentIoStats {
    pub(super) opened_files: u64,
    pub(super) opened_bytes: u64,
}

#[derive(Default)]
struct SharedIoStats {
    opened_files: AtomicU64,
    opened_bytes: AtomicU64,
}

impl SharedIoStats {
    fn record_file(&self, bytes: usize) {
        self.opened_files.fetch_add(1, Ordering::Relaxed);
        self.opened_bytes.fetch_add(bytes as u64, Ordering::Relaxed);
    }

    fn record_bytes(&self, bytes: usize) {
        self.opened_bytes.fetch_add(bytes as u64, Ordering::Relaxed);
    }

    fn snapshot(&self) -> SegmentIoStats {
        SegmentIoStats {
            opened_files: self.opened_files.load(Ordering::Relaxed),
            opened_bytes: self.opened_bytes.load(Ordering::Relaxed),
        }
    }
}

/// Read `seshat-index.key` raw bytes if present.
pub(super) fn read_keyfile_bytes(room_dir: &Path) -> io::Result<Option<Vec<u8>>> {
    let path = room_dir.join(KEYFILE);
    match std::fs::read(&path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

/// Unlock `seshat-index.key` using `passphrase` and expand both Tantivy's keys
/// and dedicated membership-store keys.
pub(super) fn unlock_room_keys(
    keyfile_bytes: &[u8],
    passphrase: &str,
) -> io::Result<RoomCryptoKeys> {
    if passphrase.is_empty() {
        return Err(io::Error::other("empty passphrase"));
    }
    let header_len = 1 + IV_SIZE + SALT_SIZE + 4 + MAC_LENGTH;
    if keyfile_bytes.len() < header_len + KEY_SIZE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "truncated index keyfile",
        ));
    }
    let version = keyfile_bytes[0];
    if version != VERSION {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unsupported index keyfile version",
        ));
    }
    let iv = &keyfile_bytes[1..1 + IV_SIZE];
    let salt_start = 1 + IV_SIZE;
    let salt = &keyfile_bytes[salt_start..salt_start + SALT_SIZE];
    let count_start = salt_start + SALT_SIZE;
    let pbkdf_count = u32::from_be_bytes(
        keyfile_bytes[count_start..count_start + 4]
            .try_into()
            .expect("4-byte count"),
    );
    if pbkdf_count == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "zero pbkdf count",
        ));
    }
    let mac_start = count_start + 4;
    let expected_mac = &keyfile_bytes[mac_start..mac_start + MAC_LENGTH];
    let encrypted_key = &keyfile_bytes[header_len..header_len + KEY_SIZE];

    let mut pbkdf_result = Zeroizing::new([0u8; KEY_SIZE * 2]);
    pbkdf2::<Hmac<Sha512>>(passphrase.as_bytes(), salt, pbkdf_count, &mut *pbkdf_result)
        .map_err(|_| io::Error::other("pbkdf2 key derivation failed"))?;
    let (derived_enc, derived_mac) = pbkdf_result.split_at(KEY_SIZE);

    let mut mac =
        Hmac::<Sha256>::new_from_slice(derived_mac).map_err(|_| io::Error::other("hmac init"))?;
    mac.update(&[version]);
    mac.update(iv);
    mac.update(salt);
    mac.update(encrypted_key);
    mac.verify_slice(expected_mac)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid keyfile MAC"))?;

    let mut store_key = Zeroizing::new([0u8; KEY_SIZE]);
    store_key.copy_from_slice(encrypted_key);
    let mut decryptor =
        Aes256Ctr::new_from_slices(derived_enc, iv).map_err(|_| io::Error::other("cipher init"))?;
    decryptor
        .try_apply_keystream(&mut *store_key)
        .map_err(|_| io::Error::other("keyfile decrypt"))?;

    let hkdf = Hkdf::<Sha512>::new(None, &*store_key);
    let mut tantivy_expanded = Zeroizing::new([0u8; KEY_SIZE * 2]);
    hkdf.expand(&[], &mut *tantivy_expanded)
        .map_err(|_| io::Error::other("tantivy hkdf expand"))?;
    let mut tantivy_enc_key = Zeroizing::new([0u8; KEY_SIZE]);
    let mut tantivy_mac_key = Zeroizing::new([0u8; KEY_SIZE]);
    tantivy_enc_key.copy_from_slice(&tantivy_expanded[..KEY_SIZE]);
    tantivy_mac_key.copy_from_slice(&tantivy_expanded[KEY_SIZE..]);

    let mut membership_expanded = Zeroizing::new([0u8; KEY_SIZE * 2]);
    hkdf.expand(MEMBERSHIP_HKDF_INFO, &mut *membership_expanded)
        .map_err(|_| io::Error::other("membership hkdf expand"))?;
    let mut membership_aead_key = Zeroizing::new([0u8; KEY_SIZE]);
    let mut membership_hash_key = Zeroizing::new([0u8; KEY_SIZE]);
    membership_aead_key.copy_from_slice(&membership_expanded[..KEY_SIZE]);
    membership_hash_key.copy_from_slice(&membership_expanded[KEY_SIZE..]);

    Ok(RoomCryptoKeys {
        tantivy_enc_key,
        tantivy_mac_key,
        membership_aead_key,
        membership_hash_key,
    })
}

/// Decrypt and authenticate a Tantivy encrypted component (`iv || ciphertext || mac`).
pub(super) fn decrypt_component(data: &[u8], keys: &RoomCryptoKeys) -> io::Result<Vec<u8>> {
    if data.len() < IV_SIZE + MAC_LENGTH {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "truncated encrypted component",
        ));
    }
    let iv = &data[..IV_SIZE];
    let end = data.len() - MAC_LENGTH;
    let ciphertext = &data[IV_SIZE..end];
    let expected_mac = &data[end..];

    let mut mac = Hmac::<Sha256>::new_from_slice(&*keys.tantivy_mac_key)
        .map_err(|_| io::Error::other("hmac init"))?;
    mac.update(ciphertext);
    mac.verify_slice(expected_mac)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid component MAC"))?;

    let mut plaintext = ciphertext.to_vec();
    let mut cipher = Aes256Ctr::new_from_slices(&*keys.tantivy_enc_key, iv)
        .map_err(|_| io::Error::other("cipher init"))?;
    cipher
        .try_apply_keystream(&mut plaintext)
        .map_err(|_| io::Error::other("component decrypt"))?;
    Ok(plaintext)
}

/// Authenticate (if encrypted) and parse `meta.json` into committed segment metadata.
pub(super) fn parse_meta_json(
    raw_meta: &[u8],
    protection: &RoomProtection,
) -> io::Result<(ParsedIndexMeta, SegmentIoStats)> {
    let plaintext = match protection {
        RoomProtection::Encrypted(keys) => decrypt_component(raw_meta, keys)?,
        RoomProtection::Unencrypted => raw_meta.to_vec(),
    };
    let stats = SegmentIoStats {
        opened_files: 1,
        opened_bytes: plaintext.len() as u64,
    };
    let ram = RamDirectory::create();
    ram.atomic_write(Path::new("meta.json"), &plaintext)?;
    let index = Index::open(ram).map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    let index_meta: IndexMeta = index
        .load_metas()
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;

    // Verify expected RoomMessageSchema fields exist.
    let event_id_field = index_meta
        .schema
        .get_field("event_id")
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "missing event_id field"))?;
    if !index_meta.schema.get_field_entry(event_id_field).is_fast() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "event_id field is not fast",
        ));
    }
    let original_event_id_field =
        index_meta
            .schema
            .get_field("original_event_id")
            .map_err(|_| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "missing original_event_id field",
                )
            })?;

    let segments = index_meta
        .segments
        .iter()
        .map(|seg| CommittedSegmentInfo {
            segment_id: seg.id().uuid_string(),
            max_doc: seg.max_doc(),
            del_opstamp: seg.delete_opstamp(),
            num_deleted_docs: seg.num_deleted_docs(),
        })
        .collect();

    Ok((
        ParsedIndexMeta {
            meta_json_plaintext: Arc::new(plaintext),
            original_event_id_field,
            segments,
        },
        stats,
    ))
}

/// Read only `<segment_id>.<del_opstamp>.del` and return every deleted `DocId`.
pub(super) fn read_deleted_doc_ids(
    room_dir: &Path,
    segment: &CommittedSegmentInfo,
    protection: &RoomProtection,
) -> io::Result<(Vec<DocId>, SegmentIoStats)> {
    let Some(del_opstamp) = segment.del_opstamp else {
        return Ok((Vec::new(), SegmentIoStats::default()));
    };
    let del_path = room_dir.join(format!("{}.{del_opstamp}.del", segment.segment_id));
    let raw = std::fs::read(&del_path)?;
    let plaintext = match protection {
        RoomProtection::Encrypted(keys) => decrypt_component(&raw, keys)?,
        RoomProtection::Unencrypted => raw,
    };
    let stats = SegmentIoStats {
        opened_files: 1,
        opened_bytes: plaintext.len() as u64,
    };
    // The direct read bypasses ManagedDirectory::open_read. Remove the
    // variable-length Tantivy footer after authenticating the whole file.
    // Footer::extract_footer reads two trailing u32s even for a 4..7 byte file.
    if plaintext.len() < 8 {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "truncated deletion footer",
        ));
    }
    let (footer, body) =
        tantivy::directory::footer::Footer::extract_footer(FileSlice::from(plaintext))?;
    footer.is_compatible().map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "incompatible deletion component",
        )
    })?;

    // AliveBitSet::open assumes a u32 limit followed by one u64 per 64
    // documents. Check both before calling its infallible parser.
    let bytes = body.read_bytes()?;
    let expected_len = 4 + (segment.max_doc as usize).div_ceil(64) * 8;
    if bytes.len() != expected_len
        || !bytes.as_slice().starts_with(&segment.max_doc.to_le_bytes())
        || segment.num_deleted_docs > segment.max_doc
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid deletion bitset layout",
        ));
    }
    let alive = AliveBitSet::open(bytes);
    let expected_alive = (segment.max_doc - segment.num_deleted_docs) as usize;
    if alive.num_alive_docs() != expected_alive {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "alive bitset count does not match segment metadata",
        ));
    }
    let expected_deleted = segment.num_deleted_docs as usize;
    let mut deleted = Vec::with_capacity(expected_deleted.min(segment.max_doc as usize));
    for doc_id in 0..segment.max_doc {
        if alive.is_deleted(doc_id) {
            deleted.push(doc_id);
            if deleted.len() == expected_deleted {
                break;
            }
        }
    }
    Ok((deleted, stats))
}

/// Stream every alive `(doc_id, event_id, original_event_id)` in one Tantivy
/// segment without opening `.pos`, `.store`, or `.fieldnorm` and without
/// building a full `IndexReader`.
pub(super) fn stream_segment_membership<E>(
    room_dir: &Path,
    meta_json_plaintext: Arc<Vec<u8>>,
    orig_field_id: tantivy::schema::Field,
    segment_id: &str,
    protection: &RoomProtection,
    mut on_doc: impl FnMut(DocId, &str, &str) -> Result<(), E>,
) -> Result<(u32, SegmentIoStats), SegmentReadError<E>> {
    let io_stats = Arc::new(SharedIoStats::default());
    let mmap_dir = MmapDirectory::open(room_dir)
        .map_err(|err| SegmentReadError::Io(io::Error::other(err.to_string())))?;
    let empty_fieldnorm = {
        let ram = RamDirectory::create();
        let writer = ram.open_write(Path::new("fn")).expect("ram open_write");
        tantivy::directory::CompositeWrite::wrap(writer)
            .close()
            .expect("empty composite close");
        let body = ram.atomic_read(Path::new("fn")).expect("ram atomic_read");
        with_tantivy_footer(&body)
    };
    let narrow_dir = NarrowSegmentDirectory {
        mmap_dir,
        meta_json: meta_json_plaintext,
        empty_pos: Arc::new(empty_positions_for_field(orig_field_id)),
        empty_fieldnorm: Arc::new(empty_fieldnorm),
        protection: protection.clone(),
        io_stats: io_stats.clone(),
    };

    let index = Index::open(narrow_dir)
        .map_err(|err| SegmentReadError::Io(io::Error::other(format!("Index::open: {err}"))))?;
    let segments = index.searchable_segments().map_err(|err| {
        SegmentReadError::Io(io::Error::other(format!("searchable_segments: {err}")))
    })?;
    let Some(segment) = segments
        .into_iter()
        .find(|seg| seg.id().uuid_string() == segment_id)
    else {
        return Err(SegmentReadError::Io(io::Error::new(
            io::ErrorKind::NotFound,
            "segment not in meta",
        )));
    };

    let reader = SegmentReader::open(&segment).map_err(|err| {
        SegmentReadError::Io(io::Error::other(format!("SegmentReader::open: {err}")))
    })?;
    let event_id_col = reader
        .fast_fields()
        .str("event_id")
        .map_err(|err| SegmentReadError::Io(io::Error::other(format!("fast_fields: {err}"))))?
        .ok_or_else(|| {
            SegmentReadError::Io(io::Error::new(
                io::ErrorKind::InvalidData,
                "missing event_id fast column",
            ))
        })?;
    let orig_field = reader
        .schema()
        .get_field("original_event_id")
        .map_err(|err| SegmentReadError::Io(io::Error::other(format!("get_field: {err}"))))?;
    let orig_inv = reader
        .inverted_index(orig_field)
        .map_err(|err| SegmentReadError::Io(io::Error::other(format!("inverted_index: {err}"))))?;
    let alive = reader.alive_bitset();

    let mut terms = orig_inv
        .terms()
        .stream()
        .map_err(|err| SegmentReadError::Io(io::Error::other(err.to_string())))?;
    let mut event_id_buf = String::new();
    let mut seen_alive = 0u32;

    while terms.advance() {
        let orig_id = std::str::from_utf8(terms.key()).map_err(|_| {
            SegmentReadError::Io(io::Error::new(
                io::ErrorKind::InvalidData,
                "non-utf8 original_event_id term",
            ))
        })?;
        let mut postings = orig_inv
            .read_postings_from_terminfo(terms.value(), IndexRecordOption::Basic)
            .map_err(SegmentReadError::Io)?;
        while postings.doc() != TERMINATED {
            let doc_id = postings.doc();
            if alive.is_none_or(|a| a.is_alive(doc_id)) {
                let Some(ord) = event_id_col.term_ords(doc_id).next() else {
                    return Err(SegmentReadError::Io(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "document missing event_id fast value",
                    )));
                };
                if !event_id_col
                    .ord_to_str(ord, &mut event_id_buf)
                    .map_err(SegmentReadError::Io)?
                {
                    return Err(SegmentReadError::Io(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "event_id ordinal out of bounds",
                    )));
                }
                on_doc(doc_id, &event_id_buf, orig_id).map_err(SegmentReadError::Callback)?;
                seen_alive = seen_alive.saturating_add(1);
            }
            postings.advance();
        }
    }

    if seen_alive != reader.num_docs() {
        return Err(SegmentReadError::Io(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "segment alive document count mismatch: seen {seen_alive}, expected {}",
                reader.num_docs()
            ),
        )));
    }

    Ok((seen_alive, io_stats.snapshot()))
}

pub(super) enum SegmentReadError<E> {
    Io(io::Error),
    Callback(E),
}

/// Ranged integrity-verified handle for large encrypted `.term`/`.idx` files.
///
/// Mirrors `matrix-sdk-search`'s `RangedComponent`: verifies the full-file
/// HMAC-SHA256 on open while recording per-4KB SHA-256 block hashes so later
/// ranged reads decrypt only the requested field ranges (e.g. `original_event_id`)
/// without trusting unverified mappings.
struct VerifiedRangedHandle {
    ciphertext: OwnedBytes,
    hashes: Vec<[u8; 32]>,
    iv: [u8; IV_SIZE],
    enc_key: Zeroizing<[u8; KEY_SIZE]>,
    io_stats: Arc<SharedIoStats>,
}

impl fmt::Debug for VerifiedRangedHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VerifiedRangedHandle")
            .field("len", &self.len())
            .finish_non_exhaustive()
    }
}

impl VerifiedRangedHandle {
    fn open(
        data: OwnedBytes,
        keys: &RoomCryptoKeys,
        io_stats: Arc<SharedIoStats>,
    ) -> io::Result<Self> {
        if data.len() < IV_SIZE + MAC_LENGTH {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "truncated ranged component",
            ));
        }
        let mut iv = [0u8; IV_SIZE];
        iv.copy_from_slice(&data[..IV_SIZE]);
        let end = data.len() - MAC_LENGTH;
        let ciphertext = data.slice(IV_SIZE..end);
        let mut mac = Hmac::<Sha256>::new_from_slice(&*keys.tantivy_mac_key)
            .map_err(|_| io::Error::other("hmac init"))?;
        let mut hashes = Vec::with_capacity(ciphertext.len().div_ceil(INTEGRITY_BLOCK_BYTES));
        let mut scratch = [0u8; INTEGRITY_BLOCK_BYTES];
        for chunk in ciphertext.chunks(INTEGRITY_BLOCK_BYTES) {
            let buf = &mut scratch[..chunk.len()];
            buf.copy_from_slice(chunk);
            mac.update(buf);
            hashes.push(Sha256::digest(buf).into());
        }
        mac.verify_slice(&data[end..])
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid ranged MAC"))?;
        io_stats.record_file(0);
        Ok(Self {
            ciphertext,
            hashes,
            iv,
            enc_key: keys.tantivy_enc_key.clone(),
            io_stats,
        })
    }
}

impl HasLen for VerifiedRangedHandle {
    fn len(&self) -> usize {
        self.ciphertext.len()
    }
}

#[async_trait::async_trait]
impl FileHandle for VerifiedRangedHandle {
    async fn read_bytes_async(&self, range: Range<usize>) -> io::Result<OwnedBytes> {
        self.read_bytes(range)
    }

    fn read_bytes(&self, range: Range<usize>) -> io::Result<OwnedBytes> {
        if range.start > range.end || range.end > self.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid component range",
            ));
        }
        let mut bytes = Vec::with_capacity(range.len());
        let mut scratch = [0u8; INTEGRITY_BLOCK_BYTES];
        for index in range.start / INTEGRITY_BLOCK_BYTES..range.end.div_ceil(INTEGRITY_BLOCK_BYTES)
        {
            let offset = index * INTEGRITY_BLOCK_BYTES;
            let end = offset.saturating_add(INTEGRITY_BLOCK_BYTES).min(self.len());
            let buf = &mut scratch[..end - offset];
            buf.copy_from_slice(&self.ciphertext[offset..end]);
            if Sha256::digest(&*buf).as_slice() != self.hashes[index] {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "component changed after MAC verification",
                ));
            }
            bytes.extend_from_slice(
                &buf[range.start.saturating_sub(offset)..range.end.min(end) - offset],
            );
        }
        let mut cipher = Aes256Ctr::new_from_slices(&*self.enc_key, &self.iv)
            .map_err(|_| io::Error::other("cipher init"))?;
        cipher
            .try_seek(range.start)
            .map_err(|_| io::Error::other("cipher seek"))?;
        cipher
            .try_apply_keystream(&mut bytes)
            .map_err(|_| io::Error::other("cipher apply"))?;
        self.io_stats.record_bytes(bytes.len());
        Ok(OwnedBytes::new(bytes))
    }
}

/// Read-only `Directory` serving only the components needed to read a single
/// segment's `(doc_id, event_id, original_event_id)` triples.
#[derive(Clone)]
struct NarrowSegmentDirectory {
    mmap_dir: MmapDirectory,
    meta_json: Arc<Vec<u8>>,
    empty_pos: Arc<Vec<u8>>,
    empty_fieldnorm: Arc<Vec<u8>>,
    protection: RoomProtection,
    io_stats: Arc<SharedIoStats>,
}

impl fmt::Debug for NarrowSegmentDirectory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NarrowSegmentDirectory")
            .finish_non_exhaustive()
    }
}

fn open_read_io_err(path: &Path, err: io::Error) -> OpenReadError {
    OpenReadError::wrap_io_error(err, path.to_path_buf())
}

impl Directory for NarrowSegmentDirectory {
    fn get_file_handle(&self, path: &Path) -> Result<Arc<dyn FileHandle>, OpenReadError> {
        self.mmap_dir.get_file_handle(path)
    }

    fn open_read(&self, path: &Path) -> Result<FileSlice, OpenReadError> {
        if path == Path::new("meta.json") {
            return Ok(FileSlice::from((*self.meta_json).clone()));
        }
        match path.extension().and_then(|e| e.to_str()) {
            // Never open or decrypt full-text positions, stored docs, or field norms.
            Some("pos") => return Ok(FileSlice::from((*self.empty_pos).clone())),
            Some("store") => return Ok(FileSlice::from(with_tantivy_footer(&[]))),
            Some("fieldnorm") => return Ok(FileSlice::from((*self.empty_fieldnorm).clone())),
            _ => {}
        }

        let source = self.mmap_dir.open_read(path)?;
        match &self.protection {
            RoomProtection::Unencrypted => {
                self.io_stats.record_file(source.len());
                Ok(source)
            }
            RoomProtection::Encrypted(keys) => {
                let bytes = source
                    .read_bytes()
                    .map_err(|err| open_read_io_err(path, err))?;
                if bytes.len() >= RANGED_THRESHOLD_BYTES
                    && matches!(
                        path.extension().and_then(|e| e.to_str()),
                        Some("idx" | "term")
                    )
                {
                    let handle = VerifiedRangedHandle::open(bytes, keys, self.io_stats.clone())
                        .map_err(|err| open_read_io_err(path, err))?;
                    return Ok(FileSlice::new(Arc::new(handle)));
                }
                let decrypted = decrypt_component(bytes.as_slice(), keys)
                    .map_err(|err| open_read_io_err(path, err))?;
                self.io_stats.record_file(decrypted.len());
                Ok(FileSlice::from(decrypted))
            }
        }
    }

    fn delete(&self, path: &Path) -> Result<(), DeleteError> {
        Err(DeleteError::IoError {
            io_error: Arc::new(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "read-only narrow segment directory",
            )),
            filepath: path.to_path_buf(),
        })
    }

    fn exists(&self, path: &Path) -> Result<bool, OpenReadError> {
        if path == Path::new("meta.json") {
            return Ok(true);
        }
        self.mmap_dir.exists(path)
    }

    fn open_write(&self, path: &Path) -> Result<WritePtr, OpenWriteError> {
        Err(OpenWriteError::wrap_io_error(
            io::Error::new(
                io::ErrorKind::PermissionDenied,
                "read-only narrow segment directory",
            ),
            path.to_path_buf(),
        ))
    }

    fn atomic_read(&self, path: &Path) -> Result<Vec<u8>, OpenReadError> {
        if path == Path::new("meta.json") {
            return Ok((*self.meta_json).clone());
        }
        let slice = self.open_read(path)?;
        slice
            .read_bytes()
            .map(|bytes| bytes.as_slice().to_vec())
            .map_err(|err| open_read_io_err(path, err))
    }

    fn atomic_write(&self, _path: &Path, _data: &[u8]) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "read-only narrow segment directory",
        ))
    }

    fn sync_directory(&self) -> io::Result<()> {
        Ok(())
    }

    fn watch(&self, _watch_callback: WatchCallback) -> Result<WatchHandle, tantivy::TantivyError> {
        Ok(WatchHandle::empty())
    }

    fn acquire_lock(&self, _lock: &Lock) -> Result<DirectoryLock, LockError> {
        Err(LockError::IoError(Arc::new(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "read-only narrow segment directory",
        ))))
    }
}
