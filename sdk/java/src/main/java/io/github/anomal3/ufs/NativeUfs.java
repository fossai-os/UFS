package io.github.anomal3.ufs;

import com.sun.jna.Callback;
import com.sun.jna.Library;
import com.sun.jna.Native;
import com.sun.jna.Pointer;

import java.nio.charset.StandardCharsets;
import java.util.Map;

/** Raw C ABI of the UFS core (core/crates/ufs-ffi/include/ufs.h). */
interface NativeUfs extends Library {
    interface Cb extends Callback {
        void invoke(Pointer userData, Pointer json);
    }

    Pointer ufs_version();
    Pointer ufs_init(byte[] configJson, Cb onEvent, Pointer userData);
    Pointer ufs_last_error();
    Pointer ufs_call(Pointer handle, byte[] requestJson);
    void ufs_call_async(Pointer handle, byte[] requestJson, Cb onDone, Pointer userData);
    void ufs_free(Pointer s);
    void ufs_shutdown(Pointer handle);

    static NativeUfs load() {
        String custom = System.getenv("UFS_LIB");
        String name = custom != null && !custom.isEmpty() ? custom : "ufs";
        return Native.load(name, NativeUfs.class, Map.of(Library.OPTION_STRING_ENCODING, "UTF-8"));
    }

    static byte[] utf8z(String s) {
        byte[] b = s.getBytes(StandardCharsets.UTF_8);
        byte[] out = new byte[b.length + 1];
        System.arraycopy(b, 0, out, 0, b.length);
        return out;
    }

    static String str(Pointer p) {
        return p == null ? null : p.getString(0, "UTF-8");
    }
}
