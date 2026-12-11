// UFS (Unattended File Sync) — C++17 wrapper over the C interface (ufs.h). Header-only.
// SPDX-License-Identifier: MIT OR Apache-2.0
//
//   ufs::Client ufs(R"({"start_sync": true})");
//   ufs.on_event([](const std::string& json) { /* {"event": "...", ...} */ });
//   std::string list = ufs.vaults();                                  // `result` JSON text
//   std::string id = ufs.open_vault(ufs::storage::local("E:/UFS"), "password");
//   std::string r = ufs.request("sync.now", R"({"vault":")" + id + R"("})");   // any command
//   std::string raw = ufs.call(R"({"cmd":"vault.list"})");           // full response envelope
//
// Requests, results and events are JSON text (docs/api.md). Typed methods take and return JSON
// strings; read them with any JSON library (nlohmann::json, RapidJSON, Qt QJsonDocument…) or
// with the small helpers json_field / json_string / json_items below. Failed commands throw
// ufs::Error with code() from the list in docs/api.md. Empty optional string arguments are not sent.
#pragma once

#include "ufs.h"

#include <atomic>
#include <cstdint>
#include <cstdio>
#include <functional>
#include <future>
#include <memory>
#include <mutex>
#include <stdexcept>
#include <string>
#include <utility>
#include <vector>

namespace ufs {

/// A UFS failure. code(): one of docs/api.md "Коды ошибок", or "init_failed" / "closed" /
/// "internal" for failures on the client side.
class Error : public std::runtime_error {
public:
    explicit Error(const std::string& msg) : std::runtime_error(msg), code_("internal"), message_(msg) {}
    Error(std::string code, const std::string& msg)
        : std::runtime_error(msg), code_(std::move(code)), message_(msg) {}
    const std::string& code() const noexcept { return code_; }
    const std::string& message() const noexcept { return message_; }

private:
    std::string code_;
    std::string message_;
};

inline std::string version() { return ufs_version(); }

// ---------------------------------------------------------------------------------------------
// Minimal JSON helpers (no external dependencies). They work on JSON text.

/// Returns `s` as a JSON string literal with quotes: json_quote("a\"b") == "\"a\\\"b\"".
inline std::string json_quote(const std::string& s) {
    std::string out;
    out.reserve(s.size() + 2);
    out += '"';
    for (unsigned char c : s) {
        switch (c) {
            case '"': out += "\\\""; break;
            case '\\': out += "\\\\"; break;
            case '\b': out += "\\b"; break;
            case '\f': out += "\\f"; break;
            case '\n': out += "\\n"; break;
            case '\r': out += "\\r"; break;
            case '\t': out += "\\t"; break;
            default:
                if (c < 0x20) {
                    char buf[8];
                    std::snprintf(buf, sizeof buf, "\\u%04x", c);
                    out += buf;
                } else {
                    out += static_cast<char>(c);
                }
        }
    }
    out += '"';
    return out;
}

namespace detail {

inline void skip_ws(const std::string& s, size_t& i) {
    while (i < s.size() && (s[i] == ' ' || s[i] == '\t' || s[i] == '\n' || s[i] == '\r')) ++i;
}

inline void bad_json() { throw Error("internal", "ufs: malformed JSON"); }

// Skips a string starting at s[i] == '"'; i ends after the closing quote.
inline void skip_string(const std::string& s, size_t& i) {
    ++i;
    while (i < s.size()) {
        char c = s[i++];
        if (c == '\\') {
            if (i >= s.size()) bad_json();
            ++i;
        } else if (c == '"') {
            return;
        }
    }
    bad_json();
}

// Skips one JSON value starting at s[i] (after whitespace).
inline void skip_value(const std::string& s, size_t& i) {
    skip_ws(s, i);
    if (i >= s.size()) bad_json();
    char c = s[i];
    if (c == '"') {
        skip_string(s, i);
    } else if (c == '{' || c == '[') {
        int depth = 0;
        while (i < s.size()) {
            char d = s[i];
            if (d == '"') {
                skip_string(s, i);
                continue;
            }
            if (d == '{' || d == '[') ++depth;
            if (d == '}' || d == ']') {
                --depth;
                if (depth == 0) {
                    ++i;
                    return;
                }
            }
            ++i;
        }
        bad_json();
    } else {
        size_t start = i;
        while (i < s.size() && s[i] != ',' && s[i] != '}' && s[i] != ']' && s[i] != ' ' && s[i] != '\t' &&
               s[i] != '\n' && s[i] != '\r')
            ++i;
        if (i == start) bad_json();
    }
}

inline void append_utf8(std::string& out, uint32_t cp) {
    if (cp < 0x80) {
        out += static_cast<char>(cp);
    } else if (cp < 0x800) {
        out += static_cast<char>(0xC0 | (cp >> 6));
        out += static_cast<char>(0x80 | (cp & 0x3F));
    } else if (cp < 0x10000) {
        out += static_cast<char>(0xE0 | (cp >> 12));
        out += static_cast<char>(0x80 | ((cp >> 6) & 0x3F));
        out += static_cast<char>(0x80 | (cp & 0x3F));
    } else {
        out += static_cast<char>(0xF0 | (cp >> 18));
        out += static_cast<char>(0x80 | ((cp >> 12) & 0x3F));
        out += static_cast<char>(0x80 | ((cp >> 6) & 0x3F));
        out += static_cast<char>(0x80 | (cp & 0x3F));
    }
}

inline uint32_t hex4(const std::string& s, size_t i) {
    if (i + 4 > s.size()) bad_json();
    uint32_t v = 0;
    for (size_t k = i; k < i + 4; ++k) {
        char c = s[k];
        v <<= 4;
        if (c >= '0' && c <= '9') v |= static_cast<uint32_t>(c - '0');
        else if (c >= 'a' && c <= 'f') v |= static_cast<uint32_t>(c - 'a' + 10);
        else if (c >= 'A' && c <= 'F') v |= static_cast<uint32_t>(c - 'A' + 10);
        else bad_json();
    }
    return v;
}

// Decodes the string literal at s[i] == '"'; i ends after the closing quote.
inline std::string read_string(const std::string& s, size_t& i) {
    if (i >= s.size() || s[i] != '"') bad_json();
    ++i;
    std::string out;
    while (i < s.size()) {
        char c = s[i++];
        if (c == '"') return out;
        if (c != '\\') {
            out += c;
            continue;
        }
        if (i >= s.size()) bad_json();
        char e = s[i++];
        switch (e) {
            case '"': out += '"'; break;
            case '\\': out += '\\'; break;
            case '/': out += '/'; break;
            case 'b': out += '\b'; break;
            case 'f': out += '\f'; break;
            case 'n': out += '\n'; break;
            case 'r': out += '\r'; break;
            case 't': out += '\t'; break;
            case 'u': {
                uint32_t cp = hex4(s, i);
                i += 4;
                if (cp >= 0xD800 && cp <= 0xDBFF && i + 6 <= s.size() && s[i] == '\\' && s[i + 1] == 'u') {
                    uint32_t lo = hex4(s, i + 2);
                    if (lo >= 0xDC00 && lo <= 0xDFFF) {
                        cp = 0x10000 + ((cp - 0xD800) << 10) + (lo - 0xDC00);
                        i += 6;
                    }
                }
                append_utf8(out, cp);
                break;
            }
            default: bad_json();
        }
    }
    bad_json();
    return out;
}

// Builds a JSON object; empty optional values are omitted.
class Obj {
public:
    Obj& str(const char* k, const std::string& v) { return raw(k, json_quote(v)); }
    Obj& str_opt(const char* k, const std::string& v) { return v.empty() ? *this : str(k, v); }
    Obj& raw(const char* k, const std::string& json) {
        text_ += text_.size() > 1 ? "," : "";
        text_ += json_quote(k);
        text_ += ':';
        text_ += json;
        return *this;
    }
    Obj& raw_opt(const char* k, const std::string& json) { return json.empty() ? *this : raw(k, json); }
    Obj& boolean(const char* k, bool v) { return raw(k, v ? "true" : "false"); }
    std::string build() const { return text_ + "}"; }

private:
    std::string text_ = "{";
};

}  // namespace detail

/// Raw JSON text of field `key` of the JSON object `object_json`, or "" if there is no such field
/// (or the text is not an object). Example: json_field(R"({"a":{"b":1}})", "a") == R"({"b":1})".
inline std::string json_field(const std::string& object_json, const std::string& key) {
    size_t i = 0;
    detail::skip_ws(object_json, i);
    if (i >= object_json.size() || object_json[i] != '{') return "";
    ++i;
    detail::skip_ws(object_json, i);
    if (i < object_json.size() && object_json[i] == '}') return "";
    while (i < object_json.size()) {
        detail::skip_ws(object_json, i);
        std::string k = detail::read_string(object_json, i);
        detail::skip_ws(object_json, i);
        if (i >= object_json.size() || object_json[i] != ':') detail::bad_json();
        ++i;
        detail::skip_ws(object_json, i);
        size_t start = i;
        detail::skip_value(object_json, i);
        if (k == key) return object_json.substr(start, i - start);
        detail::skip_ws(object_json, i);
        if (i < object_json.size() && object_json[i] == ',') {
            ++i;
            continue;
        }
        break;
    }
    return "";
}

/// Decodes a JSON string literal ("\"a\\nb\"" → "a\nb"). Returns "" for null or non-strings.
inline std::string json_string(const std::string& json) {
    size_t i = 0;
    detail::skip_ws(json, i);
    if (i >= json.size() || json[i] != '"') return "";
    return detail::read_string(json, i);
}

/// Raw JSON text of every element of the JSON array `array_json` ("" or non-array → empty).
inline std::vector<std::string> json_items(const std::string& array_json) {
    std::vector<std::string> out;
    size_t i = 0;
    detail::skip_ws(array_json, i);
    if (i >= array_json.size() || array_json[i] != '[') return out;
    ++i;
    detail::skip_ws(array_json, i);
    if (i < array_json.size() && array_json[i] == ']') return out;
    while (i < array_json.size()) {
        detail::skip_ws(array_json, i);
        size_t start = i;
        detail::skip_value(array_json, i);
        out.push_back(array_json.substr(start, i - start));
        detail::skip_ws(array_json, i);
        if (i < array_json.size() && array_json[i] == ',') {
            ++i;
            continue;
        }
        break;
    }
    return out;
}

/// Unwraps a response envelope: returns the `result` JSON text ("null" if absent) or throws ufs::Error.
inline std::string unwrap_response(const std::string& response_json) {
    if (json_field(response_json, "ok") == "true") {
        std::string r = json_field(response_json, "result");
        return r.empty() ? "null" : r;
    }
    std::string err = json_field(response_json, "error");
    std::string code = json_string(json_field(err, "code"));
    std::string message = json_string(json_field(err, "message"));
    if (code.empty()) code = "internal";
    if (message.empty()) message = response_json.empty() ? "ufs: empty response" : response_json;
    throw Error(code, message);
}

// ---------------------------------------------------------------------------------------------
/// Storage descriptions for vault.create / vault.open / vault.set_storage / storage.test
/// (docs/api.md). Each returns a JSON object as text; empty optional arguments are omitted.
namespace storage {

/// A folder: USB stick, network share.
inline std::string local(const std::string& path) { return detail::Obj().str("type", "local").str("path", path).build(); }

/// flavor: generic, nextcloud, owncloud, mail_ru, yandex.
inline std::string webdav(const std::string& url, const std::string& user, const std::string& password,
                          const std::string& flavor = "generic") {
    return detail::Obj().str("type", "webdav").str("url", url).str("user", user).str("password", password)
        .str("flavor", flavor).build();
}

inline std::string github(const std::string& owner, const std::string& repo, const std::string& token,
                          bool create_repo = true) {
    return detail::Obj().str("type", "github").str("owner", owner).str("repo", repo).str("token", token)
        .boolean("create_repo", create_repo).build();
}

/// provider: gitlab, gitea, forgejo, gogs, bitbucket, git. password: password or access token.
inline std::string git(const std::string& url, const std::string& user, const std::string& password_or_token,
                       const std::string& provider = "git") {
    std::string auth = detail::Obj().str("type", "password").str("user", user).str("password", password_or_token).build();
    return detail::Obj().str("type", "git").str("url", url).str("provider", provider).raw("auth", auth).build();
}

/// Git over SSH with a private key file.
inline std::string git_ssh(const std::string& url, const std::string& user, const std::string& private_key_path,
                           const std::string& provider = "git") {
    std::string auth = detail::Obj().str("type", "ssh_key").str("user", user).str("private_key", private_key_path).build();
    return detail::Obj().str("type", "git").str("url", url).str("provider", provider).raw("auth", auth).build();
}

inline std::string svn(const std::string& url, const std::string& user = "", const std::string& password = "") {
    return detail::Obj().str("type", "svn").str("url", url).str_opt("user", user).str_opt("password", password).build();
}

/// Yandex Disk (OAuth).
inline std::string yandex(const std::string& access_token, const std::string& refresh_token = "",
                          const std::string& client_id = "") {
    return detail::Obj().str("type", "yandex").str("access_token", access_token).str_opt("refresh_token", refresh_token)
        .str_opt("client_id", client_id).build();
}

/// Google Drive (OAuth).
inline std::string gdrive(const std::string& access_token, const std::string& refresh_token = "",
                          const std::string& client_id = "", const std::string& client_secret = "") {
    return detail::Obj().str("type", "gdrive").str("access_token", access_token).str_opt("refresh_token", refresh_token)
        .str_opt("client_id", client_id).str_opt("client_secret", client_secret).build();
}

inline std::string google_drive(const std::string& access_token, const std::string& refresh_token = "",
                                const std::string& client_id = "", const std::string& client_secret = "") {
    return gdrive(access_token, refresh_token, client_id, client_secret);
}

/// In-process storage for tests and examples.
inline std::string memory(const std::string& name) { return detail::Obj().str("type", "memory").str("name", name).build(); }

}  // namespace storage

// ---------------------------------------------------------------------------------------------
class Client {
public:
    using EventHandler = std::function<void(const std::string& json)>;
    using Done = std::function<void(std::string response_json)>;

    /// Starts UFS. `config_json` as in ufs.h, e.g. R"({"data_dir":"D:/UFS-data"})".
    explicit Client(const std::string& config_json = "{}") : state_(std::make_shared<State>()) {
        h_ = ufs_init(config_json.c_str(), &Client::on_event_thunk, state_.get());
        if (!h_) {
            char* e = ufs_last_error();
            std::string msg = e ? e : "UFS failed to start";
            ufs_free(e);
            throw Error("init_failed", msg);
        }
    }

    ~Client() { close(); }
    Client(const Client&) = delete;
    Client& operator=(const Client&) = delete;

    /// Adds an event handler ({"event", "vault", "data"} JSON); it runs on a UFS background thread.
    /// Returns a token for off_event().
    size_t on_event(EventHandler h) {
        std::lock_guard<std::mutex> g(state_->mu);
        size_t id = ++state_->next_handler;
        state_->handlers.emplace_back(id, std::move(h));
        return id;
    }

    /// Removes a handler added by on_event(). Returns false if there was no such handler.
    bool off_event(size_t token) {
        std::lock_guard<std::mutex> g(state_->mu);
        for (auto it = state_->handlers.begin(); it != state_->handlers.end(); ++it) {
            if (it->first == token) {
                state_->handlers.erase(it);
                return true;
            }
        }
        return false;
    }

    /// Runs a command and returns the response JSON ({"id":…,"ok":…,"result"|"error":…}).
    std::string call(const std::string& request_json) {
        char* r = ufs_call(handle(), request_json.c_str());
        std::string out = r ? r : "";
        ufs_free(r);
        return out;
    }

    /// Runs a command in the background; `done` receives the response JSON on a UFS thread.
    void call_async(const std::string& request_json, Done done) {
        auto* box = new Done(std::move(done));
        ufs_call_async(handle(), request_json.c_str(), &Client::done_thunk, box);
    }

    /// Runs command `cmd` with arguments `args_json` (a JSON object) and returns the `result`
    /// JSON text ("null" for commands without a result). Throws ufs::Error on failure.
    std::string request(const std::string& cmd, const std::string& args_json = "{}") {
        return unwrap_response(call(make_request(cmd, args_json)));
    }

    /// Like request(), but runs on a UFS thread; the future yields the result or rethrows ufs::Error.
    std::future<std::string> request_async(const std::string& cmd, const std::string& args_json = "{}") {
        auto p = std::make_shared<std::promise<std::string>>();
        std::future<std::string> f = p->get_future();
        call_async(make_request(cmd, args_json), [p](std::string resp) {
            try {
                p->set_value(unwrap_response(resp));
            } catch (...) {
                p->set_exception(std::current_exception());
            }
        });
        return f;
    }

    /// Stops synchronization and closes vaults.
    void close() {
        if (h_) {
            ufs_shutdown(h_);
            h_ = nullptr;
        }
    }

    // ----- Vaults ------------------------------------------------------------------------------

    /// vault.create → {"vault","recovery_phrase"}: show the 24 words to the user.
    std::string create_vault(const std::string& storage_json, const std::string& name, const std::string& password,
                             const std::string& device_name = "") {
        return request("vault.create", detail::Obj().raw("storage", storage_json).str("name", name)
                                           .str("password", password).str_opt("device_name", device_name).build());
    }

    /// vault.open with the password (second computer). Returns the vault id.
    std::string open_vault(const std::string& storage_json, const std::string& password,
                           const std::string& device_name = "") {
        return open_impl(storage_json, "password", password, device_name);
    }

    /// vault.open with the recovery phrase. Returns the vault id.
    std::string open_vault_with_phrase(const std::string& storage_json, const std::string& recovery_phrase,
                                       const std::string& device_name = "") {
        return open_impl(storage_json, "recovery_phrase", recovery_phrase, device_name);
    }

    /// vault.unlock with the password (the key on this computer is lost).
    void unlock_vault(const std::string& vault, const std::string& password) {
        request("vault.unlock", detail::Obj().str("vault", vault).str("password", password).build());
    }

    /// vault.unlock with the recovery phrase.
    void unlock_vault_with_phrase(const std::string& vault, const std::string& recovery_phrase) {
        request("vault.unlock", detail::Obj().str("vault", vault).str("recovery_phrase", recovery_phrase).build());
    }

    /// vault.list → JSON array.
    std::string vaults() { return request("vault.list"); }

    /// vault.get → JSON object.
    std::string get_vault(const std::string& vault) { return request("vault.get", vault_args(vault)); }

    /// vault.set_storage: new access data (token, app password, moved server). Throws if the new
    /// description does not open the same vault; the old one stays.
    void set_storage(const std::string& vault, const std::string& storage_json) {
        request("vault.set_storage", detail::Obj().str("vault", vault).raw("storage", storage_json).build());
    }

    /// vault.forget: disconnect this computer (data in the cloud stays).
    void forget_vault(const std::string& vault) { request("vault.forget", vault_args(vault)); }

    void change_password(const std::string& vault, const std::string& new_password) {
        request("vault.change_password", detail::Obj().str("vault", vault).str("new_password", new_password).build());
    }

    /// vault.renew_recovery → the new phrase (the old one stops working).
    std::string renew_recovery_phrase(const std::string& vault) {
        return json_string(json_field(request("vault.renew_recovery", vault_args(vault)), "recovery_phrase"));
    }

    /// vault.devices → JSON array.
    std::string devices(const std::string& vault) { return request("vault.devices", vault_args(vault)); }

    /// vault.capacity → JSON object.
    std::string capacity(const std::string& vault) { return request("vault.capacity", vault_args(vault)); }

    /// storage.test → {"kind","location","has_vault","capacity"}.
    std::string test_storage(const std::string& storage_json) {
        return request("storage.test", detail::Obj().raw("storage", storage_json).build());
    }

    // ----- Folders -----------------------------------------------------------------------------

    /// known_folders.list → JSON array.
    std::string known_folders() { return request("known_folders.list"); }

    /// folder.list → JSON array.
    std::string folders(const std::string& vault) { return request("folder.list", vault_args(vault)); }

    /// folder.add with a local path. Returns the folder id.
    std::string add_folder(const std::string& vault, const std::string& local_path, const std::string& name = "",
                           const std::string& settings_json = "") {
        return folder_id(request("folder.add", detail::Obj().str("vault", vault).str("local_path", local_path)
                                                   .str_opt("name", name).raw_opt("settings", settings_json).build()));
    }

    /// folder.add of a known folder: desktop, documents, downloads, pictures, music, videos.
    std::string add_known_folder(const std::string& vault, const std::string& known, const std::string& name = "") {
        return folder_id(request(
            "folder.add", detail::Obj().str("vault", vault).str("known", known).str_opt("name", name).build()));
    }

    /// folder.connect. Returns the question id if the local folder is not empty
    /// (result "needs_answer"), otherwise "".
    std::string connect_folder(const std::string& vault, const std::string& folder, const std::string& local_path = "") {
        std::string r = request("folder.connect", detail::Obj().str("vault", vault).str("folder", folder)
                                                      .str_opt("local_path", local_path).build());
        if (json_string(json_field(r, "result")) == "needs_answer") return json_string(json_field(r, "question"));
        return "";
    }

    void disconnect_folder(const std::string& vault, const std::string& folder) {
        request("folder.disconnect", folder_args(vault, folder).build());
    }

    void pause_folder(const std::string& vault, const std::string& folder, bool paused) {
        request("folder.pause", folder_args(vault, folder).boolean("paused", paused).build());
    }

    void set_folder_settings(const std::string& vault, const std::string& folder, const std::string& settings_json) {
        request("folder.settings", folder_args(vault, folder).raw("settings", settings_json).build());
    }

    // ----- Sync and settings -------------------------------------------------------------------

    /// sync.now (all vaults if `vault` is empty) → {"<vault>": {"ok", "report" | "error"}}.
    std::string sync_now(const std::string& vault = "") {
        return request("sync.now", detail::Obj().str_opt("vault", vault).build());
    }

    void start_sync() { request("sync.start"); }
    void stop_sync() { request("sync.stop"); }

    /// sync.status → {"running","paused","vaults"}.
    std::string sync_status() { return request("sync.status"); }

    /// settings.get → JSON object.
    std::string settings() { return request("settings.get"); }

    /// settings.set with the fields of `changes_json`, e.g. R"({"lang":"en"})". Returns the new settings.
    std::string set_settings(const std::string& changes_json) { return request("settings.set", changes_json); }

    // ----- Questions ---------------------------------------------------------------------------

    /// questions.list (all vaults if `vault` is empty) → JSON array.
    std::string questions(const std::string& vault = "") {
        return request("questions.list", detail::Obj().str_opt("vault", vault).build());
    }

    /// questions.answer → report JSON.
    std::string answer(const std::string& vault, const std::string& question, const std::string& choice,
                       bool apply_to_similar = false) {
        return request("questions.answer", detail::Obj().str("vault", vault).str("question", question)
                                               .str("choice", choice).boolean("apply_to_similar", apply_to_similar)
                                               .build());
    }

    // ----- History -----------------------------------------------------------------------------

    /// history.list → [{"id","folder","path","reason","time_ms","size"}].
    std::string history(const std::string& vault, const std::string& folder = "", const std::string& path = "") {
        return request("history.list",
                       detail::Obj().str("vault", vault).str_opt("folder", folder).str_opt("path", path).build());
    }

    /// history.restore → the restored file path.
    std::string restore(const std::string& vault, std::int64_t version_id) {
        return restore_raw(vault, std::to_string(version_id));
    }

    /// history.restore with the id as raw JSON text taken from history() (e.g. json_field(item, "id")).
    std::string restore(const std::string& vault, const std::string& version_id_json) {
        return restore_raw(vault, version_id_json);
    }

private:
    struct State {
        std::mutex mu;
        size_t next_handler = 0;
        std::vector<std::pair<size_t, EventHandler>> handlers;
    };

    ufs_handle* handle() const {
        if (!h_) throw Error("closed", "ufs: client is closed");
        return h_;
    }

    std::string make_request(const std::string& cmd, const std::string& args_json) {
        long long id = ++next_id_;
        return R"({"id":)" + std::to_string(id) + R"(,"cmd":)" + json_quote(cmd) + R"(,"args":)" +
               (args_json.empty() ? std::string("{}") : args_json) + "}";
    }

    static std::string vault_args(const std::string& vault) { return detail::Obj().str("vault", vault).build(); }

    static detail::Obj folder_args(const std::string& vault, const std::string& folder) {
        detail::Obj o;
        o.str("vault", vault).str("folder", folder);
        return o;
    }

    static std::string folder_id(const std::string& result) { return json_string(json_field(result, "folder")); }

    std::string open_impl(const std::string& storage_json, const char* secret_key, const std::string& secret,
                          const std::string& device_name) {
        std::string r = request("vault.open", detail::Obj().raw("storage", storage_json).str(secret_key, secret)
                                                  .str_opt("device_name", device_name).build());
        return json_string(json_field(r, "vault"));
    }

    std::string restore_raw(const std::string& vault, const std::string& id_json) {
        std::string r = request("history.restore", detail::Obj().str("vault", vault).raw("id", id_json).build());
        return json_string(json_field(r, "path"));
    }

    static void on_event_thunk(void* user, const char* json) {
        auto* s = static_cast<State*>(user);
        std::vector<std::pair<size_t, EventHandler>> hs;
        {
            std::lock_guard<std::mutex> g(s->mu);
            hs = s->handlers;
        }
        std::string text = json ? json : "";
        for (auto& h : hs) {
            try {
                h.second(text);
            } catch (...) {
                // never let exceptions cross into UFS
            }
        }
    }

    static void done_thunk(void* user, const char* json) {
        std::unique_ptr<Done> d(static_cast<Done*>(user));
        try {
            (*d)(json ? json : "");
        } catch (...) {
        }
    }

    std::shared_ptr<State> state_;
    ufs_handle* h_ = nullptr;
    std::atomic<long long> next_id_{0};
};

}  // namespace ufs
