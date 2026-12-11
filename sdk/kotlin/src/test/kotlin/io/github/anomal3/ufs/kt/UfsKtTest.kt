package io.github.anomal3.ufs.kt

import io.github.anomal3.ufs.UfsException
import kotlinx.coroutines.async
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import kotlinx.coroutines.yield
import java.nio.file.Files
import java.util.UUID
import kotlin.io.path.listDirectoryEntries
import kotlin.io.path.readText
import kotlin.io.path.writeText
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith

// Needs the core library: set UFS_LIB to ufs.dll / libufs.so / libufs.dylib.
class UfsKtTest {
    private fun open(name: String) = UfsClient.open {
        dataDir(Files.createTempDirectory("ufs-kt-").toString()); secretStore("file"); deviceName(name)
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
                val folder = a.call("folder.add", "vault" to vault, "local_path" to fa.toString(), "name" to "Docs")!!.asJsonObject["folder"].asString
                fa.resolve("hello.txt").writeText("привет")
                a.syncNow(vault)

                val e = assertFailsWith<UfsException> { b.call("vault.open", "storage" to st, "password" to "bad") }
                assertEquals("wrong_secret", e.code())
                b.call("vault.open", "storage" to st, "password" to "pw")
                b.call("folder.connect", "vault" to vault, "folder" to folder, "local_path" to fb.toString())
                b.syncNow(vault)
                assertEquals("привет", fb.resolve("hello.txt").readText())

                fa.resolve("hello.txt").writeText("A"); fb.resolve("hello.txt").writeText("BB")
                a.syncNow(vault); b.syncNow(vault)
                val q = b.questions()[0].asJsonObject
                assertEquals("file_conflict", q["kind"].asString)
                b.answer(vault, q["id"].asString, "keep_both")
                b.syncNow(vault)
                assertEquals(2, fb.listDirectoryEntries().size)
            }
        }
    }
}
