/*
 * UFS — Unattended File Sync. C interface.
 * SPDX-License-Identifier: MIT OR Apache-2.0
 *
 * Every request, response and event is JSON text (UTF-8, NUL-terminated).
 *   request:  {"id": 1, "cmd": "vault.list", "args": {...}}
 *   response: {"id": 1, "ok": true, "result": ...}
 *             {"id": 1, "ok": false, "error": {"code": "wrong_secret", "message": "..."}}
 *   event:    {"event": "sync.finished", "vault": "...", "data": {...}}
 * The list of commands, events and error codes is in docs/api.md.
 *
 * Threads: all functions may be called from any thread. Callbacks run on UFS background
 * threads; the string passed to a callback is valid only during the call.
 */
#ifndef UFS_H
#define UFS_H

#ifdef __cplusplus
extern "C" {
#endif

typedef struct UfsHandle ufs_handle;

/* void callback(void *user_data, const char *json) */
typedef void (*ufs_callback)(void *user_data, const char *json);

/* Library version, e.g. "0.1.0". Static string: do not free. */
const char *ufs_version(void);

/*
 * Starts UFS. config_json may be NULL or "{}" for defaults, e.g.
 *   {"data_dir": "D:/UFS-data", "secret_store": "os" | "file", "device_name": "Office PC",
 *    "lang": "ru" | "en", "start_sync": true, "callback_owns_strings": false}
 * With "callback_owns_strings": true every string passed to on_event / on_done belongs to the
 * receiver and must be freed with ufs_free() (for runtimes that run callbacks asynchronously).
 * on_event may be NULL. Returns NULL on failure: see ufs_last_error().
 */
ufs_handle *ufs_init(const char *config_json, ufs_callback on_event, void *user_data);

/* Message of the last failed ufs_init on this thread, or NULL. Free with ufs_free(). */
char *ufs_last_error(void);

/* Runs a command and waits for it. Returns the response JSON; free it with ufs_free(). */
char *ufs_call(ufs_handle *h, const char *request_json);

/* Runs a command in the background; on_done(user_data, response_json) is called once. */
void ufs_call_async(ufs_handle *h, const char *request_json, ufs_callback on_done, void *user_data);

/* Frees a string returned by ufs_call() or ufs_last_error(). NULL is ignored. */
void ufs_free(char *s);

/* Stops synchronization, closes vaults, frees the handle. */
void ufs_shutdown(ufs_handle *h);

#ifdef __cplusplus
}
#endif

#endif /* UFS_H */
