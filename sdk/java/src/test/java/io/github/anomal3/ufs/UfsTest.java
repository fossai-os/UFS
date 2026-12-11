package io.github.anomal3.ufs;

import com.google.gson.JsonArray;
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
            java.util.function.Consumer<Ufs.Event> handler = events::add;
            a.onEvent(handler);
            JsonObject v = a.call("vault.create", Ufs.args("storage", st, "name", "Дом", "password", "pw", "insecure_fast_kdf", true)).getAsJsonObject();
            String vault = v.get("vault").getAsString();
            assertEquals(24, v.get("recovery_phrase").getAsString().split(" ").length);
            String folder = a.addFolder(vault, fa.toString(), "Docs");
            Files.writeString(fa.resolve("hello.txt"), "привет", StandardCharsets.UTF_8);
            a.callAsync("sync.now", Ufs.args("vault", vault)).get(30, TimeUnit.SECONDS);

            assertEquals("wrong_secret", assertThrows(UfsException.class, () -> b.openVault(st, "bad")).code());
            assertThrows(IllegalArgumentException.class, () -> b.openVault(st, "pw", "phrase", null));
            assertEquals(vault, b.openVault(st, "pw"));
            b.unlockVault(vault, "pw"); // already open: no-op
            assertEquals("Docs", b.folders(vault).get(0).getAsJsonObject().get("name").getAsString());
            assertNull(b.connectFolder(vault, folder, fb.toString()));
            b.syncNow(vault);
            assertEquals("привет", Files.readString(fb.resolve("hello.txt"), StandardCharsets.UTF_8));
            assertEquals(2, b.devices(vault).size());
            assertEquals(vault, b.vault(vault).get("vault").getAsString());

            // the file is replaced by the other computer: the old local version goes to the history
            Files.writeString(fa.resolve("hello.txt"), "v2");
            a.syncNow(vault);
            b.syncNow(vault);
            assertEquals("v2", Files.readString(fb.resolve("hello.txt")));
            JsonArray hist = b.history(vault, folder, "hello.txt");
            assertEquals(1, hist.size());
            JsonObject h = hist.get(0).getAsJsonObject();
            assertEquals("replaced", h.get("reason").getAsString());
            Path restored = Path.of(b.restore(vault, h.get("id").getAsLong()));
            assertNotEquals(fb.resolve("hello.txt"), restored);
            assertEquals("привет", Files.readString(restored, StandardCharsets.UTF_8));
            b.syncNow(vault);
            a.syncNow(vault);

            Files.writeString(fa.resolve("hello.txt"), "A");
            Files.writeString(fb.resolve("hello.txt"), "BB");
            a.syncNow(vault);
            b.syncNow(vault);
            JsonObject q = b.questions(vault).get(0).getAsJsonObject();
            assertEquals("file_conflict", q.get("kind").getAsString());
            b.answer(vault, q.get("id").getAsString(), "keep_both");
            b.syncNow(vault);
            try (var s = Files.list(fb)) {
                assertEquals(3, s.count()); // hello.txt, its conflict copy, the restored version
            }

            // other access data must open the same vault; otherwise the old data stays
            assertThrows(UfsException.class, () -> a.setStorage(vault, Storage.memory("java-other-" + UUID.randomUUID())));
            a.setStorage(vault, st);
            a.syncNow(vault);

            assertTrue(a.testStorage(st).get("has_vault").getAsBoolean());
            assertTrue(a.capacity(vault).isJsonObject());
            assertTrue(a.syncStatus().has("running"));
            assertEquals(11, a.setSettings(java.util.Map.of("poll_fast_s", 11)).get("poll_fast_s").getAsInt());
            assertEquals(11, a.settings().get("poll_fast_s").getAsInt());
            a.pauseFolder(vault, folder, true);
            a.pauseFolder(vault, folder, false);
            a.knownFolders();

            String phrase = a.renewRecoveryPhrase(vault);
            assertEquals(24, phrase.split(" ").length);
            try (Ufs c = open("PC-C")) {
                assertThrows(UfsException.class, () -> c.openVaultWithRecoveryPhrase(st, v.get("recovery_phrase").getAsString()));
                assertEquals(vault, c.openVaultWithRecoveryPhrase(st, phrase));
                assertEquals(1, c.vaults().size());
            }
            assertTrue(events.stream().anyMatch(e -> e.name().equals("vault.opened")));
            assertTrue(a.removeEventHandler(handler));
            assertFalse(a.removeEventHandler(handler));
            int n = events.size();
            a.syncNow(vault);
            assertEquals(n, events.size());
        }
    }
}
