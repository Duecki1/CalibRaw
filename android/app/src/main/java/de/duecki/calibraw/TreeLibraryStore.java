package de.duecki.calibraw;

import android.app.Activity;
import android.content.ContentResolver;
import android.database.Cursor;
import android.net.Uri;
import android.os.ParcelFileDescriptor;
import android.provider.DocumentsContract;
import android.util.Log;

import java.io.File;
import java.io.FileInputStream;
import java.io.FileNotFoundException;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.io.SyncFailedException;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.util.ArrayList;
import java.util.Collections;
import java.util.HashMap;
import java.util.HashSet;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.Set;
import java.util.function.UnaryOperator;

/**
 * A folder the user linked through the Storage Access Framework. Photos are worked on where they
 * are, so what is saved here reaches other devices that sync the folder.
 *
 * Photos are named by {@code calibraw-tree://{key}/{folder path}/{name}} instead of the provider's
 * document URI: a document URI does not reliably give its parent, which finding the sidecar needs,
 * and a provider may change a document's ID when it is renamed.
 *
 * The Storage Access Framework has no atomic replace, so a saved file is written beside its
 * destination, the old file moves aside, and the new one takes its name. A crash between the two
 * renames leaves the old sidecar under {@link AndroidStorageContract#linkedSwapOldName}, which the
 * next read restores.
 *
 * A provider without rename leaves only writing over the old file. The new one then stays beside it
 * under {@link AndroidStorageContract#linkedSwapPartName} until the folder is seen to hold it. An
 * interrupted write leaves the first part of that file under the name, which tells it from an older
 * version or one sync brought, and the next read, save or cleanup completes it.
 */
final class TreeLibraryStore implements LibraryStore {
    static final String SCHEME = "calibraw-tree";

    private static final String LOG_TAG = "CalibRaw";
    private static final String MIME_UNKNOWN = "application/octet-stream";
    private static final String MIRROR_DIRECTORY = "linked-companions";
    private static final String[] COLUMNS = {
            DocumentsContract.Document.COLUMN_DOCUMENT_ID,
            DocumentsContract.Document.COLUMN_DISPLAY_NAME,
            DocumentsContract.Document.COLUMN_MIME_TYPE,
            DocumentsContract.Document.COLUMN_SIZE,
            DocumentsContract.Document.COLUMN_LAST_MODIFIED,
            DocumentsContract.Document.COLUMN_FLAGS
    };

    private static final class Entry {
        final String documentId;
        final String displayName;
        final boolean directory;
        final long size;
        final long modifiedMillis;
        final int flags;

        Entry(
                String documentId,
                String displayName,
                boolean directory,
                long size,
                long modifiedMillis,
                int flags) {
            this.documentId = documentId;
            this.displayName = displayName;
            this.directory = directory;
            this.size = size;
            this.modifiedMillis = modifiedMillis;
            this.flags = flags;
        }

        boolean supportsRename() {
            return (flags & DocumentsContract.Document.FLAG_SUPPORTS_RENAME) != 0;
        }

        /** Whether a later listing shows the same file, as far as size and time tell. */
        boolean looksUnchangedAs(Entry later) {
            return directory == later.directory
                    && size == later.size
                    && modifiedMillis == later.modifiedMillis;
        }
    }

    /** A photo's place in the tree, from its verified URI. */
    private static final class Place {
        final String folder;
        final String name;

        Place(String folder, String name) {
            this.folder = folder;
            this.name = name;
        }
    }

    private final Activity storage;
    private final String key;
    private final Uri treeUri;
    private final String label;
    /** Held for a whole sidecar save, so two saves of one photo cannot share a temporary file. */
    private final Object sidecarWrites = new Object();
    // Guarded by this. Holding this also keeps a sidecar read out of a replace's two renames, and
    // out of a write over the old file. Taken after sidecarWrites where both are held.
    private final Map<String, Map<String, Entry>> index = new HashMap<>();
    /**
     * What each folder held when the library last showed it, by name and without temporary
     * files. The write primitives ({@link #createExact}, {@link #renameExact}, {@link #write},
     * {@link #deleteIfPresent}) record CalibRaw's own changes here, so a difference from a new
     * listing is a change someone else made, such as sync.
     */
    private final Map<String, Map<String, Entry>> shown = new HashMap<>();
    private long writes;

    TreeLibraryStore(Activity storage, String key, Uri treeUri, String label) {
        this.storage = storage;
        this.key = key;
        this.treeUri = treeUri;
        this.label = label;
    }

    private ContentResolver resolver() {
        return storage.getContentResolver();
    }

    @Override
    public String location() {
        return label;
    }

    @Override
    public String listFolders() throws Exception {
        StringBuilder result = new StringBuilder();
        appendFolders(DocumentsContract.getTreeDocumentId(treeUri), "", 0, new int[]{0}, result);
        return result.toString();
    }

    private void appendFolders(
            String documentId,
            String path,
            int depth,
            int[] count,
            StringBuilder result) throws Exception {
        if (depth >= MAX_FOLDER_DEPTH || count[0] >= MAX_FOLDERS) {
            return;
        }
        List<Entry> folders = new ArrayList<>();
        for (Entry entry : query(documentId).values()) {
            if (entry.directory && isUsableFolderName(entry.displayName)) {
                folders.add(entry);
            }
        }
        Collections.sort(folders, (left, right) ->
                left.displayName.compareToIgnoreCase(right.displayName));
        for (Entry folder : folders) {
            if (count[0] >= MAX_FOLDERS) {
                return;
            }
            String relative = path.isEmpty() ? folder.displayName : path + "/" + folder.displayName;
            result.append(Uri.encode(relative)).append('\t')
                    .append(Uri.encode(folder.displayName)).append('\n');
            count[0]++;
            appendFolders(folder.documentId, relative, depth + 1, count, result);
        }
    }

    /** A folder {@link #normalizeFolder} accepts; "Trip " would be listed but never open. */
    private static boolean isUsableFolderName(String name) {
        try {
            return AndroidStorageContract.safeFolderName(name).equals(name);
        } catch (IllegalArgumentException unusable) {
            return false;
        }
    }

    @Override
    public ArrayList<Document> listDocuments(String folder, int limit) throws Exception {
        String normalized = normalizeFolder(folder);
        Map<String, Entry> entries = refresh(normalized);
        synchronized (this) {
            shown.put(normalized, withoutTemporaryFiles(entries));
        }
        deleteStaleTemporaryFiles(normalized, entries);

        List<Entry> photos = new ArrayList<>();
        for (Entry entry : entries.values()) {
            // Sync tools hide their unfinished files behind a leading dot.
            if (!entry.directory
                    && !entry.displayName.startsWith(".")
                    && AndroidStorageContract.isSupportedImageName(entry.displayName)) {
                photos.add(entry);
            }
        }
        Collections.sort(photos, (left, right) ->
                Long.compare(right.modifiedMillis, left.modifiedMillis));
        Map<String, List<Integer>> virtualCopies = CompanionName.virtualCopies(entries.keySet());
        ArrayList<Document> result = new ArrayList<>();
        for (Entry photo : photos.subList(0, Math.min(limit, photos.size()))) {
            String name = photo.displayName;
            Document document = new Document(
                    photoUri(normalized, name).toString(),
                    name,
                    displayPath(normalized, name),
                    Math.max(0, photo.size),
                    Math.max(0, photo.modifiedMillis / 1000),
                    stampBeside(entries, name, AndroidStorageContract::sidecarDisplayName),
                    stampBeside(
                            entries,
                            name,
                            photoName -> AndroidStorageContract.xmpDisplayName(photoName, false)),
                    stampBeside(
                            entries,
                            name,
                            photoName -> AndroidStorageContract.xmpDisplayName(photoName, true)));
            result.add(document);
            for (int copy : virtualCopies.getOrDefault(name, Collections.emptyList())) {
                String suffix = CompanionName.versionSuffix(
                        copy, AndroidStorageContract.SIDECAR_SUFFIX);
                result.add(document.virtualCopy(copy, stampBeside(
                        entries,
                        name,
                        photoName ->
                                AndroidStorageContract.companionDisplayName(photoName, suffix))));
            }
        }
        return result;
    }

    /**
     * The file {@code name} names beside the photo called {@code photoName} in {@code entries},
     * or null when there is none.
     */
    private static Stamp stampBeside(
            Map<String, Entry> entries, String photoName, UnaryOperator<String> name) {
        try {
            Entry beside = entries.get(name.apply(photoName));
            return beside != null && !beside.directory
                    ? new Stamp(Math.max(0, beside.size), beside.modifiedMillis)
                    : null;
        } catch (IllegalArgumentException noName) {
            return null;
        }
    }

    /**
     * Whether someone other than CalibRaw changed {@code folder} since the library showed it.
     * False if it never showed it. A folder that cannot be read, because sync removed it or its
     * storage is gone, has changed: listing it again shows the error.
     */
    boolean changedSinceListing(String folder) throws Exception {
        String normalized = normalizeFolder(folder);
        Map<String, Entry> before;
        synchronized (this) {
            Map<String, Entry> known = shown.get(normalized);
            if (known == null) {
                return false;
            }
            before = new HashMap<>(known);
        }
        Map<String, Entry> now;
        try {
            now = withoutTemporaryFiles(query(folderDocumentId(normalized)));
        } catch (Exception unreadable) {
            Log.w(LOG_TAG, "Could not check " + label + " for changes", unreadable);
            // Reported once: until it lists again, later returns to the app find nothing shown.
            synchronized (this) {
                shown.remove(normalized);
            }
            return true;
        }
        if (now.size() != before.size()) {
            return true;
        }
        for (Entry entry : now.values()) {
            Entry earlier = before.get(entry.displayName);
            if (earlier == null || !earlier.looksUnchangedAs(entry)) {
                return true;
            }
        }
        return false;
    }

    /**
     * Records that CalibRaw itself left {@code name} in {@code folder} as {@code entry}, or
     * removed it for null, so {@link #changedSinceListing} does not report it.
     */
    private synchronized void noteOwnChange(String folder, String name, Entry entry) {
        Map<String, Entry> known = shown.get(folder);
        if (known == null || isTemporaryFileName(name)) {
            return;
        }
        if (entry == null) {
            known.remove(name);
        } else {
            known.put(name, entry);
        }
    }

    /** A copy without the files a write leaves only while it runs, or after a crash. */
    private static Map<String, Entry> withoutTemporaryFiles(Map<String, Entry> entries) {
        Map<String, Entry> lasting = new HashMap<>();
        for (Entry entry : entries.values()) {
            if (!isTemporaryFileName(entry.displayName)) {
                lasting.put(entry.displayName, entry);
            }
        }
        return lasting;
    }

    private static boolean isTemporaryFileName(String name) {
        return AndroidStorageContract.isLibraryTemporaryFileName(name)
                || AndroidStorageContract.isLinkedSwapName(name);
    }

    private void deleteStaleTemporaryFiles(String folder, Map<String, Entry> entries) {
        long now = System.currentTimeMillis();
        for (Entry entry : entries.values()) {
            boolean stale = entry.modifiedMillis > 0L
                    && now >= entry.modifiedMillis
                    && now - entry.modifiedMillis >= StorageManager.STALE_TEMP_FILE_AGE_MS;
            if (stale && AndroidStorageContract.isLibraryTemporaryFileName(entry.displayName)) {
                deleteStaleTemporaryFile(folder, entry);
            }
        }
    }

    /** Deletes {@code stale}, unless it is the only whole copy of a sidecar. */
    private void deleteStaleTemporaryFile(String folder, Entry stale) {
        String name = AndroidStorageContract.linkedSwapPartTarget(stale.displayName);
        if (name == null) {
            deleteQuietly(folder, stale);
            return;
        }
        synchronized (sidecarWrites) {
            try {
                // Listed again: a save may have completed or replaced it since.
                Map<String, Entry> entries = refresh(folder);
                Entry part = entries.get(stale.displayName);
                if (part == null || !stale.looksUnchangedAs(part)) {
                    return;
                }
                completeInterruptedSave(folder, entries.get(name), part);
                deleteQuietly(folder, part);
            } catch (Exception error) {
                Log.w(LOG_TAG, "Kept an interrupted save in " + label, error);
            }
        }
    }

    @Override
    public String normalizeFolder(String folder) {
        String relative = folder == null ? "" : folder.trim();
        if (relative.isEmpty()) {
            return "";
        }
        for (String component : relative.split("/", -1)) {
            if (component.isEmpty()
                    || !AndroidStorageContract.safeFolderName(component).equals(component)) {
                throw new IllegalArgumentException("The linked folder path is invalid");
            }
        }
        return relative;
    }

    @Override
    public String createFolder(String parent, String requestedName) throws Exception {
        String normalizedParent = normalizeFolder(parent);
        String name = AndroidStorageContract.safeFolderName(requestedName);
        if (holdsName(refresh(normalizedParent), name)) {
            throw new IllegalStateException(name + " already exists");
        }
        createExact(normalizedParent, name, DocumentsContract.Document.MIME_TYPE_DIR);
        noteWrite(normalizedParent);
        return normalizedParent.isEmpty() ? name : normalizedParent + "/" + name;
    }

    @Override
    public void verify(Uri raw, String displayName) {
        place(raw, displayName);
    }

    private Place place(Uri raw, String displayName) {
        List<String> segments = raw.getPathSegments();
        if (!SCHEME.equals(raw.getScheme())
                || !key.equals(raw.getAuthority())
                || segments.isEmpty()
                || displayName == null
                || !displayName.equals(segments.get(segments.size() - 1))
                || displayName.indexOf('/') >= 0
                || displayName.indexOf('\0') >= 0
                || ".".equals(displayName)
                || "..".equals(displayName)) {
            throw new IllegalArgumentException("The photo is outside this linked folder");
        }
        String folder = normalizeFolder(
                String.join("/", segments.subList(0, segments.size() - 1)));
        return new Place(folder, displayName);
    }

    private Uri photoUri(String folder, String name) {
        Uri.Builder builder = new Uri.Builder().scheme(SCHEME).authority(key);
        if (!folder.isEmpty()) {
            for (String component : folder.split("/", -1)) {
                builder.appendPath(component);
            }
        }
        return builder.appendPath(name).build();
    }

    private String displayPath(String folder, String name) {
        return folder.isEmpty() ? label + "/" + name : label + "/" + folder + "/" + name;
    }

    @Override
    public ParcelFileDescriptor openDescriptor(Uri raw) throws Exception {
        Place place = place(raw, raw.getLastPathSegment());
        try {
            return resolver().openFileDescriptor(photoDocumentUri(place, false), "r");
        } catch (FileNotFoundException staleId) {
            return resolver().openFileDescriptor(photoDocumentUri(place, true), "r");
        }
    }

    @Override
    public InputStream openInput(Uri raw) throws Exception {
        Place place = place(raw, raw.getLastPathSegment());
        try {
            return resolver().openInputStream(photoDocumentUri(place, false));
        } catch (FileNotFoundException staleId) {
            return resolver().openInputStream(photoDocumentUri(place, true));
        }
    }

    private Uri photoDocumentUri(Place place, boolean fresh) throws Exception {
        Entry entry = (fresh ? refresh(place.folder) : entries(place.folder)).get(place.name);
        if (entry == null && !fresh) {
            entry = refresh(place.folder).get(place.name);
        }
        if (entry == null) {
            throw new FileNotFoundException(place.name + " is no longer in " + label);
        }
        return documentUri(entry.documentId);
    }

    @Override
    public Stored store(
            InputStream input, String requestedName, String folder, boolean bringsCompanions)
            throws Exception {
        String normalized = normalizeFolder(folder);
        Map<String, Entry> entries = refresh(normalized);
        String name = uniqueName(
                entries, AndroidStorageContract.safeRawName(requestedName), bringsCompanions);
        storeNew(input, normalized, name, StorageManager.MAX_RAW_IMPORT_BYTES);
        return new Stored(photoUri(normalized, name), name);
    }

    /** An export saved in a folder: where it is, for notices, and its document, for sharing. */
    static final class StoredExport {
        final String location;
        final String documentUri;

        StoredExport(String location, String documentUri) {
            this.location = location;
            this.documentUri = documentUri;
        }
    }

    /**
     * Copies the export at {@code cached} into {@code folder} as {@code requestedName}, numbered
     * on ("name-1.jpg") when the name is taken, so it never replaces a file.
     */
    StoredExport storeExport(File cached, String folder, String requestedName, String mimeType)
            throws Exception {
        String normalized = normalizeFolder(folder);
        String name = uniqueName(
                refresh(normalized),
                AndroidStorageContract.safeImageName(
                        requestedName, AndroidStorageContract.normalizeExportMimeType(mimeType)),
                false);
        Entry stored;
        try (InputStream input = new FileInputStream(cached)) {
            // Exports have no import limit: a TIFF can pass 2 GB.
            stored = storeNew(input, normalized, name, Long.MAX_VALUE);
        }
        return new StoredExport(
                displayPath(normalized, name), documentUri(stored.documentId).toString());
    }

    /** The folder of the photo at {@code raw}, relative to this tree. */
    String folderOf(Uri raw, String displayName) {
        return place(raw, displayName).folder;
    }

    /**
     * Writes {@code input} into a new file {@code name} in {@code folder}, under a temporary name
     * that takes {@code name} once complete where the provider can rename, and returns the file
     * as the provider then reports it; a provider may give a renamed document another ID.
     * Both files are created as {@link #MIME_UNKNOWN}: a provider appends the extension of a
     * known type to a name that lacks it, which {@link #createExact} refuses.
     */
    private Entry storeNew(InputStream input, String folder, String name, long maximumBytes)
            throws Exception {
        Entry target = createExact(
                folder, AndroidStorageContract.importPartialName(name), MIME_UNKNOWN);
        boolean renameToFinish = target.supportsRename();
        if (!renameToFinish) {
            deleteQuietly(folder, target);
            target = createExact(folder, name, MIME_UNKNOWN);
        }
        boolean completed = false;
        try {
            target = write(folder, target, "w", input, maximumBytes);
            if (renameToFinish) {
                target = renameExact(folder, target, name);
            }
            completed = true;
            return target;
        } finally {
            if (!completed) {
                deleteQuietly(folder, target);
            }
            noteWrite(folder);
        }
    }

    /** {@code withCompanions} as in {@link LibraryStore#store}. */
    private static String uniqueName(
            Map<String, Entry> entries, String name, boolean withCompanions) {
        if (!holdsPhotoName(entries, name, withCompanions)) {
            return name;
        }
        int dot = name.lastIndexOf('.');
        String stem = dot > 0 ? name.substring(0, dot) : name;
        String extension = dot > 0 ? name.substring(dot) : "";
        for (int suffix = 1; ; suffix++) {
            String candidate = stem + "-" + suffix + extension;
            if (!holdsPhotoName(entries, candidate, withCompanions)) {
                return candidate;
            }
        }
    }

    private static boolean holdsPhotoName(
            Map<String, Entry> entries, String name, boolean withCompanions) {
        return holdsName(entries, name)
                || (withCompanions && CompanionName.anyOfPhoto(entries.keySet(), name));
    }

    /**
     * Whether {@code name} is taken. Shared storage ignores case, and a provider numbers a
     * name taken in another case instead of refusing it.
     */
    private static boolean holdsName(Map<String, Entry> entries, String name) {
        for (String existing : entries.keySet()) {
            if (existing.equalsIgnoreCase(name)) {
                return true;
            }
        }
        return false;
    }

    /**
     * Whether the provider stores {@code name} as it is. Android's file providers replace the
     * characters FAT cannot hold with "_" ({@code FileUtils.buildValidFatFilename}).
     */
    private static boolean providerKeepsName(String name) {
        for (int index = 0; index < name.length(); index++) {
            char character = name.charAt(index);
            if (character < 0x20 || character == 0x7f || "\"*/:<>?\\|".indexOf(character) >= 0) {
                return false;
            }
        }
        return true;
    }

    @Override
    public List<Integer> virtualCopies(Uri raw, String displayName) throws Exception {
        // Fresh: sync may have brought a copy whose number the next one must not take.
        return CompanionName.virtualCopies(refresh(place(raw, displayName).folder).keySet())
                .getOrDefault(displayName, Collections.emptyList());
    }

    @Override
    public Uri rename(Uri raw, String displayName, String requestedName) throws Exception {
        Place place = place(raw, displayName);
        if (!providerKeepsName(requestedName)) {
            throw new IllegalArgumentException(
                    "A name in a linked folder cannot contain \\ / : * ? \" < > | "
                            + "or control characters");
        }
        // Rejects a name no companion can have before anything takes it.
        AndroidStorageContract.sidecarDisplayName(requestedName);
        synchronized (sidecarWrites) {
            Map<String, Entry> entries = refresh(place.folder);
            // This also refuses changing only the case, which shared storage cannot tell apart,
            // as CalibRaw's own library does.
            if (holdsName(entries, requestedName)
                    || CompanionName.anyKeptOfPhoto(entries.keySet(), requestedName)) {
                throw new IllegalStateException(requestedName + " already exists");
            }
            Entry photo = entries.get(displayName);
            if (photo == null) {
                throw new FileNotFoundException(displayName + " is no longer in " + label);
            }
            List<CompanionName> companions =
                    CompanionName.allOfPhoto(entries.keySet(), displayName);
            String xmp = AndroidStorageContract.basenameXmpToRename(
                    entries.keySet(), displayName, requestedName);
            synchronized (this) {
                // What has its new name already, by its old one.
                Map<String, Entry> renamed = new LinkedHashMap<>();
                try {
                    renamed.put(displayName, renameExact(place.folder, photo, requestedName));
                    for (CompanionName companion : companions) {
                        if (!companion.isRegenerated()) {
                            String name = displayName + companion.versionSuffix();
                            renamed.put(name, renameExact(
                                    place.folder,
                                    entries.get(name),
                                    requestedName + companion.versionSuffix()));
                        }
                    }
                } catch (Exception error) {
                    // Each step is undone on its own, so one that fails still lets the photo
                    // get its name back.
                    boolean restored = true;
                    for (Map.Entry<String, Entry> moved : renamed.entrySet()) {
                        restored &= restoreName(
                                error, place.folder, moved.getValue(), moved.getKey());
                    }
                    noteWrite(place.folder);
                    if (!restored) {
                        throw new IllegalStateException(
                                "The photo was renamed, but moving its sidecars and undoing the "
                                        + "rename both failed",
                                error);
                    }
                    throw error;
                }
                // The local copies are named after the old URI, which no longer reaches them.
                deleteAllMirrors(raw, companions);
                for (CompanionName companion : companions) {
                    if (!companion.isRegenerated()) {
                        continue;
                    }
                    String suffix = companion.versionSuffix();
                    // The app can produce this file again, so a failed move only costs that.
                    try {
                        renameExact(
                                place.folder,
                                entries.get(displayName + suffix),
                                requestedName + suffix);
                    } catch (Exception error) {
                        Log.w(LOG_TAG, "Renamed photo but could not keep " + suffix, error);
                    }
                }
                if (xmp != null) {
                    try {
                        renameExact(
                                place.folder,
                                entries.get(xmp),
                                AndroidStorageContract.xmpDisplayName(requestedName, true));
                    } catch (Exception error) {
                        Log.w(LOG_TAG, "Renamed photo but could not take its XMP along", error);
                    }
                }
                noteWrite(place.folder);
            }
            return photoUri(place.folder, requestedName);
        }
    }

    @Override
    public void delete(Uri raw, String displayName) throws Exception {
        Place place = place(raw, displayName);
        synchronized (sidecarWrites) {
            Map<String, Entry> entries = refresh(place.folder);
            synchronized (this) {
                deleteIfPresent(place.folder, entries.get(displayName));
                List<CompanionName> companions =
                        CompanionName.allOfPhoto(entries.keySet(), displayName);
                deleteAllMirrors(raw, companions);
                for (CompanionName companion : companions) {
                    try {
                        deleteIfPresent(
                                place.folder,
                                entries.get(displayName + companion.versionSuffix()));
                    } catch (Exception error) {
                        Log.w(LOG_TAG, "Deleted photo but could not clean up beside it", error);
                    }
                }
                noteWrite(place.folder);
            }
        }
    }

    @Override
    public void deleteEdits(Uri raw, String displayName, int copy) throws Exception {
        Place place = place(raw, displayName);
        synchronized (sidecarWrites) {
            Map<String, Entry> entries = refresh(place.folder);
            synchronized (this) {
                deleteMirrors(raw, copy);
                for (String suffix : AndroidStorageContract.VERSION_SUFFIXES) {
                    deleteIfPresent(
                            place.folder,
                            entries.get(AndroidStorageContract.companionDisplayName(
                                    displayName, CompanionName.versionSuffix(copy, suffix))));
                }
                noteWrite(place.folder);
            }
        }
    }

    @Override
    public InputStream openSidecar(Uri raw, String displayName, String suffix) throws Exception {
        return openSaved(
                place(raw, displayName),
                AndroidStorageContract.companionDisplayName(displayName, suffix));
    }

    @Override
    public InputStream openXmp(Uri raw, String displayName, boolean basename) throws Exception {
        return openSaved(
                place(raw, displayName),
                AndroidStorageContract.xmpDisplayName(displayName, basename));
    }

    /**
     * The file {@link #replaceDocument} saves as {@code name} beside the photo at {@code place},
     * or null when there is none.
     */
    private InputStream openSaved(Place place, String name) throws Exception {
        String partName = AndroidStorageContract.linkedSwapPartName(name);
        synchronized (this) {
            Map<String, Entry> known = entries(place.folder);
            Entry cached = known.get(name);
            if (cached != null && !known.containsKey(partName)) {
                try {
                    return resolver().openInputStream(documentUri(cached.documentId));
                } catch (FileNotFoundException staleId) {
                    // Sync replaced or removed it since the folder was listed.
                }
            }
        }
        // A save under way has a temporary file too; only one left behind is completed.
        synchronized (sidecarWrites) {
            synchronized (this) {
                return openListedAgain(place, name, partName);
            }
        }
    }

    private InputStream openListedAgain(Place place, String name, String partName)
            throws Exception {
        // The index may predate a file sync brought since. Opening the photo without its sidecar
        // would let the next save overwrite the edits made on another device.
        // An XMP sidecar is read before it is saved, which would replace one sync brought with
        // a file holding only the rating.
        Map<String, Entry> entries = refresh(place.folder);
        Entry saved = entries.get(name);
        if (saved == null) {
            Entry interrupted = entries.get(AndroidStorageContract.linkedSwapOldName(name));
            if (interrupted == null) {
                return null;
            }
            saved = renameExact(place.folder, interrupted, name);
            noteWrite(place.folder);
        }
        Entry part = entries.get(partName);
        if (part != null && compare(saved, part) == BoundedStreams.Match.PREFIX) {
            try {
                saved = completeInterruptedSave(place.folder, saved, part);
                deleteQuietly(place.folder, part);
                noteWrite(place.folder);
            } catch (Exception error) {
                // The folder may be read-only now; the edits are whole in the other file.
                Log.w(LOG_TAG, "Could not complete an interrupted save in " + label, error);
                saved = part;
            }
        }
        return resolver().openInputStream(documentUri(saved.documentId));
    }

    @Override
    public String publishSidecar(File cached, Uri raw, String displayName, String suffix)
            throws Exception {
        Place place = place(raw, displayName);
        String name = AndroidStorageContract.companionDisplayName(displayName, suffix);
        synchronized (sidecarWrites) {
            replaceDocument(place.folder, name, cached);
        }
        return displayPath(place.folder, name);
    }

    @Override
    public void publishXmp(File cached, Uri raw, String displayName, boolean basename)
            throws Exception {
        Place place = place(raw, displayName);
        String name = AndroidStorageContract.xmpDisplayName(displayName, basename);
        synchronized (sidecarWrites) {
            replaceDocument(place.folder, name, cached);
        }
    }

    @Override
    public String companionPath(Uri raw, String displayName, String suffix) throws Exception {
        place(raw, displayName);
        return mirror(raw, suffix).getAbsolutePath();
    }

    @Override
    public void fetchCompanion(Uri raw, String displayName, String suffix) throws Exception {
        Place place = place(raw, displayName);
        File mirror = mirror(raw, suffix);
        // Fresh: sync may have brought or replaced the result since the folder was listed, and
        // its size and time decide whether the local copy is still it.
        Entry stored = refresh(place.folder).get(
                AndroidStorageContract.companionDisplayName(displayName, suffix));
        if (stored == null) {
            deleteMirrorFiles(mirror);
            return;
        }
        if (mirrorHolds(mirror, stored)) {
            // In use: the cache scavenger removes copies unused for a day.
            //noinspection ResultOfMethodCallIgnored -- the record keeps whatever time it has
            mirror.setLastModified(System.currentTimeMillis());
            recordMirrorSource(mirror, stored);
            return;
        }
        File partial = new File(mirror.getPath() + ".part");
        boolean completed = false;
        try {
            try (InputStream input =
                            resolver().openInputStream(documentUri(stored.documentId));
                    FileOutputStream output = new FileOutputStream(partial)) {
                if (input == null) {
                    throw new IllegalStateException("Android storage returned no stream");
                }
                BoundedStreams.copy(
                        input,
                        output,
                        MAX_COMPANION_BYTES,
                        StorageManager.storageLimitMessage(MAX_COMPANION_BYTES));
                output.getFD().sync();
            }
            if (!partial.renameTo(mirror)) {
                throw new IllegalStateException("Could not place " + mirror);
            }
            completed = true;
            recordMirrorSource(mirror, stored);
        } finally {
            if (!completed) {
                deleteLocal(partial);
            }
        }
    }

    @Override
    public void publishCompanion(Uri raw, String displayName, String suffix) throws Exception {
        Place place = place(raw, displayName);
        File mirror = mirror(raw, suffix);
        if (!mirror.isFile()) {
            return;
        }
        String name = AndroidStorageContract.companionDisplayName(displayName, suffix);
        Entry stored = entries(place.folder).get(name);
        // What was restored from the folder, and not written since, needs no copying back.
        if (stored != null && mirrorHolds(mirror, stored)) {
            return;
        }
        // The mirror still holds it after an interrupted write, and the app can produce it again,
        // so it is not worth a second large copy in the folder.
        Entry published = replaceDocument(place.folder, name, mirror, false);
        recordMirrorSource(mirror, published);
    }

    @Override
    public void removeCompanion(Uri raw, String displayName, String suffix) throws Exception {
        Place place = place(raw, displayName);
        deleteMirror(raw, suffix);
        Entry stored = entries(place.folder).get(
                AndroidStorageContract.companionDisplayName(displayName, suffix));
        if (stored != null) {
            synchronized (this) {
                deleteIfPresent(place.folder, stored);
                noteWrite(place.folder);
            }
        }
    }

    @Override
    public boolean hasCompanion(Uri raw, String displayName, String suffix) throws Exception {
        Place place = place(raw, displayName);
        return entries(place.folder).containsKey(
                AndroidStorageContract.companionDisplayName(displayName, suffix));
    }

    /** Native code keeps companions in a local file, since it cannot write a document by path. */
    private File mirror(Uri raw, String suffix) throws Exception {
        File directory = new File(storage.getCacheDir(), MIRROR_DIRECTORY);
        if (!directory.isDirectory() && !directory.mkdirs()) {
            throw new IllegalStateException("Could not create " + directory);
        }
        return new File(directory, AndroidStorageContract.sha256Hex(raw.toString()) + suffix);
    }

    /** Removes the local companions of all versions of a photo with these {@code companions}. */
    private void deleteAllMirrors(Uri raw, List<CompanionName> companions) {
        Set<Integer> versions = new HashSet<>();
        versions.add(0);
        for (CompanionName companion : companions) {
            versions.add(companion.copy);
        }
        for (int copy : versions) {
            deleteMirrors(raw, copy);
        }
    }

    /** Removes the local companions of virtual copy {@code copy}, or of the photo's own edits. */
    private void deleteMirrors(Uri raw, int copy) {
        for (String suffix : AndroidStorageContract.VERSION_SUFFIXES) {
            deleteMirror(raw, CompanionName.versionSuffix(copy, suffix));
        }
    }

    private void deleteMirror(Uri raw, String suffix) {
        try {
            deleteMirrorFiles(mirror(raw, suffix));
        } catch (Exception error) {
            Log.w(LOG_TAG, "Could not remove a local companion copy", error);
        }
    }

    private static void deleteMirrorFiles(File mirror) {
        deleteLocal(mirror);
        deleteLocal(mirrorSource(mirror));
    }

    /**
     * Records which stored companion {@code mirror} holds, and the mirror's own size and time
     * then, so a later write by native code shows. Kept apart from the mirror's time, which is
     * its last use for the cache scavenger.
     */
    private static File mirrorSource(File mirror) {
        return new File(mirror.getPath() + ".source");
    }

    private static void recordMirrorSource(File mirror, Entry stored) {
        String record = stored.size + " " + stored.modifiedMillis + " "
                + mirror.length() + " " + mirror.lastModified();
        try (FileOutputStream output = new FileOutputStream(mirrorSource(mirror))) {
            output.write(record.getBytes(StandardCharsets.UTF_8));
        } catch (Exception error) {
            // Without the record the next open copies the companion again.
            Log.w(LOG_TAG, "Could not record the source of " + mirror, error);
        }
    }

    /** Whether {@code mirror} holds {@code stored}, unchanged since it was copied or saved. */
    private static boolean mirrorHolds(File mirror, Entry stored) {
        if (!mirror.isFile()) {
            return false;
        }
        String expected = stored.size + " " + stored.modifiedMillis + " "
                + mirror.length() + " " + mirror.lastModified();
        try {
            return expected.equals(new String(
                    Files.readAllBytes(mirrorSource(mirror).toPath()), StandardCharsets.UTF_8));
        } catch (Exception noRecord) {
            return false;
        }
    }

    private static void deleteLocal(File file) {
        if (!file.delete() && file.exists()) {
            Log.w(LOG_TAG, "Could not delete " + file);
        }
    }

    /**
     * Replaces {@code name} in {@code folder} with the contents of {@code local} and returns
     * what the folder then holds under that name.
     */
    private Entry replaceDocument(String folder, String name, File local) throws Exception {
        return replaceDocument(folder, name, local, true);
    }

    /** {@code recoverable}: an interrupted write must leave a whole copy in the folder. */
    private Entry replaceDocument(String folder, String name, File local, boolean recoverable)
            throws Exception {
        // Fresh, because a provider numbers a name that is already taken instead of refusing it,
        // and sync may have added the file since the folder was last listed.
        Map<String, Entry> entries = refresh(folder);
        String partName = AndroidStorageContract.linkedSwapPartName(name);
        String oldName = AndroidStorageContract.linkedSwapOldName(name);
        Entry existing = entries.get(name);
        Entry interrupted = entries.get(oldName);

        Entry leftover = entries.get(partName);
        if (leftover != null) {
            // It may be the only whole copy, and this save can be interrupted as well.
            existing = completeInterruptedSave(folder, existing, leftover);
            deleteIfPresent(folder, leftover);
        }
        Entry part = createExact(folder, partName, MIME_UNKNOWN);
        boolean published = false;
        boolean partIsOnlyCopy = false;
        try {
            if (!part.supportsRename()) {
                Entry written;
                if (recoverable) {
                    part = writeLocal(folder, local, part, "w");
                    requireStored(part, local);
                    synchronized (this) {
                        partIsOnlyCopy = true;
                        // A read after a failed write must list the folder again to find the part.
                        noteWrite(folder);
                        written = overwrite(folder, name, existing, local);
                        requireStored(written, local);
                        partIsOnlyCopy = false;
                    }
                    deleteQuietly(folder, part);
                } else {
                    deleteQuietly(folder, part);
                    written = overwrite(folder, name, existing, local);
                }
                published = true;
                return written;
            }
            part = writeLocal(folder, local, part, "w");
            synchronized (this) {
                Entry moved = null;
                if (existing != null) {
                    deleteIfPresent(folder, interrupted);
                    moved = renameExact(folder, existing, oldName);
                }
                Entry replacement;
                try {
                    replacement = renameExact(folder, part, name);
                    published = true;
                } catch (Exception error) {
                    if (moved != null) {
                        renameExact(folder, moved, name);
                    }
                    throw error;
                }
                deleteQuietly(folder, moved != null ? moved : interrupted);
                return replacement;
            }
        } finally {
            if (!published && !partIsOnlyCopy) {
                deleteQuietly(folder, part);
            }
            noteWrite(folder);
        }
    }

    /**
     * Writes {@code part} over {@code stored} again when an interruption left only the first part
     * of it there, and returns what the folder then holds; {@code stored} itself otherwise, or
     * null when there is none. When it throws, {@code part} must be kept.
     */
    private synchronized Entry completeInterruptedSave(String folder, Entry stored, Entry part)
            throws Exception {
        if (stored == null || compare(stored, part) != BoundedStreams.Match.PREFIX) {
            return stored;
        }
        Entry written;
        try (InputStream input = openEntry(part)) {
            written = write(folder, stored, "rwt", input, MAX_COMPANION_BYTES);
        } finally {
            noteWrite(folder);
        }
        if (compare(written, part) != BoundedStreams.Match.EQUAL) {
            throw notStored(written);
        }
        Log.i(LOG_TAG, "Completed an interrupted save in " + label);
        return written;
    }

    private BoundedStreams.Match compare(Entry stored, Entry whole) throws Exception {
        try (InputStream input = openEntry(stored); InputStream expected = openEntry(whole)) {
            return BoundedStreams.compare(input, expected);
        }
    }

    /** Reads {@code stored} back and refuses it unless it holds what {@code local} does. */
    private void requireStored(Entry stored, File local) throws Exception {
        try (InputStream input = openEntry(stored);
                InputStream expected = new FileInputStream(local)) {
            if (BoundedStreams.compare(input, expected) != BoundedStreams.Match.EQUAL) {
                throw notStored(stored);
            }
        }
    }

    private static IllegalStateException notStored(Entry entry) {
        return new IllegalStateException(
                "Android storage did not keep all of " + entry.displayName);
    }

    private InputStream openEntry(Entry entry) throws Exception {
        InputStream input = resolver().openInputStream(documentUri(entry.documentId));
        if (input == null) {
            throw new IllegalStateException("Android storage returned no stream");
        }
        return input;
    }

    /**
     * For providers without rename: a failed write loses the old file, so what must not be lost
     * needs a whole copy beside it first.
     */
    private Entry overwrite(String folder, String name, Entry existing, File local)
            throws Exception {
        Entry target = existing != null ? existing : createExact(folder, name, MIME_UNKNOWN);
        Entry written = writeLocal(folder, local, target, existing != null ? "rwt" : "w");
        if (written.size >= 0 && written.size != local.length()) {
            throw new IllegalStateException(
                    "Android storage kept " + written.size + " of " + local.length()
                            + " bytes of " + name);
        }
        return written;
    }

    // Every change CalibRaw makes in the tree goes through the methods below, which keep
    // `shown` current, so returning to the app reports only what someone else changed.

    private Entry writeLocal(String folder, File local, Entry target, String mode)
            throws Exception {
        try (FileInputStream input = new FileInputStream(local)) {
            return write(folder, target, mode, input, MAX_COMPANION_BYTES);
        }
    }

    /** Copies {@code input} into {@code target} and returns what the provider then reports. */
    private Entry write(
            String folder,
            Entry target,
            String mode,
            InputStream input,
            long maximumBytes) throws Exception {
        Uri document = documentUri(target.documentId);
        try (ParcelFileDescriptor descriptor = resolver().openFileDescriptor(document, mode);
                FileOutputStream output = new FileOutputStream(descriptor.getFileDescriptor())) {
            BoundedStreams.copy(
                    input, output, maximumBytes, StorageManager.storageLimitMessage(maximumBytes));
            syncIfSupported(output);
        }
        Entry written = queryEntry(document);
        noteOwnChange(folder, written.displayName, written);
        return written;
    }

    /** A provider's pipe cannot sync; closing it reports whether the provider stored the data. */
    private static void syncIfSupported(FileOutputStream output) throws Exception {
        try {
            output.getFD().sync();
        } catch (SyncFailedException unsupported) {
            Log.d(LOG_TAG, "This document does not support sync");
        }
    }

    /** Creates {@code name}; a provider that would store it under another name is refused. */
    private Entry createExact(String folder, String name, String mimeType) throws Exception {
        Uri created = DocumentsContract.createDocument(
                resolver(), documentUri(folderDocumentId(folder)), mimeType, name);
        if (created == null) {
            throw new IllegalStateException("Android storage could not create " + name);
        }
        Entry entry = queryEntry(created);
        if (!name.equals(entry.displayName)) {
            deleteQuietly(folder, entry);
            throw misnamed(name, entry);
        }
        noteOwnChange(folder, name, entry);
        return entry;
    }

    /**
     * Renames {@code document}; a provider that would store it under another name is refused.
     * The provider renames before it says which name it chose, so a refused rename is undone:
     * the document keeps the name its sidecar and the caller's cleanup expect.
     */
    /**
     * Gives {@code entry} back {@code name} after a rename that {@code failure} stopped, and
     * returns whether it could; a rename that fails is added to {@code failure}. True when
     * {@code entry} is null, as nothing was renamed.
     */
    private boolean restoreName(Exception failure, String folder, Entry entry, String name) {
        if (entry == null) {
            return true;
        }
        try {
            renameExact(folder, entry, name);
            return true;
        } catch (Exception restore) {
            failure.addSuppressed(restore);
            return false;
        }
    }

    private Entry renameExact(String folder, Entry document, String name) throws Exception {
        Entry entry = renameTo(folder, document, name);
        if (!name.equals(entry.displayName)) {
            try {
                Entry restored = renameTo(folder, entry, document.displayName);
                if (!document.displayName.equals(restored.displayName)) {
                    Log.w(LOG_TAG, "Could not give " + document.displayName
                            + " its name back; it is now " + restored.displayName);
                }
            } catch (Exception error) {
                Log.w(LOG_TAG, "Could not give " + document.displayName + " its name back", error);
            }
            throw misnamed(name, entry);
        }
        return entry;
    }

    private Entry renameTo(String folder, Entry document, String name) throws Exception {
        Uri current = documentUri(document.documentId);
        Uri renamed = DocumentsContract.renameDocument(resolver(), current, name);
        // A provider that keeps the document's ID may report no new URI.
        Entry entry = queryEntry(renamed != null ? renamed : current);
        noteOwnChange(folder, document.displayName, null);
        noteOwnChange(folder, entry.displayName, entry);
        return entry;
    }

    private static IllegalStateException misnamed(String name, Entry actual) {
        return new IllegalStateException(
                "Android storage would store " + name + " as " + actual.displayName
                        + ", which CalibRaw would not find again");
    }

    private void deleteIfPresent(String folder, Entry entry) throws Exception {
        if (entry == null) {
            return;
        }
        if (!DocumentsContract.deleteDocument(resolver(), documentUri(entry.documentId))) {
            throw new IllegalStateException("Could not delete " + entry.displayName);
        }
        noteOwnChange(folder, entry.displayName, null);
    }

    private void deleteQuietly(String folder, Entry entry) {
        try {
            deleteIfPresent(folder, entry);
        } catch (Exception error) {
            Log.w(LOG_TAG, "Could not delete a temporary file in " + label, error);
        }
    }

    private Uri documentUri(String documentId) {
        return DocumentsContract.buildDocumentUriUsingTree(treeUri, documentId);
    }

    private String folderDocumentId(String folder) throws Exception {
        String documentId = DocumentsContract.getTreeDocumentId(treeUri);
        if (folder.isEmpty()) {
            return documentId;
        }
        String walked = "";
        for (String component : folder.split("/", -1)) {
            Entry child = entries(walked).get(component);
            if (child == null) {
                child = refresh(walked).get(component);
            }
            if (child == null || !child.directory) {
                throw new FileNotFoundException(folder + " is no longer in " + label);
            }
            documentId = child.documentId;
            walked = walked.isEmpty() ? component : walked + "/" + component;
        }
        return documentId;
    }

    private Map<String, Entry> entries(String folder) throws Exception {
        synchronized (this) {
            Map<String, Entry> known = index.get(folder);
            if (known != null) {
                return known;
            }
        }
        return refresh(folder);
    }

    /** Lists {@code folder} now. A write during the listing keeps the result out of the index. */
    private Map<String, Entry> refresh(String folder) throws Exception {
        long writesBefore;
        synchronized (this) {
            writesBefore = writes;
        }
        Map<String, Entry> entries = query(folderDocumentId(folder));
        synchronized (this) {
            if (writes == writesBefore) {
                index.put(folder, entries);
            }
        }
        return entries;
    }

    private synchronized void noteWrite(String folder) {
        writes++;
        index.remove(folder);
    }

    private Map<String, Entry> query(String parentDocumentId) throws Exception {
        Uri children =
                DocumentsContract.buildChildDocumentsUriUsingTree(treeUri, parentDocumentId);
        Map<String, Entry> entries = new HashMap<>();
        try (Cursor cursor = resolver().query(children, COLUMNS, null, null, null)) {
            if (cursor == null) {
                throw new IllegalStateException(
                        String.format(Locale.ROOT, "Android storage could not list %s", label));
            }
            while (cursor.moveToNext()) {
                Entry entry = readEntry(cursor);
                if (entry != null) {
                    entries.put(entry.displayName, entry);
                }
            }
        }
        return entries;
    }

    private Entry queryEntry(Uri document) throws Exception {
        try (Cursor cursor = resolver().query(document, COLUMNS, null, null, null)) {
            Entry entry = cursor != null && cursor.moveToFirst() ? readEntry(cursor) : null;
            if (entry == null) {
                throw new FileNotFoundException("Android storage could not find " + document);
            }
            return entry;
        }
    }

    private static Entry readEntry(Cursor cursor) {
        String documentId = cursor.getString(0);
        String name = cursor.getString(1);
        if (documentId == null || name == null) {
            return null;
        }
        return new Entry(
                documentId,
                name,
                DocumentsContract.Document.MIME_TYPE_DIR.equals(cursor.getString(2)),
                cursor.isNull(3) ? -1L : cursor.getLong(3),
                cursor.isNull(4) ? 0L : cursor.getLong(4),
                cursor.isNull(5) ? 0 : cursor.getInt(5));
    }
}
