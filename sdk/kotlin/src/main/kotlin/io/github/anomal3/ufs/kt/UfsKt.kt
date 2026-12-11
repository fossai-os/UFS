package io.github.anomal3.ufs.kt

import com.google.gson.JsonElement
import com.google.gson.JsonObject
import io.github.anomal3.ufs.Storage
import io.github.anomal3.ufs.Ufs
import kotlinx.coroutines.channels.awaitClose
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.callbackFlow
import kotlinx.coroutines.future.await
import java.io.Closeable
import java.util.concurrent.atomic.AtomicBoolean

/**
 * UFS for Kotlin (JVM and Android): suspend functions and a [Flow] of events over the Java SDK.
 *
 * ```kotlin
 * UfsClient.open { startSync(true) }.use { ufs ->
 *     val v = ufs.call("vault.create", "storage" to UfsStorage.webdav(url, user, pass, "nextcloud"),
 *                      "name" to "Home", "password" to password)
 *     ufs.events.collect { println("${it.name} ${it.data}") }
 * }
 * ```
 */
class UfsClient private constructor(
    /** The underlying Java client. */
    val inner: Ufs,
) : Closeable {
    companion object {
        fun open(configure: Ufs.Config.() -> Unit = {}): UfsClient = UfsClient(Ufs.open(Ufs.Config().apply(configure)))

        val nativeVersion: String get() = Ufs.nativeVersion()
    }

    /** All events of this client. */
    val events: Flow<Ufs.Event> = callbackFlow {
        val active = AtomicBoolean(true)
        inner.onEvent { if (active.get()) trySend(it) }
        awaitClose { active.set(false) }
    }

    /** Runs any command of docs/api.md on a UFS thread and suspends until it finishes. */
    suspend fun call(cmd: String, vararg args: Pair<String, Any?>): JsonElement? =
        inner.callAsync(cmd, jsonArgs(*args)).await()

    /** Blocking variant for quick commands. */
    fun callBlocking(cmd: String, vararg args: Pair<String, Any?>): JsonElement? = inner.call(cmd, jsonArgs(*args))

    suspend fun syncNow(vault: String? = null) = call("sync.now", "vault" to vault)

    suspend fun questions(vault: String? = null) = call("questions.list", "vault" to vault)!!.asJsonArray

    suspend fun answer(vault: String, question: String, choice: String, applyToSimilar: Boolean = false) =
        call("questions.answer", "vault" to vault, "question" to question, "choice" to choice, "apply_to_similar" to applyToSimilar)

    override fun close() = inner.close()
}

private val gson = com.google.gson.Gson()

internal fun jsonArgs(vararg args: Pair<String, Any?>): JsonObject = JsonObject().apply {
    for ((k, v) in args) if (v != null) add(k, if (v is JsonElement) v else gson.toJsonTree(v))
}

/** Same storage helpers as the Java SDK. */
typealias UfsStorage = Storage
