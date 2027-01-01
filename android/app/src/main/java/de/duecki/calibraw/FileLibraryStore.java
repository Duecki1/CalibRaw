package de.duecki.calibraw;

import android.app.Activity;
import android.content.ContentResolver;
import android.net.Uri;
import android.os.ParcelFileDescriptor;
import android.util.Log;

import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.Comparator;
import java.util.List;
import java.util.Map;
import java.util.PriorityQueue;
import java.util.function.UnaryOperator;

/** CalibRaw's own library in the app's shared media folder, reached by file path. */
final class FileLibraryStore implements LibraryStore {
    private static final String LOG_TAG = "CalibRaw";
    private static final long MAX_RAW_IMPORT_BYTES = StorageManager.MAX_RAW_IMPORT_BYTES;
    private static final long STALE_TEMP_FILE_AGE_MS = StorageManager.STALE_TEMP_FILE_AGE_MS;

    private final Activity storage;

    FileLibraryStore(Activity storage) {
        this.storage = storage;
    }

    void scavengeTemporaryFiles() {
        long now = System.currentTimeMillis();
        File library = rawLibraryDirectory();
        try {
            deleteStaleLibraryTemporaryFiles(library, library.getCanonicalFile(), now, 0);
        } catch (Exception error) {
            Log.w(LOG_TAG, "Could not scavenge stale RAW library temporary files", error);
        }
    }

    private static void deleteStaleLibraryTemporaryFiles(
            File directory,
            File canonicalLibrary,
            long now,
            int depth) throws Exception {
        if (Thread.currentThread().isInterrupted()
                || depth > MAX_FOLDER_DEPTH
                || !directory.isDirectory()) {
            return;
        }
        File canonicalDirectory = directory.getCanonicalFile();
        if (!canonicalDirectory.toPath().startsWith(canonicalLibrary.toPath())) {
            return;
        }
        File[] entries = directory.listFiles();
        if (entries == null) {
            return;
        }
        for (File entry : entries) {
            if (Thread.currentThread().isInterrupted()) {
                return;
            }
            if (entry.isDirectory()) {
                deleteStaleLibraryTemporaryFiles(entry, canonicalLibrary, now, depth + 1);
            } else if (AndroidStorageContract.isLibraryTemporaryFileName(entry.getName())) {
                StorageManager.deleteStaleFile(entry, now);
            }
        }
    }

    @Override
    public String location() {
        return rawLibraryDirectory().getAbsolutePath();
    }

    @Override
    public String listFolders() throws Exception {
        File root = rawLibraryDirectory();
        StringBuilder result = new StringBuilder();
        appendRawLibraryFolders(root, root, result, 0, new int[]{0});
        return result.toString();
    }

    private void appendRawLibraryFolders(
            File root,
            File directory,
            StringBuilder result,
            int depth,
            int[] count) throws Exception {
        if (depth >= MAX_FOLDER_DEPTH || count[0] >= MAX_FOLDERS) {
            return;
        }
        File[] children = directory.listFiles(file ->
                file.isDirectory() && !file.getName().startsWith("."));
        if (children == null) {
            return;
        }
        Arrays.sort(children, (left, right) ->
                left.getName().compareToIgnoreCase(right.getName()));
        for (File child : children) {
            if (count[0] >= MAX_FOLDERS) {
                return;
            }
            String relative = AndroidStorageContract.relativeLibraryFolder(root, child);
            result.append(Uri.encode(relative)).append('\t')
                    .append(Uri.encode(child.getName())).append('\n');
            count[0]++;
            appendRawLibraryFolders(root, child, result, depth + 1, count);
        }
    }

    @Override
    public ArrayList<Document> listDocuments(String folder, int limit) throws Exception {
        ArrayList<Document> result = new ArrayList<>();
        File[] files = directoryOf(folder).listFiles();
        if (files == null) {
            return result;
        }
        ArrayList<String> names = new ArrayList<>(files.length);
        for (File file : files) {
            names.add(file.getName());
        }
        Map<String, List<Integer>> virtualCopies = CompanionName.virtualCopies(names);
        PriorityQueue<RawLibraryCandidate> retained = selectRawLibraryCandidates(files, limit);
        for (RawLibraryCandidate candidate : retained) {
            File file = candidate.file;
            Document photo = new Document(
                    Uri.fromFile(file).toString(),
                    file.getName(),
                    file.getAbsolutePath(),
                    Math.max(0, file.length()),
                    Math.max(0, candidate.modifiedMillis / 1000),
                    stampBeside(file, AndroidStorageContract::sidecarDisplayName),
                    stampBeside(file, name -> AndroidStorageContract.xmpDisplayName(name, false)),
                    stampBeside(file, name -> AndroidStorageContract.xmpDisplayName(name, true)));
            result.add(photo);
            for (int copy : virtualCopies.getOrDefault(
                    file.getName(), Collections.emptyList())) {
                String suffix = CompanionName.versionSuffix(
                        copy, AndroidStorageContract.SIDECAR_SUFFIX);
                result.add(photo.virtualCopy(copy, stampBeside(
                        file,
                        name -> AndroidStorageContract.companionDisplayName(name, suffix))));
            }
        }
        return result;
    }

    /** The file {@code name} names beside {@code photo}, or null when there is none. */
    private static Stamp stampBeside(File photo, UnaryOperator<String> name) {
        try {
            File beside = new File(photo.getParentFile(), name.apply(photo.getName()));
            return beside.isFile() ? new Stamp(beside.length(), beside.lastModified()) : null;
        } catch (IllegalArgumentException noName) {
            return null;
        }
    }

    private static PriorityQueue<RawLibraryCandidate> selectRawLibraryCandidates(
            File[] files, int retainedLimit) {
        PriorityQueue<RawLibraryCandidate> retained = new PriorityQueue<>(
                retainedLimit, RAW_LIBRARY_CUTOFF_WORST_FIRST);
        for (int index = 0; index < files.length; index++) {
            File file = files[index];
            long modifiedMillis = file.lastModified();
            if (!file.isFile() || !AndroidStorageContract.isSupportedImageName(file.getName())) {
                continue;
            }
            retainRawLibraryCandidate(
                    retained,
                    new RawLibraryCandidate(file, modifiedMillis, index),
                    retainedLimit);
        }
        return retained;
    }

    private static void retainRawLibraryCandidate(
            PriorityQueue<RawLibraryCandidate> retained,
            RawLibraryCandidate candidate,
            int retainedLimit) {
        if (retained.size() < retainedLimit) {
            retained.add(candidate);
            return;
        }
        RawLibraryCandidate cutoff = retained.peek();
        if (cutoff != null && RAW_LIBRARY_CUTOFF_WORST_FIRST.compare(candidate, cutoff) > 0) {
            retained.poll();
            retained.add(candidate);
        }
    }

    @Override
    public String normalizeFolder(String folder) throws Exception {
        File resolved = AndroidStorageContract.libraryFolder(rawLibraryDirectory(), folder);
        if (!resolved.isDirectory()) {
            throw new IllegalArgumentException("The selected RAW library folder does not exist");
        }
        return AndroidStorageContract.relativeLibraryFolder(rawLibraryDirectory(), resolved);
    }

    @Override
    public String createFolder(String parentPath, String requestedName) throws Exception {
        File root = rawLibraryDirectory();
        File parent = AndroidStorageContract.libraryFolder(root, parentPath);
        if (!parent.isDirectory()) {
            throw new IllegalArgumentException("The parent RAW library folder does not exist");
        }
        String name = AndroidStorageContract.safeFolderName(requestedName);
        File folder = new File(parent, name);
        if (folder.exists()) {
            throw new IllegalStateException(name + " already exists");
        }
        if (!folder.mkdir()) {
            throw new IllegalStateException("Android storage could not create folder " + name);
        }
        return AndroidStorageContract.relativeLibraryFolder(root, folder);
    }

    @Override
    public void verify(Uri rawUri, String expectedDisplayName) throws Exception {
        if (rawUri.getPath() == null || expectedDisplayName == null) {
            throw new IllegalArgumentException("The RAW library URI is invalid");
        }
        File raw = new File(rawUri.getPath());
        if (!AndroidStorageContract.isAllowedRawFile(
                raw, expectedDisplayName, rawLibraryDirectory())) {
            throw new IllegalArgumentException("The RAW is outside CalibRaw's library");
        }
    }

    @Override
    public ParcelFileDescriptor openDescriptor(Uri uri) throws Exception {
        if (ContentResolver.SCHEME_FILE.equals(uri.getScheme())) {
            return ParcelFileDescriptor.open(
                    new File(uri.getPath()), ParcelFileDescriptor.MODE_READ_ONLY);
        }
        return storage.getContentResolver().openFileDescriptor(uri, "r");
    }

    @Override
    public InputStream openInput(Uri uri) throws Exception {
        if (ContentResolver.SCHEME_FILE.equals(uri.getScheme())) {
            return new FileInputStream(new File(uri.getPath()));
        }
        return storage.getContentResolver().openInputStream(uri);
    }

    @Override
    public Stored store(
            InputStream input, String requestedName, String folder, boolean bringsCompanions)
            throws Exception {
        File directory = directoryOf(folder);
        String name = AndroidStorageContract.safeRawName(requestedName);
        File destination = bringsCompanions
                ? AndroidStorageContract.uniqueFileWithCompanions(directory, name)
                : AndroidStorageContract.uniqueFile(directory, name);
        File partial = AndroidStorageContract.uniqueFile(
                directory,
                AndroidStorageContract.importPartialName(destination.getName()));
        boolean completed = false;
        try {
            try (FileOutputStream output = new FileOutputStream(partial)) {
                BoundedStreams.copy(
                        input,
                        output,
                        MAX_RAW_IMPORT_BYTES,
                        StorageManager.storageLimitMessage(MAX_RAW_IMPORT_BYTES));
                output.getFD().sync();
            }
            if (!partial.renameTo(destination)) {
                throw new IllegalStateException(
                        "Could not publish the imported RAW in " + directory);
            }
            completed = true;
            return new Stored(Uri.fromFile(destination), destination.getName());
        } finally {
            if (!completed) {
                StorageManager.deleteRawTemporaryFile(partial, "incomplete RAW import");
            }
        }
    }

    @Override
    public List<Integer> virtualCopies(Uri rawUri, String displayName) {
        List<String> names =
                AndroidStorageContract.namesIn(new File(rawUri.getPath()).getParentFile());
        return CompanionName.virtualCopies(names)
                .getOrDefault(displayName, Collections.emptyList());
    }

    @Override
    public Uri rename(Uri rawUri, String displayName, String requestedName) {
        File parent = new File(rawUri.getPath()).getParentFile();
        File destination = new File(parent, requestedName);
        List<String> names = AndroidStorageContract.namesIn(parent);
        if (destination.exists() || CompanionName.anyKeptOfPhoto(names, requestedName)) {
            throw new IllegalStateException(requestedName + " already exists");
        }
        // Rejects a name no companion can have before anything takes it.
        AndroidStorageContract.sidecarDisplayName(requestedName);
        List<CompanionName> companions = CompanionName.allOfPhoto(names, displayName);
        String xmp = AndroidStorageContract.basenameXmpToRename(
                names, displayName, requestedName);

        // The photo itself, then what cannot be made again: all of it moves, or none.
        ArrayList<String> suffixes = new ArrayList<>();
        suffixes.add("");
        for (CompanionName companion : companions) {
            if (!companion.isRegenerated()) {
                suffixes.add(companion.versionSuffix());
            }
        }
        for (int index = 0; index < suffixes.size(); index++) {
            String suffix = suffixes.get(index);
            if (moveBeside(parent, displayName + suffix, requestedName + suffix)) {
                continue;
            }
            // Each is undone on its own, so one that fails still lets the photo get its name back.
            boolean restored = true;
            for (String moved : suffixes.subList(0, index)) {
                restored &= moveBeside(parent, requestedName + moved, displayName + moved);
            }
            throw new IllegalStateException(
                    "Android storage could not rename " + displayName + suffix
                            + (restored ? "" : ", and undoing the rename failed"));
        }
        for (CompanionName companion : companions) {
            String suffix = companion.versionSuffix();
            // The app can produce this file again, so a failed move only costs running that again.
            if (companion.isRegenerated()
                    && !moveBeside(parent, displayName + suffix, requestedName + suffix)) {
                Log.w(LOG_TAG, "Renamed RAW but could not keep its " + suffix);
            }
        }
        if (xmp != null
                && !moveBeside(
                        parent, xmp, AndroidStorageContract.xmpDisplayName(requestedName, true))) {
            Log.w(LOG_TAG, "Renamed RAW but could not take its XMP along");
        }
        return Uri.fromFile(destination);
    }

    private static boolean moveBeside(File parent, String name, String newName) {
        return new File(parent, name).renameTo(new File(parent, newName));
    }

    @Override
    public void delete(Uri rawUri, String displayName) {
        File raw = new File(rawUri.getPath());
        List<CompanionName> companions = CompanionName.allOfPhoto(
                AndroidStorageContract.namesIn(raw.getParentFile()), displayName);
        if (raw.exists() && !raw.delete()) {
            throw new IllegalStateException("Could not delete the RAW file");
        }
        for (CompanionName companion : companions) {
            try {
                removeCompanion(rawUri, displayName, companion.versionSuffix());
            } catch (Exception error) {
                Log.w(LOG_TAG, "Deleted RAW but could not clean up beside it", error);
            }
        }
    }

    @Override
    public void deleteEdits(Uri rawUri, String displayName, int copy) {
        for (String suffix : AndroidStorageContract.VERSION_SUFFIXES) {
            removeCompanion(rawUri, displayName, CompanionName.versionSuffix(copy, suffix));
        }
    }

    @Override
    public InputStream openSidecar(Uri rawUri, String displayName, String suffix)
            throws Exception {
        File sidecar = companionFile(rawUri, displayName, suffix);
        return sidecar.isFile() ? new FileInputStream(sidecar) : null;
    }

    @Override
    public String publishSidecar(File cached, Uri rawUri, String displayName, String suffix)
            throws Exception {
        return AndroidStorageContract.publishAtomically(
                cached,
                new File(rawUri.getPath()).getParentFile(),
                AndroidStorageContract.companionDisplayName(displayName, suffix),
                MAX_SIDECAR_BYTES);
    }

    @Override
    public InputStream openXmp(Uri rawUri, String displayName, boolean basename)
            throws Exception {
        File xmp = new File(
                new File(rawUri.getPath()).getParentFile(),
                AndroidStorageContract.xmpDisplayName(displayName, basename));
        return xmp.isFile() ? new FileInputStream(xmp) : null;
    }

    @Override
    public void publishXmp(File cached, Uri rawUri, String displayName, boolean basename)
            throws Exception {
        AndroidStorageContract.publishAtomically(
                cached,
                new File(rawUri.getPath()).getParentFile(),
                AndroidStorageContract.xmpDisplayName(displayName, basename),
                MAX_XMP_BYTES);
    }

    // Native code reads and writes companions directly: they are too large to stage through the
    // cache directory like the sidecar, so fetching and publishing have nothing to do here.
    @Override
    public String companionPath(Uri rawUri, String displayName, String suffix) {
        return companionFile(rawUri, displayName, suffix).getAbsolutePath();
    }

    @Override
    public void fetchCompanion(Uri rawUri, String displayName, String suffix) {}

    @Override
    public void publishCompanion(Uri rawUri, String displayName, String suffix) {}

    @Override
    public void removeCompanion(Uri rawUri, String displayName, String suffix) {
        File companion = companionFile(rawUri, displayName, suffix);
        if (companion.exists() && !companion.delete()) {
            throw new IllegalStateException("Could not remove " + companion);
        }
    }

    @Override
    public boolean hasCompanion(Uri rawUri, String displayName, String suffix) {
        return companionFile(rawUri, displayName, suffix).isFile();
    }

    private static File companionFile(Uri rawUri, String displayName, String suffix) {
        return new File(
                new File(rawUri.getPath()).getParentFile(),
                AndroidStorageContract.companionDisplayName(displayName, suffix));
    }

    private File externalMediaRootDirectory() {
        File[] mediaDirectories = storage.getExternalMediaDirs();
        if (mediaDirectories != null) {
            for (File directory : mediaDirectories) {
                if (directory != null) {
                    return directory;
                }
            }
        }
        throw new IllegalStateException("Android shared media storage is unavailable");
    }

    private File rawLibraryDirectory() {
        File directory = AndroidStorageContract.rawLibraryDirectory(externalMediaRootDirectory());
        if (!directory.isDirectory() && !directory.mkdirs()) {
            throw new IllegalStateException("Could not create " + directory);
        }
        File noMedia = AndroidStorageContract.noMediaMarker(directory);
        try {
            if (!noMedia.exists() && !noMedia.createNewFile()) {
                Log.w(LOG_TAG, "Could not create .nomedia marker in " + directory);
            }
        } catch (Exception error) {
            Log.w(LOG_TAG, "Could not create .nomedia marker in " + directory, error);
        }
        return directory;
    }

    private File directoryOf(String folder) {
        try {
            File directory = AndroidStorageContract.libraryFolder(rawLibraryDirectory(), folder);
            if (!directory.isDirectory()) {
                throw new IllegalStateException("The selected RAW library folder no longer exists");
            }
            return directory;
        } catch (RuntimeException error) {
            throw error;
        } catch (Exception error) {
            throw new IllegalStateException("The selected RAW library folder is invalid", error);
        }
    }

    // The heap head is the record the old stable millisecond sort would drop first:
    // oldest mtime, then latest position in the original listFiles() result.
    private static final Comparator<RawLibraryCandidate> RAW_LIBRARY_CUTOFF_WORST_FIRST =
            (left, right) -> {
                int modifiedOrder = Long.compare(left.modifiedMillis, right.modifiedMillis);
                return modifiedOrder != 0
                        ? modifiedOrder
                        : Integer.compare(right.enumerationOrder, left.enumerationOrder);
            };

    private static final class RawLibraryCandidate {
        final File file;
        final long modifiedMillis;
        final int enumerationOrder;

        RawLibraryCandidate(File file, long modifiedMillis, int enumerationOrder) {
            this.file = file;
            this.modifiedMillis = modifiedMillis;
            this.enumerationOrder = enumerationOrder;
        }
    }
}
