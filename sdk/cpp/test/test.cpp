// Smoke test of the C/C++ interface: start, create a vault on an in-process storage,
// get an error, run an async command, receive events.
#include "ufs.hpp"

#include <chrono>
#include <condition_variable>
#include <cstdio>
#include <cstdlib>
#include <filesystem>
#include <mutex>
#include <string>

#define CHECK(c)                                                         \
    do {                                                                 \
        if (!(c)) {                                                      \
            std::fprintf(stderr, "FAILED %s at line %d\n", #c, __LINE__); \
            std::exit(1);                                                \
        }                                                                \
    } while (0)

static bool contains(const std::string& s, const std::string& part) { return s.find(part) != std::string::npos; }

int main() {
    CHECK(!ufs::version().empty());
    auto dir = std::filesystem::temp_directory_path() / ("ufs-cpp-" + std::to_string(std::rand()));
    std::string d = dir.generic_string();

    ufs::Client c(R"({"data_dir":")" + d + R"(","secret_store":"file","device_name":"CPP"})");
    std::mutex mu;
    std::condition_variable cv;
    bool opened = false;
    c.on_event([&](const std::string& e) {
        if (contains(e, "vault.opened")) {
            std::lock_guard<std::mutex> g(mu);
            opened = true;
            cv.notify_all();
        }
    });

    CHECK(contains(c.call(R"({"id":1,"cmd":"version"})"), R"("protocol":1)"));
    CHECK(contains(c.call(R"({"id":2,"cmd":"nope"})"), "unknown_command"));
    std::string r = c.call(R"({"id":3,"cmd":"vault.create","args":{"storage":{"type":"memory","name":"cpp"},"name":"V","password":"p","insecure_fast_kdf":true}})");
    CHECK(contains(r, "recovery_phrase"));

    std::string async_resp;
    c.call_async(R"({"id":4,"cmd":"vault.list"})", [&](std::string resp) {
        std::lock_guard<std::mutex> g(mu);
        async_resp = std::move(resp);
        cv.notify_all();
    });
    {
        std::unique_lock<std::mutex> l(mu);
        CHECK(cv.wait_for(l, std::chrono::seconds(10), [&] { return opened && !async_resp.empty(); }));
    }
    CHECK(contains(async_resp, R"("id":4)") && contains(async_resp, R"("name":"V")"));
    c.close();

    // A C-style failure: invalid configuration.
    bool thrown = false;
    try {
        ufs::Client bad(R"({"secret_store": 5})");
    } catch (const ufs::Error& e) {
        thrown = contains(e.what(), "invalid config");
    }
    CHECK(thrown);
    std::puts("OK");
    return 0;
}
