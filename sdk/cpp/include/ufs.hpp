// UFS (Unattended File Sync) — C++17 wrapper over the C interface (ufs.h). Header-only.
// SPDX-License-Identifier: MIT OR Apache-2.0
//
//   ufs::Client ufs(R"({"start_sync": true})");
//   ufs.on_event([](const std::string& json) { /* {"event": "...", ...} */ });
//   std::string r = ufs.call(R"({"cmd":"vault.list"})");         // full response JSON
//   ufs.call_async(R"({"cmd":"sync.now"})", [](std::string resp) { /* ... */ });
//
// Requests, responses and events are JSON text (docs/api.md); use any JSON library
// (nlohmann::json, RapidJSON, Qt QJsonDocument…) to build and read them.
#pragma once

#include "ufs.h"

#include <functional>
#include <memory>
#include <mutex>
#include <stdexcept>
#include <string>
#include <utility>
#include <vector>

namespace ufs {

class Error : public std::runtime_error {
public:
    explicit Error(const std::string& msg) : std::runtime_error(msg) {}
};

inline std::string version() { return ufs_version(); }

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
            throw Error(msg);
        }
    }

    ~Client() { close(); }
    Client(const Client&) = delete;
    Client& operator=(const Client&) = delete;

    /// Adds an event handler; it runs on a UFS background thread.
    void on_event(EventHandler h) {
        std::lock_guard<std::mutex> g(state_->mu);
        state_->handlers.push_back(std::move(h));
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

    /// Stops synchronization and closes vaults.
    void close() {
        if (h_) {
            ufs_shutdown(h_);
            h_ = nullptr;
        }
    }

private:
    struct State {
        std::mutex mu;
        std::vector<EventHandler> handlers;
    };

    ufs_handle* handle() const {
        if (!h_) throw Error("ufs: client is closed");
        return h_;
    }

    static void on_event_thunk(void* user, const char* json) {
        auto* s = static_cast<State*>(user);
        std::vector<EventHandler> hs;
        {
            std::lock_guard<std::mutex> g(s->mu);
            hs = s->handlers;
        }
        for (auto& h : hs) {
            try {
                h(json);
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
};

}  // namespace ufs
