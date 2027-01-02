//! Snapshots: states of a photo's edit the user saved by name.
//!
//! They are a section of the photo's sidecar, so they go where it goes, and
//! every save of the photo keeps those it finds there. A virtual copy starts
//! with the snapshots of the version it was made from.
//!
//! Each snapshot holds a complete sidecar document, written and read by the
//! same code as the sidecar itself. It is therefore validated and migrated
//! like one, and a snapshot that is damaged or from a newer version fails
//! alone, when it is read, and never costs the edit. An entry that is not a
//! snapshot at all is not listed and stays in the sidecar as it is.
//!
//! The documents stay the text they are in the sidecar until one is needed.
//! Reading, saving and freeing a photo's snapshots therefore costs little,
//! however many mask strokes they hold.
//!
//! Strings of [`SHARED_STRING_BYTES`] or more, in practice the images of masks
//! and retouch patches, are kept once in the section's `shared` table, however
//! many snapshots hold them. The photo's current edit does not share them.
//!
//! The open photo's changes ([`SnapshotChange`]) are applied to the snapshots
//! of the sidecar its save replaces ([`encode_save`]), so snapshots another
//! device added meanwhile are kept.

use super::*;
use serde::Deserializer;
use serde_json::value::{to_raw_value, RawValue};
use serde_json::Value;
use std::collections::BTreeMap;
use std::hash::{BuildHasher, RandomState};
use std::time::SystemTime;

/// The most snapshots a photo has.
pub const MAX_SNAPSHOTS: usize = 100;
/// The most bytes the snapshots take in a sidecar: on every platform half of
/// the largest sidecar Android reads ([`MAX_SIDECAR_BYTES`]), which leaves the
/// other half to the edit wherever the photo goes.
const MAX_SNAPSHOTS_BYTES: u64 = 64 * 1024 * 1024;
/// The length from which a string of a snapshot moves to the shared table,
/// where its place holds [`SHARED_PREFIX`] and its key.
const SHARED_STRING_BYTES: usize = 256;
const SHARED_PREFIX: &str = "shared:";
/// The length of a [`shared_key`].
const SHARED_KEY_BYTES: usize = 16;

/// Names a snapshot for as long as it exists, however it is renamed or
/// updated, also on other devices.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
pub struct SnapshotId(#[serde(with = "super::hex_u64")] u64);

impl SnapshotId {
    /// An id for a new snapshot.
    pub fn random() -> Self {
        // `RandomState` is keyed from the system's randomness; the time tells
        // apart two made with the same keys.
        Self(RandomState::new().hash_one(SystemTime::now()))
    }
}

/// What a list shows of a snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnapshotInfo {
    pub id: SnapshotId,
    pub name: String,
    /// When its edit was saved, in milliseconds since the Unix epoch.
    pub saved_ms: u64,
}

/// A change to the snapshots of the open photo. Making one twice leaves what
/// making it once does, so a save can repeat those of a save before it.
#[derive(Clone, Debug)]
pub enum SnapshotChange {
    /// Adds a snapshot, or replaces the contents of the one with its id. That
    /// one keeps its name, which another device may have changed. One another
    /// device deleted comes back: what it holds was just chosen here.
    Save {
        info: SnapshotInfo,
        edits: Box<EditState>,
    },
    Rename {
        id: SnapshotId,
        name: String,
    },
    Delete(SnapshotId),
}

impl SnapshotChange {
    /// Makes the change in a list of the photo's snapshots.
    pub fn apply_to_list(&self, list: &mut Vec<SnapshotInfo>) {
        match self {
            Self::Save { info, .. } => match list.iter_mut().find(|listed| listed.id == info.id) {
                Some(listed) => listed.saved_ms = info.saved_ms,
                None => list.push(info.clone()),
            },
            Self::Rename { id, name } => {
                if let Some(listed) = list.iter_mut().find(|listed| listed.id == *id) {
                    listed.name.clone_from(name);
                }
            }
            Self::Delete(id) => list.retain(|listed| listed.id != *id),
        }
    }
}

/// Why a snapshot was not saved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SnapshotRefusal {
    /// The photo has [`MAX_SNAPSHOTS`].
    TooMany,
    /// The sidecar has no room for it.
    TooLarge,
    /// Its edit cannot be saved.
    Invalid(String),
}

/// A snapshot a save left out, keeping the one it was to replace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefusedSnapshot {
    pub info: SnapshotInfo,
    pub reason: SnapshotRefusal,
}

/// The snapshots of a photo, oldest first. Clones share them.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(transparent)]
pub struct Snapshots(#[serde(with = "shared_section")] Arc<Section>);

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
struct Section {
    #[serde(default)]
    entries: Vec<Entry>,
    /// The long strings of the entries, by their [`shared_key`].
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    shared: BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(untagged)]
enum Entry {
    Snapshot(StoredSnapshot),
    /// Damaged, or not by CalibRaw.
    Unreadable(Json),
}

impl<'de> Deserialize<'de> for Entry {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let json = Json::deserialize(deserializer)?;
        Ok(match serde_json::from_str(json.text()) {
            Ok(snapshot) => Self::Snapshot(snapshot),
            Err(_) => Self::Unreadable(json),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
struct StoredSnapshot {
    id: SnapshotId,
    name: String,
    saved_ms: u64,
    /// A sidecar document, read only when the snapshot is.
    sidecar: Json,
}

/// A JSON value as its text.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(transparent)]
struct Json(Box<RawValue>);

impl Json {
    fn text(&self) -> &str {
        self.0.get()
    }

    /// The keys of the shared strings it holds. JSON has no need to escape
    /// them; one found elsewhere only keeps a string that is not used.
    fn shared_keys(&self) -> impl Iterator<Item = &str> {
        let text = self.text();
        text.match_indices(SHARED_PREFIX).filter_map(|(start, _)| {
            let start = start + SHARED_PREFIX.len();
            text.get(start..start + SHARED_KEY_BYTES)
        })
    }
}

impl PartialEq for Json {
    fn eq(&self, other: &Self) -> bool {
        self.text() == other.text()
    }
}

/// Reads and writes the section through its `Arc`.
mod shared_section {
    use super::Section;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use std::sync::Arc;

    pub(super) fn serialize<S: Serializer>(
        section: &Arc<Section>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        section.as_ref().serialize(serializer)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Arc<Section>, D::Error> {
        let section = Option::<Section>::deserialize(deserializer)?;
        Ok(Arc::new(section.unwrap_or_default()))
    }
}

impl Snapshots {
    pub fn is_empty(&self) -> bool {
        self.0.entries.is_empty()
    }

    pub fn infos(&self) -> impl Iterator<Item = SnapshotInfo> + '_ {
        self.0.snapshots().map(|snapshot| SnapshotInfo {
            id: snapshot.id,
            name: snapshot.name.clone(),
            saved_ms: snapshot.saved_ms,
        })
    }

    /// About the bytes they take in a sidecar.
    pub(super) fn bytes(&self) -> u64 {
        let entries = self.0.entries.iter().map(|entry| match entry {
            Entry::Snapshot(snapshot) => snapshot.sidecar.text().len() + snapshot.name.len(),
            Entry::Unreadable(json) => json.text().len(),
        });
        let shared = self.0.shared.iter();
        let bytes = entries
            .chain(shared.map(|(key, text)| key.len() + text.len()))
            .sum::<usize>();
        bytes as u64
    }

    /// The edit of the snapshot `id`, migrated to the current layout. Decodes
    /// its images, so it is called off the UI thread.
    pub fn decode(&self, id: SnapshotId) -> Result<EditState, SidecarError> {
        let invalid = |error| SidecarError::Invalid(format!("invalid snapshot: {error}"));
        let snapshot = self
            .0
            .snapshots()
            .find(|snapshot| snapshot.id == id)
            .ok_or_else(|| SidecarError::Invalid("the snapshot no longer exists".to_owned()))?;
        let mut document: Value = serde_json::from_str(snapshot.sidecar.text()).map_err(invalid)?;
        for_each_string(&mut document, &mut |text| {
            let shared = text
                .strip_prefix(SHARED_PREFIX)
                .and_then(|key| self.0.shared.get(key));
            // One that is missing leaves a document that does not decode.
            if let Some(shared) = shared {
                text.clone_from(shared);
            }
        });
        let bytes = serde_json::to_vec(&document).map_err(invalid)?;
        super::decode(&bytes).map(|snapshot| snapshot.edits)
    }

    /// The snapshots after `changes`, and those that could not be saved.
    /// `start` is the photo's, which each snapshot records as a sidecar does.
    fn with_changes<'a>(
        &self,
        changes: impl IntoIterator<Item = &'a SnapshotChange>,
        start: EditFingerprint,
    ) -> (Self, Vec<RefusedSnapshot>) {
        let mut snapshots = self.clone();
        let mut refused = Vec::new();
        for change in changes {
            match change {
                SnapshotChange::Save { info, edits } => {
                    if let Err(reason) = snapshots.save(info, edits, start) {
                        refused.push(RefusedSnapshot {
                            info: info.clone(),
                            reason,
                        });
                    }
                }
                SnapshotChange::Rename { id, name } => {
                    if let Some(snapshot) = Arc::make_mut(&mut snapshots.0).find(*id) {
                        snapshot.name.clone_from(name);
                    }
                }
                SnapshotChange::Delete(id) => {
                    let section = Arc::make_mut(&mut snapshots.0);
                    section.entries.retain(
                        |entry| !matches!(entry, Entry::Snapshot(snapshot) if snapshot.id == *id),
                    );
                    section.drop_unused_strings();
                }
            }
        }
        (snapshots, refused)
    }

    fn save(
        &mut self,
        info: &SnapshotInfo,
        edits: &EditState,
        start: EditFingerprint,
    ) -> Result<(), SnapshotRefusal> {
        let invalid = |error: serde_json::Error| SnapshotRefusal::Invalid(error.to_string());
        let encoded = encode_with_review_and_editing_time(
            edits.clone(),
            PhotoReview::default(),
            0,
            start,
            Self::default(),
        )
        .map_err(|error| match error {
            SidecarError::TooLarge(_) => SnapshotRefusal::TooLarge,
            error => SnapshotRefusal::Invalid(error.to_string()),
        })?;
        let mut document: Value = serde_json::from_slice(&encoded.bytes).map_err(invalid)?;
        // A copy, so a refused snapshot leaves the others as they were.
        let mut section = Section::clone(&self.0);
        section.share_strings(&mut document);
        let sidecar = Json(to_raw_value(&document).map_err(invalid)?);
        let count = section.snapshots().count();
        match section.find(info.id) {
            Some(snapshot) => {
                snapshot.saved_ms = info.saved_ms;
                snapshot.sidecar = sidecar;
            }
            None if count >= MAX_SNAPSHOTS => return Err(SnapshotRefusal::TooMany),
            None => section.entries.push(Entry::Snapshot(StoredSnapshot {
                id: info.id,
                name: info.name.clone(),
                saved_ms: info.saved_ms,
                sidecar,
            })),
        }
        section.drop_unused_strings();
        if serialized_bytes(&section).map_err(invalid)? > MAX_SNAPSHOTS_BYTES {
            return Err(SnapshotRefusal::TooLarge);
        }
        self.0 = Arc::new(section);
        Ok(())
    }
}

impl Section {
    fn snapshots(&self) -> impl Iterator<Item = &StoredSnapshot> {
        self.entries.iter().filter_map(|entry| match entry {
            Entry::Snapshot(snapshot) => Some(snapshot),
            Entry::Unreadable(_) => None,
        })
    }

    fn find(&mut self, id: SnapshotId) -> Option<&mut StoredSnapshot> {
        self.entries.iter_mut().find_map(|entry| match entry {
            Entry::Snapshot(snapshot) if snapshot.id == id => Some(snapshot),
            _ => None,
        })
    }

    /// Moves the long strings of `document` to the shared table.
    fn share_strings(&mut self, document: &mut Value) {
        for_each_string(document, &mut |text| {
            if text.len() < SHARED_STRING_BYTES {
                return;
            }
            let key = shared_key(text);
            let shared = self
                .shared
                .entry(key.clone())
                .or_insert_with(|| text.clone());
            // Of two strings with one key, the second stays where it is.
            if shared == text {
                *text = format!("{SHARED_PREFIX}{key}");
            }
        });
    }

    fn drop_unused_strings(&mut self) {
        let entries = self.entries.iter().map(|entry| match entry {
            Entry::Snapshot(snapshot) => &snapshot.sidecar,
            Entry::Unreadable(json) => json,
        });
        let used = entries.flat_map(Json::shared_keys).collect::<HashSet<_>>();
        self.shared.retain(|key, _| used.contains(key.as_str()));
    }
}

fn shared_key(text: &str) -> String {
    let mut hasher = Fnv1a::new();
    // Hashing a slice never fails.
    let _ = hasher.write_all(text.as_bytes());
    format!("{:016x}", hasher.finish())
}

fn for_each_string(value: &mut Value, visit: &mut impl FnMut(&mut String)) {
    match value {
        Value::String(text) => visit(text),
        Value::Array(items) => items
            .iter_mut()
            .for_each(|item| for_each_string(item, visit)),
        Value::Object(fields) => fields
            .values_mut()
            .for_each(|field| for_each_string(field, visit)),
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}

pub(super) fn serialized_bytes(value: &impl Serialize) -> serde_json::Result<u64> {
    struct Count(u64);
    impl Write for Count {
        fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
            self.0 += buffer.len() as u64;
            Ok(buffer.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut count = Count(0);
    serde_json::to_writer(&mut count, value)?;
    Ok(count.0)
}

/// What a save keeps of the sidecar it replaces.
#[derive(Clone, Debug, Default)]
pub struct ReplacedSidecar {
    pub metadata: SidecarMetadata,
    /// `None` when there is no sidecar.
    pub snapshots: Option<Snapshots>,
    /// Refuse a lossy automatic upgrade before publishing the replacement.
    protect_history: bool,
}

/// Reads what a save keeps of the sidecar `bytes`, without decoding its edits
/// or snapshots.
pub fn decode_replaced_sidecar(bytes: &[u8]) -> Result<ReplacedSidecar, SidecarError> {
    #[derive(Deserialize)]
    struct SnapshotsHeader<'a> {
        schema_version: u32,
        #[serde(borrow)]
        history: Option<&'a serde_json::value::RawValue>,
        #[serde(default)]
        snapshots: Snapshots,
    }
    let metadata = decode_sidecar_metadata(bytes)?;
    let header: SnapshotsHeader =
        serde_json::from_slice(bytes).map_err(|error| SidecarError::Invalid(error.to_string()))?;
    Ok(ReplacedSidecar {
        metadata,
        snapshots: Some(header.snapshots),
        protect_history: migrations::persistent_history::needs_rewrite(
            header.schema_version,
            header.history.is_some(),
        ),
    })
}

/// What a save of the open photo knows beyond its edits.
#[derive(Clone, Debug, Default)]
pub struct OpenPhoto {
    pub known: KnownEdits,
    pub history: Arc<History>,
    /// The snapshots the photo's sidecar held when it was last read or
    /// written for it. They are saved again where the sidecar is gone or
    /// cannot be read.
    pub snapshots: Snapshots,
    /// The changes to make in the sidecar's snapshots, oldest first.
    pub snapshot_changes: Vec<SnapshotChange>,
}

/// A sidecar to save, with what became of the photo's snapshots.
#[derive(Clone, Debug)]
pub struct EncodedSave {
    pub sidecar: EncodedSidecar,
    /// The snapshots it holds.
    pub snapshots: Snapshots,
    pub refused: Vec<RefusedSnapshot>,
}

/// Encodes `edits` to replace the sidecar `replaced`, `None` when it cannot
/// be read, keeping its snapshots with the changes of `open`. A snapshot that
/// cannot be saved is left out instead of failing the save of the edit.
pub fn encode_save(
    edits: &EditState,
    review: PhotoReview,
    editing_time_ms: u64,
    start: SidecarStart,
    replaced: Option<&ReplacedSidecar>,
    open: Option<&OpenPhoto>,
    library_previous: Option<&LoadedSidecar>,
) -> Result<EncodedSave, SidecarError> {
    let library_history = open
        .is_none()
        .then(|| History::after_library_edit(library_previous, edits))
        .transpose()?;
    let history = open
        .map(|open| open.history.as_ref())
        .or(library_history.as_ref());
    let start = start.fingerprint(replaced.and_then(|replaced| replaced.metadata.start))?;
    let encode = |(snapshots, refused): (Snapshots, Vec<RefusedSnapshot>)| {
        let sidecar = encode_document(
            edits.clone(),
            review,
            editing_time_ms,
            start,
            snapshots.clone(),
            history,
        )?;
        if sidecar.history_trimmed && replaced.is_some_and(|old| old.protect_history) {
            return Err(SidecarError::Invalid(
                "cannot upgrade the sidecar without losing history steps".to_owned(),
            ));
        }
        Ok(EncodedSave {
            sidecar,
            snapshots,
            refused,
        })
    };
    let stored = replaced
        .and_then(|replaced| replaced.snapshots.clone())
        .or_else(|| open.map(|open| open.snapshots.clone()))
        .unwrap_or_default();
    let changes = open.map_or(&[][..], |open| &open.snapshot_changes);
    let (added, others): (Vec<_>, Vec<_>) = changes
        .iter()
        .partition(|change| matches!(change, SnapshotChange::Save { .. }));
    match encode(stored.with_changes(changes, start)) {
        // The edit needs the room the new snapshots would take.
        Err(SidecarError::TooLarge(_)) if !added.is_empty() => {
            let (snapshots, _) = stored.with_changes(others, start);
            let refused = added
                .into_iter()
                .filter_map(|change| match change {
                    SnapshotChange::Save { info, .. } => Some(RefusedSnapshot {
                        info: info.clone(),
                        reason: SnapshotRefusal::TooLarge,
                    }),
                    _ => None,
                })
                .collect();
            encode((snapshots, refused))
        }
        result => result,
    }
}
