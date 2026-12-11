package io.github.anomal3.ufs;

import com.google.gson.JsonObject;
import org.junit.jupiter.api.Test;

import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.List;
import java.util.UUID;
import java.util.concurrent.CopyOnWriteArrayList;
import java.util.concurrent.TimeUnit;

import static org.junit.jupiter.api.Assertions.*;

/** Needs the core library: set UFS_LIB to ufs.dll / libufs.so / libufs.dylib. */
class UfsTest {
    static Ufs open(String name) throws Exception {
        return Ufs.open(new Ufs.Config().dataDir(Files.createTempDirectory("ufs-java-").toString()).secretStore("file").deviceName(name));
    }

    @Test
    void versionAndErrors() throws Exception {
        assertFalse(Ufs.nativeVersion().isEmpty());
        try (Ufs u = open("PC")) {
            assertEquals(1, u.call("version").getAsJsonObject().get("protocol").getAsInt());
            UfsException e = assertThrows(UfsException.class, () -> u.call("no.such"));
            assertEquals("unknown_command", e.code());
        }
    }

    @Test
    void twoComputers() throws Exception {
        JsonObject st = Storage.memory("java-" + UUID.randomUUID());
        Path fa = Files.createTempDirectory("ufs-fa-"), fb = Files.createTempDirectory("ufs-fb-");
        List<Ufs.Event> events = new CopyOnWriteArrayList<>();
        try (Ufs a = open("PC-A"); Ufs b = open("PC-B")) {
            a.onEvent(events::add);
            JsonObject v = a.call("vault.create", Ufs.args("storage", st, "name", "Дом", "password", "pw", "insecure_fast_kdf", true)).getAsJsonObject();
            String vault = v.get("vault").getAsString();
            assertEquals(24, v.get("recovery_phrase").getAsString().split(" ").length);
            String folder = a.addFolder(vault, fa.toString(), "Docs");
            Files.writeString(fa.resolve("hello.txt"), "привет", StandardCharsets.UTF_8);
            a.callAsync("sync.now", Ufs.args("vault", vault)).get(30, TimeUnit.SECONDS);

            assertEquals("wrong_secret", assertThrows(UfsException.class, () -> b.openVault(st, "bad")).code());
            assertEquals(vault, b.openVault(st, "pw"));
            assertEquals("Docs", b.folders(vault).get(0).getAsJsonObject().get("name").getAsString());
            assertNull(b.connectFolder(vault, folder, fb.toString()));
            b.syncNow(vault);
            assertEquals("привет", Files.readString(fb.resolve("hello.txt"), StandardCharsets.UTF_8));

            Files.writeString(fa.resolve("hello.txt"), "A");
            Files.writeString(fb.resolve("hello.txt"), "BB");
            a.syncNow(vault);
            b.syncNow(vault);
            JsonObject q = b.questions().get(0).getAsJsonObject();
            assertEquals("file_conflict", q.get("kind").getAsString());
            b.answer(vault, q.get("id").getAsString(), "keep_both", false);
            b.syncNow(vault);
            try (var s = Files.list(fb)) {
                assertEquals(2, s.count());
            }
            assertTrue(events.stream().anyMatch(e -> e.name().equals("vault.opened")));
        }
    }
}
