package de.duecki.calibraw;

import java.io.FilterInputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.InterruptedIOException;
import java.util.function.BooleanSupplier;

/** Fails its next read once {@code cancelled} says so, which ends a copy half-way. */
final class CancellableInputStream extends FilterInputStream {
    private final BooleanSupplier cancelled;

    CancellableInputStream(InputStream input, BooleanSupplier cancelled) {
        super(input);
        this.cancelled = cancelled;
    }

    @Override
    public int read() throws IOException {
        throwIfCancelled();
        return super.read();
    }

    @Override
    public int read(byte[] buffer, int offset, int length) throws IOException {
        throwIfCancelled();
        return super.read(buffer, offset, length);
    }

    private void throwIfCancelled() throws InterruptedIOException {
        if (cancelled.getAsBoolean()) {
            throw new InterruptedIOException("The copy was cancelled");
        }
    }
}
