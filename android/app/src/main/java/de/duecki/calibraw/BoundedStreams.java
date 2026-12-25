package de.duecki.calibraw;

import java.io.BufferedInputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;

final class BoundedStreams {
    private static final int BUFFER_BYTES = 256 * 1024;

    private BoundedStreams() {}

    // The one-byte fallback prevents an infinite loop on broken zero-read providers.
    static long copy(
            InputStream input,
            OutputStream output,
            long maximumBytes,
            String limitExceededMessage) throws IOException {
        if (maximumBytes < 0L) {
            throw new IllegalArgumentException("maximumBytes must not be negative");
        }
        byte[] buffer = new byte[BUFFER_BYTES];
        long copied = 0L;
        while (true) {
            int count = input.read(buffer);
            if (count < 0) {
                return copied;
            }
            if (count == 0) {
                int value = input.read();
                if (value < 0) {
                    return copied;
                }
                copied = checkedLength(copied, 1, maximumBytes, limitExceededMessage);
                output.write(value);
                continue;
            }
            copied = checkedLength(copied, count, maximumBytes, limitExceededMessage);
            output.write(buffer, 0, count);
        }
    }

    /** How a stream compares with a {@code whole} one. */
    enum Match {
        EQUAL,
        /** It ends early, and everything before that is the same. */
        PREFIX,
        DIFFERENT
    }

    static Match compare(InputStream stream, InputStream whole) throws IOException {
        InputStream left = new BufferedInputStream(stream, BUFFER_BYTES);
        InputStream right = new BufferedInputStream(whole, BUFFER_BYTES);
        while (true) {
            int value = left.read();
            int expected = right.read();
            if (value < 0) {
                return expected < 0 ? Match.EQUAL : Match.PREFIX;
            }
            if (value != expected) {
                return Match.DIFFERENT;
            }
        }
    }

    private static long checkedLength(
            long copied,
            int count,
            long maximumBytes,
            String limitExceededMessage) throws StorageLimitExceededException {
        if (count < 0 || copied > maximumBytes - count) {
            throw new StorageLimitExceededException(limitExceededMessage);
        }
        return copied + count;
    }
}

final class StorageLimitExceededException extends IllegalStateException {
    StorageLimitExceededException(String message) {
        super(message);
    }
}
