package de.duecki.calibraw;

import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

/**
 * The name of a file kept beside a photo, taken apart: "IMG_0001.CR3.calibraw" holds the edits of
 * "IMG_0001.CR3", and "IMG_0001.CR3.vc2.calibraw" those of its virtual copy 2. Matches
 * calibraw_core::sidecar::virtual_copy; change both together.
 */
final class CompanionName {
    /** The versioned part: the photo's name, then the number of the virtual copy. */
    private static final Pattern COPY_OF = Pattern.compile("(.+)\\.vc([1-9][0-9]{0,4})");
    /** Native code keeps the number in 16 bits. */
    private static final int LAST_COPY = 0xffff;

    final String photo;
    /** The number of the virtual copy the file belongs to, or 0 for the photo's own edits. */
    final int copy;
    /** One of {@link AndroidStorageContract}'s suffixes, whatever the case of the file's own. */
    final String suffix;

    private CompanionName(String photo, int copy, String suffix) {
        this.photo = photo;
        this.copy = copy;
        this.suffix = suffix;
    }

    /** The parts of {@code name}, or null when it is not that of a file kept beside a photo. */
    static CompanionName parse(String name) {
        String suffix = AndroidStorageContract.companionSuffix(name);
        if (suffix == null) {
            return null;
        }
        String version = name.substring(0, name.length() - suffix.length());
        // XMP describes the photo, so virtual copies have none.
        if (!AndroidStorageContract.XMP_SUFFIX.equals(suffix)) {
            Matcher copyOf = COPY_OF.matcher(version);
            if (copyOf.matches()) {
                int copy = Integer.parseInt(copyOf.group(2));
                if (copy <= LAST_COPY) {
                    return new CompanionName(copyOf.group(1), copy, suffix);
                }
            }
        }
        return new CompanionName(version, 0, suffix);
    }

    /** What the name of the {@code suffix} file of version {@code copy} adds to the photo's. */
    static String versionSuffix(int copy, String suffix) {
        return copy == 0 ? suffix : ".vc" + copy + suffix;
    }

    /** What this name adds to the photo's. */
    String versionSuffix() {
        return versionSuffix(copy, suffix);
    }

    /** Whether the app makes the file again when it is lost. */
    boolean isRegenerated() {
        return !AndroidStorageContract.SIDECAR_SUFFIX.equals(suffix)
                && !AndroidStorageContract.XMP_SUFFIX.equals(suffix);
    }

    /**
     * Whether {@code name} is that of a file kept beside {@code photoName} alone, ignoring case
     * as shared storage does. An XMP sidecar named without the photo's extension is not.
     */
    static boolean isOfPhoto(String name, String photoName) {
        CompanionName companion = parse(name);
        return companion != null && companion.photo.equalsIgnoreCase(photoName);
    }

    /** Whether any of {@code names} is kept beside {@code photoName} alone. */
    static boolean anyOfPhoto(Iterable<String> names, String photoName) {
        for (String name : names) {
            if (isOfPhoto(name, photoName)) {
                return true;
            }
        }
        return false;
    }

    /** Whether {@code names} holds edits or XMP of {@code photoName}, which a rename must spare. */
    static boolean anyKeptOfPhoto(Iterable<String> names, String photoName) {
        for (String name : names) {
            CompanionName companion = parse(name);
            if (companion != null
                    && !companion.isRegenerated()
                    && companion.photo.equalsIgnoreCase(photoName)) {
                return true;
            }
        }
        return false;
    }

    /**
     * Those of {@code names} that go where {@code photoName} goes: the files of all its versions
     * and its own XMP sidecar, named exactly as this app names them.
     */
    static List<CompanionName> allOfPhoto(Iterable<String> names, String photoName) {
        ArrayList<CompanionName> result = new ArrayList<>();
        for (String name : names) {
            CompanionName companion = parse(name);
            if (companion != null && name.equals(photoName + companion.versionSuffix())) {
                result.add(companion);
            }
        }
        return result;
    }

    /** The virtual copies whose sidecars are among {@code names}, in order, by photo name. */
    static Map<String, List<Integer>> virtualCopies(Iterable<String> names) {
        Map<String, List<Integer>> result = new HashMap<>();
        for (String name : names) {
            if (!name.endsWith(AndroidStorageContract.SIDECAR_SUFFIX)) {
                continue;
            }
            CompanionName sidecar = parse(name);
            if (sidecar != null && sidecar.copy != 0) {
                result.computeIfAbsent(sidecar.photo, photo -> new ArrayList<>())
                        .add(sidecar.copy);
            }
        }
        for (List<Integer> copies : result.values()) {
            copies.sort(null);
        }
        return result;
    }
}
