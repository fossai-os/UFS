package io.github.anomal3.ufs;

/** Error reported by UFS. {@link #code()} is stable (see docs/api.md). */
public final class UfsException extends RuntimeException {
    private final String code;

    public UfsException(String code, String message) {
        super(code + ": " + message);
        this.code = code;
    }

    public String code() {
        return code;
    }
}
