package de.duecki.calibraw;

import android.util.Log;

import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.nio.charset.StandardCharsets;
import java.nio.file.AtomicMoveNotSupportedException;
import java.nio.file.Files;
import java.nio.file.StandardCopyOption;
import java.security.MessageDigest;
import java.util.Arrays;
import java.util.Collection;
import java.util.Collections;
import java.util.HashSet;
import java.util.List;
import java.util.Locale;
import java.util.Set;
import java.util.function.Predicate;

final class AndroidStorageContract {
    private static final String LOG_TAG = "CalibRaw";

    static final String RAW_LIBRARY_DIRECTORY_NAME = ".library";
    static final int MAX_RAW_NAME_BYTES = 220;
    static final int MAX_EXPORT_NAME_BYTES = 240;
    static final String SIDECAR_SUFFIX = ".calibraw";
    static final String AI_DENOISE_SUFFIX = ".calibraw-denoise";
    static final String PEOPLE_ANALYSIS_SUFFIX = ".calibraw-people";
    /** The files of one version of a photo's edits. */
    static final String[] VERSION_SUFFIXES = {
            SIDECAR_SUFFIX, AI_DENOISE_SUFFIX, PEOPLE_ANALYSIS_SUFFIX
    };
    /**
     * The XMP sidecar other photo apps keep beside a photo. The one named after the photo's full
     * name belongs to it alone, so it is renamed and deleted with it, as on desktop
     * (calibraw_core::sidecar::raw_companion_paths). The one named without the photo's extension
     * is renamed with the last photo of that name ({@link #basenameXmpToRename}).
     */
    static final String XMP_SUFFIX = ".xmp";
    /**
     * What the names of the files kept beside a photo add to its name. Matches
     * calibraw_core::sidecar::RAW_COMPANION_SUFFIXES; change both together.
     */
    private static final String[] COMPANION_SUFFIXES = {
            SIDECAR_SUFFIX, AI_DENOISE_SUFFIX, PEOPLE_ANALYSIS_SUFFIX, XMP_SUFFIX
    };

    // Keep in sync with SUPPORTED_RAW_EXTENSIONS and SUPPORTED_RENDERED_EXTENSIONS
    // in calibraw-core.
    private static final Set<String> RAW_SUFFIXES = new HashSet<>(Arrays.asList(
            "3fr", "ari", "arw", "bay", "bmq", "cap", "cine", "cr2", "cr3", "crw",
            "cs1", "dc2", "dcr", "dcs", "dng", "drf", "eip", "erf", "fff", "gpr",
            "iiq", "k25", "kc2", "kdc", "mdc", "mef", "mos", "mrw", "nef", "nefx",
            "nrw", "obm", "orf", "pef", "ptx", "pxn", "qtk", "raf", "raw", "rdc",
            "rw2", "rwl", "rwz", "sr2", "srf", "srw", "sti", "tif", "tiff"));
    private static final Set<String> RENDERED_IMAGE_SUFFIXES = new HashSet<>(Arrays.asList(
            "jpg", "jpeg", "jpe", "png"));

    private AndroidStorageContract() {}

    static File rawLibraryDirectory(File externalMediaRoot) {
        return new File(externalMediaRoot, RAW_LIBRARY_DIRECTORY_NAME);
    }

    static File noMediaMarker(File rawLibraryDirectory) {
        return new File(rawLibraryDirectory, ".nomedia");
    }

    static String safeFolderName(String requestedName) {
        String name = requestedName == null ? "" : requestedName.trim();
        if (name.isEmpty()
                || ".".equals(name)
                || "..".equals(name)
                || name.startsWith(".")
                || name.indexOf('/') >= 0
                || name.indexOf('\\') >= 0
                || name.indexOf('\0') >= 0
                || name.getBytes(StandardCharsets.UTF_8).length > 240) {
            throw new IllegalArgumentException("Enter a safe folder name");
        }
        return name;
    }

    static File libraryFolder(File canonicalLibrary, String relativePath) throws Exception {
        String relative = relativePath == null ? "" : relativePath.trim();
        File root = canonicalLibrary.getCanonicalFile();
        if (relative.isEmpty()) {
            return root;
        }
        if (relative.startsWith("/") || relative.startsWith("\\")) {
            throw new IllegalArgumentException("The library folder path is invalid");
        }
        File current = root;
        for (String component : relative.replace('\\', '/').split("/", -1)) {
            if (component.isEmpty() || !safeFolderName(component).equals(component)) {
                throw new IllegalArgumentException("The library folder path is invalid");
            }
            current = new File(current, component);
        }
        File resolved = current.getCanonicalFile();
        if (!resolved.toPath().startsWith(root.toPath())) {
            throw new IllegalArgumentException("The library folder is outside CalibRaw's library");
        }
        return resolved;
    }

    static String relativeLibraryFolder(File canonicalLibrary, File folder) throws Exception {
        File root = canonicalLibrary.getCanonicalFile();
        File resolved = folder.getCanonicalFile();
        if (!resolved.toPath().startsWith(root.toPath())) {
            throw new IllegalArgumentException("The folder is outside CalibRaw's library");
        }
        return root.toPath().relativize(resolved.toPath()).toString().replace(File.separatorChar, '/');
    }

    static boolean isAllowedRawFile(File raw, String expectedDisplayName, File canonicalLibrary)
            throws Exception {
        if (raw == null || expectedDisplayName == null) {
            return false;
        }
        File canonicalRaw = raw.getCanonicalFile();
        File parent = canonicalRaw.getParentFile();
        File canonicalLibraryRoot = canonicalLibrary.getCanonicalFile();
        return expectedDisplayName.equals(canonicalRaw.getName())
                && parent != null
                && parent.toPath().startsWith(canonicalLibraryRoot.toPath());
    }

    static String safeRawName(String requestedName) {
        return truncateUtf8PreservingExtension(sanitizeRawName(requestedName), MAX_RAW_NAME_BYTES);
    }

    private static String sanitizeRawName(String requestedName) {
        String name = requestedName == null ? "imported.raw" : requestedName.trim();
        name = name.replace('/', '_').replace('\\', '_').replace('\0', '_');
        return name.isEmpty() ? "imported.raw" : name;
    }

    /** Whether the library can hold and edit this file: a RAW, TIFF, JPEG or PNG photo. */
    static boolean isSupportedImageName(String displayName) {
        if (displayName == null) {
            return false;
        }
        int dot = displayName.lastIndexOf('.');
        if (dot < 0 || dot >= displayName.length() - 1) {
            return false;
        }
        String suffix = displayName.substring(dot + 1).toLowerCase(Locale.ROOT);
        return RAW_SUFFIXES.contains(suffix) || RENDERED_IMAGE_SUFFIXES.contains(suffix);
    }

    static String sidecarDisplayName(String rawDisplayName) {
        return companionDisplayName(rawDisplayName, SIDECAR_SUFFIX);
    }

    /**
     * The photo's XMP sidecar, named as other photo apps name it: after its full name
     * ("IMG_0001.CR3.xmp", darktable and digiKam), or with {@code basename} after its name
     * without the extension ("IMG_0001.xmp", Lightroom and Capture One). Matches
     * calibraw_core::sidecar::xmp_review::XmpSidecarName; change both together.
     */
    static String xmpDisplayName(String rawDisplayName, boolean basename) {
        if (!basename) {
            return companionDisplayName(rawDisplayName, XMP_SUFFIX);
        }
        return withoutExtension(companionDisplayName(rawDisplayName, "")) + XMP_SUFFIX;
    }

    private static String withoutExtension(String name) {
        int dot = name.lastIndexOf('.');
        return dot > 0 ? name.substring(0, dot) : name;
    }

    static String companionDisplayName(String rawDisplayName, String suffix) {
        String name = sanitizeRawName(rawDisplayName);
        if (!name.equals(rawDisplayName)
                || name.getBytes(StandardCharsets.UTF_8).length > 240) {
            throw new IllegalArgumentException("The RAW name cannot be used for a sidecar");
        }
        return name + suffix;
    }

    /** What makes {@code name} that of a file kept beside a photo, or null for any other name. */
    static String companionSuffix(String name) {
        for (String suffix : COMPANION_SUFFIXES) {
            int start = name.length() - suffix.length();
            if (name.regionMatches(true, start, suffix, 0, suffix.length())) {
                return suffix;
            }
        }
        return null;
    }

    /** Whether the file {@code name} is kept beside the photo {@code photoName}. */
    static boolean isCompanionOf(String name, String photoName) {
        return CompanionName.isOfPhoto(name, photoName) || isBasenameXmpOf(name, photoName);
    }

    /**
     * Whether {@code name} is the XMP sidecar named after {@code photoName} without its
     * extension, which photos of the same name share.
     */
    static boolean isBasenameXmpOf(String name, String photoName) {
        int dot = photoName.lastIndexOf('.');
        return dot > 0 && name.equalsIgnoreCase(photoName.substring(0, dot) + XMP_SUFFIX);
    }

    /**
     * The XMP sidecar among the {@code names} of a folder that is renamed with {@code photoName}
     * to {@code requestedName}: the one named after the photo without its extension, unless
     * another photo there shares it. Null when there is none to rename.
     *
     * @throws IllegalStateException when the photo would take an XMP that is there for its own
     */
    static String basenameXmpToRename(
            Collection<String> names, String photoName, String requestedName) {
        if (withoutExtension(photoName).equals(withoutExtension(requestedName))) {
            return null;
        }
        String xmp = null;
        String taken = null;
        boolean shared = false;
        boolean joins = false;
        for (String name : names) {
            if (isBasenameXmpOf(name, photoName)) {
                xmp = name;
            } else if (isBasenameXmpOf(name, requestedName)) {
                taken = name;
            } else if (!name.equals(photoName) && isSupportedImageName(name)) {
                String other = withoutExtension(name);
                shared |= other.equalsIgnoreCase(withoutExtension(photoName));
                joins |= other.equalsIgnoreCase(withoutExtension(requestedName));
            }
        }
        // An XMP that is another photo's stays shared with the photo that joins it.
        if (xmp != null && taken != null && (!shared || !joins)) {
            throw new IllegalStateException(taken + " already exists");
        }
        return shared ? null : xmp;
    }

    static String importPartialName(String destinationName) {
        return ".calibraw-import-" + destinationName + ".part";
    }

    /** Where a linked folder's replacement for {@code name} is written. */
    static String linkedSwapPartName(String name) {
        return ".calibraw-sidecar-" + name + ".part";
    }

    /** The name a {@link #linkedSwapPartName} replaces, or null for any other name. */
    static String linkedSwapPartTarget(String partName) {
        String prefix = ".calibraw-sidecar-";
        String suffix = ".part";
        return partName != null
                        && partName.length() > prefix.length() + suffix.length()
                        && partName.startsWith(prefix)
                        && partName.endsWith(suffix)
                ? partName.substring(prefix.length(), partName.length() - suffix.length())
                : null;
    }

    /** Where {@code name} waits while its replacement takes its name. */
    static String linkedSwapOldName(String name) {
        return ".calibraw-sidecar-" + name + ".old";
    }

    /** A name {@link #linkedSwapPartName} or {@link #linkedSwapOldName} made. */
    static boolean isLinkedSwapName(String name) {
        return name != null
                && name.startsWith(".calibraw-sidecar-")
                && (name.endsWith(".part") || name.endsWith(".old"));
    }

    static String sha256Hex(String text) throws Exception {
        byte[] digest = MessageDigest.getInstance("SHA-256")
                .digest(text.getBytes(StandardCharsets.UTF_8));
        StringBuilder hex = new StringBuilder(digest.length * 2);
        for (byte value : digest) {
            hex.append(String.format(Locale.ROOT, "%02x", value));
        }
        return hex.toString();
    }

    /** Returns the requested file name, adding a numeric suffix when needed. */
    static File uniqueFile(File directory, String displayName) {
        return uniqueFile(directory, displayName, File::exists);
    }

    /**
     * Returns the requested name for a photo, adding a numeric suffix when the name is taken or
     * a file kept beside a photo of that name is there.
     */
    static File uniqueFileWithCompanions(File directory, String displayName) {
        List<String> names = namesIn(directory);
        return uniqueFile(
                directory,
                displayName,
                candidate -> candidate.exists()
                        || CompanionName.anyOfPhoto(names, candidate.getName()));
    }

    /** What {@code directory} holds; nothing when it cannot be read. */
    static List<String> namesIn(File directory) {
        String[] names = directory.list();
        return names == null ? Collections.emptyList() : Arrays.asList(names);
    }

    private static File uniqueFile(File directory, String displayName, Predicate<File> isTaken) {
        File candidate = new File(directory, displayName);
        if (!isTaken.test(candidate)) {
            return candidate;
        }
        int dot = displayName.lastIndexOf('.');
        String stem = dot > 0 ? displayName.substring(0, dot) : displayName;
        String extension = dot > 0 ? displayName.substring(dot) : "";
        for (int suffix = 1; ; suffix++) {
            candidate = new File(directory, stem + "-" + suffix + extension);
            if (!isTaken.test(candidate)) {
                return candidate;
            }
        }
    }

    static boolean isLibraryTemporaryFileName(String name) {
        if (name == null || !name.endsWith(".part")) {
            return false;
        }
        return name.startsWith(".calibraw-import-")
                || name.startsWith(".calibraw-sidecar-");
    }

    static String exportRelativePath(String picturesDirectory) {
        return picturesDirectory + "/CalibRaw";
    }

    static String exportLocation(String picturesDirectory, String displayName) {
        return exportRelativePath(picturesDirectory) + "/" + displayName;
    }

    /**
     * "{relativePath}/{displayName}" for a MediaStore item, or "" when either column is missing.
     * MediaStore reports relative paths with a trailing slash.
     */
    static String mediaStoreLocation(String relativePath, String displayName) {
        if (relativePath == null || displayName == null || displayName.isEmpty()) {
            return "";
        }
        int end = relativePath.length();
        while (end > 0 && relativePath.charAt(end - 1) == '/') {
            end--;
        }
        return end == 0 ? displayName : relativePath.substring(0, end) + "/" + displayName;
    }

    static String normalizeExportMimeType(String mimeType) {
        if ("video/mp4".equalsIgnoreCase(mimeType)) {
            return "video/mp4";
        }
        if ("image/jpeg".equalsIgnoreCase(mimeType)) {
            return "image/jpeg";
        }
        if ("image/jxl".equalsIgnoreCase(mimeType)) {
            return "image/jxl";
        }
        if ("image/tiff".equalsIgnoreCase(mimeType)) {
            return "image/tiff";
        }
        return "image/png";
    }

    static String safeImageName(String requestedName, String mimeType) {
        boolean jpeg = "image/jpeg".equalsIgnoreCase(mimeType);
        boolean jxl = "image/jxl".equalsIgnoreCase(mimeType);
        boolean tiff = "image/tiff".equalsIgnoreCase(mimeType);
        String extension = "video/mp4".equalsIgnoreCase(mimeType)
                ? ".mp4" : jpeg ? ".jpg" : jxl ? ".jxl" : tiff ? ".tif" : ".png";
        String fallback = "CalibRaw-export" + extension;
        String name = requestedName == null ? fallback : requestedName;
        name = name.replaceAll("[^A-Za-z0-9._-]", "_");
        if (name.isEmpty()) {
            name = fallback;
        }
        String lower = name.toLowerCase(Locale.ROOT);
        if (jpeg) {
            if (!lower.endsWith(".jpg") && !lower.endsWith(".jpeg")) {
                name += extension;
            }
        } else if (tiff) {
            if (!lower.endsWith(".tif") && !lower.endsWith(".tiff")) {
                name += extension;
            }
        } else if (!lower.endsWith(extension)) {
            name += extension;
        }
        return truncateUtf8PreservingExtension(name, MAX_EXPORT_NAME_BYTES);
    }

    static String truncateUtf8PreservingExtension(String name, int maximumBytes) {
        if (name.getBytes(StandardCharsets.UTF_8).length <= maximumBytes) {
            return name;
        }
        int dot = name.lastIndexOf('.');
        if (dot <= 0) {
            return truncateUtf8(name, maximumBytes);
        }
        String extension = name.substring(dot);
        int extensionBytes = extension.getBytes(StandardCharsets.UTF_8).length;
        if (extensionBytes >= maximumBytes) {
            return truncateUtf8(name, maximumBytes);
        }
        return truncateUtf8(name.substring(0, dot), maximumBytes - extensionBytes) + extension;
    }

    private static String truncateUtf8(String value, int maximumBytes) {
        StringBuilder truncated = new StringBuilder(value.length());
        int bytes = 0;
        for (int offset = 0; offset < value.length(); ) {
            int codePoint = value.codePointAt(offset);
            String character = new String(Character.toChars(codePoint));
            int characterBytes = character.getBytes(StandardCharsets.UTF_8).length;
            if (bytes + characterBytes > maximumBytes) {
                break;
            }
            truncated.append(character);
            bytes += characterBytes;
            offset += Character.charCount(codePoint);
        }
        return truncated.toString();
    }

    /** Replaces {@code name} in {@code directory} with a copy of {@code cached}. */
    static String publishAtomically(
            File cached,
            File directory,
            String name,
            long maximumBytes) throws Exception {
        if (!directory.isDirectory() && !directory.mkdirs()) {
            throw new IllegalStateException("Could not create " + directory);
        }
        File destination = new File(directory, name);
        File temporary = File.createTempFile(".calibraw-sidecar-", ".part", directory);
        boolean published = false;
        try {
            try (FileInputStream input = new FileInputStream(cached);
                 FileOutputStream output = new FileOutputStream(temporary)) {
                BoundedStreams.copy(
                        input,
                        output,
                        maximumBytes,
                        "File exceeds the allowed size");
                output.getFD().sync();
            }
            try {
                Files.move(
                        temporary.toPath(),
                        destination.toPath(),
                        StandardCopyOption.ATOMIC_MOVE,
                        StandardCopyOption.REPLACE_EXISTING);
            } catch (AtomicMoveNotSupportedException unsupported) {
                Files.move(
                        temporary.toPath(),
                        destination.toPath(),
                        StandardCopyOption.REPLACE_EXISTING);
            }
            published = true;
            return destination.getAbsolutePath();
        } finally {
            if (!published) {
                try {
                    if (!temporary.delete() && temporary.exists()) {
                        Log.w(
                                LOG_TAG,
                                "Could not delete unpublished sidecar temporary file; "
                                        + "the RAW library scavenger will retry: " + temporary);
                    }
                } catch (RuntimeException error) {
                    Log.w(
                            LOG_TAG,
                            "Could not delete unpublished sidecar temporary file; "
                                    + "the RAW library scavenger will retry: " + temporary,
                            error);
                }
            }
        }
    }

}
