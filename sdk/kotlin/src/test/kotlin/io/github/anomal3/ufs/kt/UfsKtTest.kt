package io.github.anomal3.ufs.kt

import io.github.anomal3.ufs.Ufs
import io.github.anomal3.ufs.UfsException
import kotlinx.coroutines.async
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import kotlinx.coroutines.yield
import java.nio.file.Files
import java.nio.file.Path
import java.util.UUID
import kotlin.io.path.listDirectoryEntries
import kotlin.io.path.readText
import kotlin.io.path.writeText
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertNotEquals
import kotlin.test.assertNull
import kotlin.test.assertTrue

// Needs the core library: set UFS_LIB to ufs.dll / libufs.so / libufs.dylib.
class UfsKtTest {
    private fun open(name: String) = UfsClient.open {
        dataDir(Files.createTempDirectory("ufs-kt-").toString()); secretStore("file"); deviceName(name)
    }

    private fun handlerCount(u: UfsClient): Int {
        val f = Ufs::class.java.getDeclaredField("handlers")
        f.isAccessible = true
        return (f.get(u.inner) as List<*>).size
    }

    @Test
    fun twoComputers() = runBlocking {
        val st = UfsStorage.memory("kt-" + UUID.randomUUID())
        val fa = Files.createTempDirectory("ufs-kt-fa"); val fb = Files.createTempDirectory("ufs-kt-fb")
        open("PC-A").use { a ->
            open("PC-B").use { b ->
                val opened = async { withTimeout(10_000) { a.events.first { it.name() == "vault.opened" } } }
                yield()
                val v = a.call("vault.create", "storage" to st, "name" to "Дом", "password" to "pw", "insecure_fast_kdf" to true)!!.asJsonObject
                val vault = v["vault"].asString
                opened.await()
                assertEquals(0, handlerCount(a)) // the Flow removed its handler
                val folder = a.addFolder(vault, fa.toString(), "Docs")
                fa.resolve("hello.txt").writeText("привет")
                a.syncNow(vault)

                val e = assertFailsWith<UfsException> { b.openVault(st, password = "bad") }
                assertEquals("wrong_secret", e.code())
                assertFailsWith<IllegalArgumentException> { b.openVault(st) }
                assertEquals(vault, b.openVault(st, password = "pw"))
                b.unlockVault(vault, password = "pw") // already open: no-op
                assertNull(b.connectFolder(vault, folder, fb.toString()))
                b.syncNow(vault)
                assertEquals("привет", fb.resolve("hello.txt").readText())
                assertEquals(2, b.devices(vault).size())
                assertEquals(vault, b.vault(vault)["vault"].asString)

                // the file is replaced by the other computer: the old local version goes to the history
                fa.resolve("hello.txt").writeText("v2")
                a.syncNow(vault); b.syncNow(vault)
                val hist = b.history(vault, folder, "hello.txt")
                assertEquals(1, hist.size())
                val h = hist[0].asJsonObject
                assertEquals("replaced", h["reason"].asString)
                val restored = Path.of(b.restore(vault, h["id"].asLong))
                assertNotEquals(fb.resolve("hello.txt"), restored)
                assertEquals("привет", restored.readText())
                b.syncNow(vault); a.syncNow(vault)

                fa.resolve("hello.txt").writeText("A"); fb.resolve("hello.txt").writeText("BB")
                a.syncNow(vault); b.syncNow(vault)
                val q = b.questions(vault)[0].asJsonObject
                assertEquals("file_conflict", q["kind"].asString)
                b.answer(vault, q["id"].asString, "keep_both")
                b.syncNow(vault)
                assertEquals(3, fb.listDirectoryEntries().size) // hello.txt, its conflict copy, the restored version

                assertFailsWith<UfsException> { a.setStorage(vault, UfsStorage.memory("kt-other-" + UUID.randomUUID())) }
                a.setStorage(vault, st)
                assertTrue(a.testStorage(st)["has_vault"].asBoolean)
                assertTrue(a.syncStatus().has("running"))
                assertEquals(12, a.setSettings(mapOf("poll_fast_s" to 12))["poll_fast_s"].asInt)

                val phrase = a.renewRecoveryPhrase(vault)
                assertEquals(24, phrase.split(" ").size)
                open("PC-C").use { c ->
                    assertEquals(vault, c.openVault(st, recoveryPhrase = phrase))
                    assertEquals(1, c.vaults().size())
                }
            }
        }
    }
}
