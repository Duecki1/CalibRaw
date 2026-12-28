package de.duecki.calibraw;

import android.net.Uri;
import android.os.ParcelFileDescriptor;

import java.io.File;
import java.io.InputStream;
import java.util.ArrayList;
import java.util.List;

/**
 * Where library photos and the files kept beside them live: CalibRaw's own folder, or a folder
 * the user linked. Every photo is named by a URI this store listed and its display name. Folders
 * are "/"-separated paths relative to the store's top, which is "".
 *
 * Methods reach storage, so they are called off the Android UI thread, except where noted.
 */
interface LibraryStore {
    // Matches calibraw_core::sidecar::MAX_SIDECAR_BYTES on Android; change both together.
    long MAX_SIDECAR_BYTES = 128L * 1024L * 1024L;
    // Matches calibraw_core::sidecar::xmp_review::MAX_XMP_BYTES; change both together.
    long MAX_XMP_BYTES = 64L * 1024L * 1024L;
    /** The largest AI result kept beside a photo. */
    long MAX_COMPANION_BYTES = 8L * 1024L * 1024L * 1024L;
    int MAX_FOLDERS = 10_000;
    int MAX_FOLDER_DEPTH = 64;

    /** A file's version as a listing tells it: its size and modification time. */
    final class Stamp {
        final long bytes;
        final long modifiedMillis;

        Stamp(long bytes, long modifiedMillis) {
            this.bytes = bytes;
            this.modifiedMillis = modifiedMillis;
        }
    }

    /** A photo as listed: with its own edits, or with those of one of its virtual copies. */
    final class Document {
        final String uri;
        final String displayName;
        /** The number of the virtual copy, or 0 for the photo's own edits. */
        final int copy;
        final String displayPath;
        final long bytes;
        final long modifiedSeconds;
        /** The files kept beside the photo for these edits, each null when there is none. */
        final Stamp sidecar;
        /** The XMP sidecars {@link AndroidStorageContract#xmpDisplayName} names. */
        final Stamp xmp;
        final Stamp basenameXmp;

        Document(
                String uri,
                String displayName,
                String displayPath,
                long bytes,
                long modifiedSeconds,
                Stamp sidecar,
                Stamp xmp,
                Stamp basenameXmp) {
            this(
                    uri, displayName, 0, displayPath, bytes, modifiedSeconds,
                    sidecar, xmp, basenameXmp);
        }

        private Document(
                String uri,
                String displayName,
                int copy,
                String displayPath,
                long bytes,
                long modifiedSeconds,
                Stamp sidecar,
                Stamp xmp,
                Stamp basenameXmp) {
            this.uri = uri;
            this.displayName = displayName;
            this.copy = copy;
            this.displayPath = displayPath;
            this.bytes = bytes;
            this.modifiedSeconds = modifiedSeconds;
            this.sidecar = sidecar;
            this.xmp = xmp;
            this.basenameXmp = basenameXmp;
        }

        /** The photo with the edits of its virtual copy {@code number}, saved as {@code edits}. */
        Document virtualCopy(int number, Stamp edits) {
            // XMP describes the photo file, so a virtual copy has none.
            return new Document(
                    uri, displayName, number, displayPath, bytes, modifiedSeconds,
                    edits, null, null);
        }
    }

    final class Stored {
        final Uri uri;
        final String displayName;

        Stored(Uri uri, String displayName) {
            this.uri = uri;
            this.displayName = displayName;
        }
    }

    /** The top folder, for people to read. Reaches no storage. */
    String location();

    /** All folders below the top as "{encoded path}\t{encoded name}\n" lines, parents first. */
    String listFolders() throws Exception;

    /**
     * The newest {@code limit} photos directly in {@code folder} and their virtual copies, in no
     * particular order, with the size and modification time of each one's sidecar and XMP
     * sidecars, so the library can tell which changed without reading them.
     */
    ArrayList<Document> listDocuments(String folder, int limit) throws Exception;

    /** The canonical form of {@code folder}; rejects a path that leaves the store. */
    String normalizeFolder(String folder) throws Exception;

    /** Creates {@code name} under {@code parent} and returns the new folder's path. */
    String createFolder(String parent, String name) throws Exception;

    /** Rejects a URI that is not this store's photo called {@code displayName}. */
    void verify(Uri raw, String displayName) throws Exception;

    ParcelFileDescriptor openDescriptor(Uri raw) throws Exception;

    InputStream openInput(Uri raw) throws Exception;

    /**
     * Copies {@code input} to a new photo in {@code folder}, numbering a name already taken. With
     * {@code bringsCompanions}, a name is also taken while files kept beside a photo of that name
     * are there: the caller saves the photo's own next, or deletes the photo with what is beside
     * it when that fails, and neither may reach edits that were there before.
     */
    Stored store(InputStream input, String requestedName, String folder, boolean bringsCompanions)
            throws Exception;

    /** The numbers of the photo's virtual copies as its folder holds them now, in order. */
    List<Integer> virtualCopies(Uri raw, String displayName) throws Exception;

    /**
     * Renames a verified photo and what is kept beside it, for all its virtual copies, to a
     * validated, different name.
     */
    Uri rename(Uri raw, String displayName, String requestedName) throws Exception;

    /** Deletes a verified photo and what is kept beside it, for all its virtual copies. */
    void delete(Uri raw, String displayName) throws Exception;

    /**
     * Deletes the sidecar and derived files of virtual copy {@code copy}, or of the photo's own
     * edits for 0, leaving the photo and its other edits.
     */
    void deleteEdits(Uri raw, String displayName, int copy) throws Exception;

    // Sidecars and companions are named by what they add to the photo's name, which for those of
    // a virtual copy starts with its number (CompanionName.versionSuffix).

    /** The sidecar the photo's name with {@code suffix} names, or null when there is none. */
    InputStream openSidecar(Uri raw, String displayName, String suffix) throws Exception;

    /** Replaces that sidecar with {@code cached} and returns where it was saved. */
    String publishSidecar(File cached, Uri raw, String displayName, String suffix)
            throws Exception;

    /**
     * The photo's XMP sidecar as {@link AndroidStorageContract#xmpDisplayName} names it, or null
     * when it has none.
     */
    InputStream openXmp(Uri raw, String displayName, boolean basename) throws Exception;

    /** Replaces that XMP sidecar with {@code cached}, or creates it. */
    void publishXmp(File cached, Uri raw, String displayName, boolean basename) throws Exception;

    /** The local file native code reads and writes for this companion. Copies nothing. */
    String companionPath(Uri raw, String displayName, String suffix) throws Exception;

    /** Makes {@link #companionPath} hold the stored companion, or nothing when there is none. */
    void fetchCompanion(Uri raw, String displayName, String suffix) throws Exception;

    /** Stores what native code wrote at {@link #companionPath}. */
    void publishCompanion(Uri raw, String displayName, String suffix) throws Exception;

    void removeCompanion(Uri raw, String displayName, String suffix) throws Exception;

    boolean hasCompanion(Uri raw, String displayName, String suffix) throws Exception;
}
