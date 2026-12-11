// Test of the C/C++ interface: start, errors, async commands, events, JSON helpers and a vault
// shared by two "computers" (two clients on an in-process storage).
#include "ufs.hpp"

#include <chrono>
#include <condition_variable>
#include <cstdio>
#include <cstdlib>
#include <ctime>
#include <filesystem>
#include <fstream>
#include <iterator>
#include <mutex>
#include <sstream>
#include <string>

#define CHECK(c)                                                         \
    do {                                                                 \
        if (!(c)) {                                                      \
            std::fprintf(stderr, "FAILED %s at line %d\n", #c, __LINE__); \
            std::exit(1);                                                \
        }                                                                \
    } while (0)

namespace fs = std::filesystem;

static bool contains(const std::string& s, const std::string& part) { return s.find(part) != std::string::npos; }

static fs::path tmp(const std::string& tag) {
    auto p = fs::temp_directory_path() / ("ufs-cpp-" + tag + "-" + std::to_string(std::rand()) + std::to_string(std::time(nullptr)));
    fs::create_directories(p);
    return p;
}

static std::string config(const fs::path& dir, const std::string& device) {
    return ufs::detail::Obj().str("data_dir", dir.generic_string()).str("secret_store", "file")
        .str("device_name", device).build();
}

static void write_file(const fs::path& p, const std::string& text) {
    std::ofstream f(p, std::ios::binary | std::ios::trunc);
    f << text;
}

static std::string read_file(const fs::path& p) {
    std::ifstream f(p, std::ios::binary);
    return std::string(std::istreambuf_iterator<char>(f), std::istreambuf_iterator<char>());
}

static size_t word_count(const std::string& s) {
    std::istringstream in(s);
    size_t n = 0;
    std::string w;
    while (in >> w) ++n;
    return n;
}

template <class F>
static std::string error_code(F f) {
    try {
        f();
    } catch (const ufs::Error& e) {
        return e.code().empty() ? "?" : e.code();
    }
    return "";
}

static void test_json_helpers() {
    CHECK(ufs::json_quote("a\"b\\c\n\x01") == R"("a\"b\\c\n\u0001")");
    std::string obj = R"( {"a" : [1, {"x":"}"}], "b":"q\"Ж😀", "c":true, "d":null} )";
    CHECK(ufs::json_field(obj, "a") == R"([1, {"x":"}"}])");
    CHECK(ufs::json_string(ufs::json_field(obj, "b")) == "q\"\xD0\x96\xF0\x9F\x98\x80");
    CHECK(ufs::json_field(obj, "c") == "true");
    CHECK(ufs::json_field(obj, "d") == "null");
    CHECK(ufs::json_field(obj, "zz").empty());
    CHECK(ufs::json_items(ufs::json_field(obj, "a")).size() == 2);
    CHECK(ufs::json_items("[]").empty());
    CHECK(ufs::storage::svn("u") == R"({"type":"svn","url":"u"})");
    CHECK(ufs::storage::git_ssh("g", "git", "k") ==
          R"({"type":"git","url":"g","provider":"git","auth":{"type":"ssh_key","user":"git","private_key":"k"}})");
    CHECK(ufs::storage::gdrive("t", "", "id") == R"({"type":"gdrive","access_token":"t","client_id":"id"})");
    CHECK(ufs::storage::github("o", "r", "t") ==
          R"({"type":"github","owner":"o","repo":"r","token":"t","create_repo":true})");
}

static void test_smoke() {
    auto dir = tmp("smoke");
    ufs::Client c(config(dir, "CPP"));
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
    size_t extra = c.on_event([](const std::string&) {});
    CHECK(c.off_event(extra));
    CHECK(!c.off_event(extra));

    CHECK(contains(c.call(R"({"id":1,"cmd":"version"})"), R"("protocol":1)"));
    CHECK(contains(c.call(R"({"id":2,"cmd":"nope"})"), "unknown_command"));
    CHECK(ufs::json_field(c.request("version"), "protocol") == "1");
    CHECK(error_code([&] { c.request("nope"); }) == "unknown_command");
    CHECK(error_code([&] { c.request_async("no.such").get(); }) == "unknown_command");

    std::string r = c.call(ufs::detail::Obj().raw("id", "3").str("cmd", "vault.create")
                               .raw("args", ufs::detail::Obj().raw("storage", ufs::storage::memory("cpp-smoke-" + std::to_string(std::rand())))
                                                .str("name", "V").str("password", "p").boolean("insecure_fast_kdf", true).build())
                               .build());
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
    CHECK(ufs::json_items(c.request_async("vault.list").get()).size() == 1);
    CHECK(!ufs::json_items(c.known_folders()).empty());
    CHECK(ufs::json_field(c.settings(), "poll_fast_s") != "");
    c.close();
    CHECK(error_code([&] { c.vaults(); }) == "closed");

    // A C-style failure: invalid configuration.
    bool thrown = false;
    try {
        ufs::Client bad(R"({"secret_store": 5})");
    } catch (const ufs::Error& e) {
        thrown = contains(e.what(), "invalid config") && e.code() == "init_failed";
    }
    CHECK(thrown);
}

static void test_two_computers() {
    std::string st = ufs::storage::memory("cpp-" + std::to_string(std::rand()) + "-" + std::to_string(std::time(nullptr)));
    fs::path fa = tmp("fa"), fb = tmp("fb");
    ufs::Client a(config(tmp("da"), "PC-A"));
    ufs::Client b(config(tmp("db"), "PC-B"));

    std::string created = a.request("vault.create", ufs::detail::Obj().raw("storage", st).str("name", "Дом")
                                                        .str("password", "pw").boolean("insecure_fast_kdf", true).build());
    std::string vault = ufs::json_string(ufs::json_field(created, "vault"));
    std::string phrase = ufs::json_string(ufs::json_field(created, "recovery_phrase"));
    CHECK(vault.size() == 32);
    CHECK(word_count(phrase) == 24);
    CHECK(ufs::json_field(a.test_storage(st), "has_vault") == "true");

    std::string folder = a.add_folder(vault, fa.generic_string(), "Docs");
    CHECK(folder.size() == 32);
    write_file(fa / "hello.txt", "v1");
    CHECK(ufs::json_field(ufs::json_field(a.sync_now(vault), vault), "ok") == "true");

    // Second computer: a wrong password, then the recovery phrase.
    CHECK(error_code([&] { b.open_vault(st, "bad"); }) == "wrong_secret");
    CHECK(b.open_vault_with_phrase(st, phrase) == vault);
    b.unlock_vault(vault, "pw");
    CHECK(ufs::json_string(ufs::json_field(b.get_vault(vault), "name")) == "Дом");
    auto bf = ufs::json_items(b.folders(vault));
    CHECK(bf.size() == 1 && ufs::json_string(ufs::json_field(bf[0], "name")) == "Docs");
    CHECK(b.connect_folder(vault, folder, fb.generic_string()).empty());
    b.sync_now(vault);
    CHECK(read_file(fb / "hello.txt") == "v1");
    CHECK(ufs::json_items(b.devices(vault)).size() == 2);

    // History: the file is replaced on A; B keeps the old version and restores it.
    write_file(fa / "hello.txt", "version 2");
    a.sync_now(vault);
    b.sync_now(vault);
    CHECK(read_file(fb / "hello.txt") == "version 2");
    auto hist = ufs::json_items(b.history(vault, folder));
    CHECK(!hist.empty());
    CHECK(ufs::json_string(ufs::json_field(hist[0], "path")) == "hello.txt");
    std::string restored = b.restore(vault, std::stoll(ufs::json_field(hist[0], "id")));
    CHECK(!restored.empty() && restored.find("hello.txt") == std::string::npos);  // saved under another name
    CHECK(read_file(fs::u8path(restored)) == "v1");
    CHECK(read_file(fb / "hello.txt") == "version 2");

    // A conflict becomes a question.
    write_file(fa / "hello.txt", "A");
    write_file(fb / "hello.txt", "BB");
    a.sync_now(vault);
    b.sync_now(vault);
    auto qs = ufs::json_items(b.questions());
    CHECK(qs.size() == 1 && ufs::json_string(ufs::json_field(qs[0], "kind")) == "file_conflict");
    b.answer(vault, ufs::json_string(ufs::json_field(qs[0], "id")), "keep_both");
    CHECK(ufs::json_items(b.questions(vault)).empty());

    // New access data must open the same vault.
    std::string bad_storage = error_code([&] { b.set_storage(vault, ufs::storage::memory("cpp-other-" + std::to_string(std::rand()))); });
    if (bad_storage == "unknown_command") {
        std::puts("SKIP set_storage: the core library is older than vault.set_storage, rebuild ufs-ffi");
    } else {
        CHECK(!bad_storage.empty());
        b.set_storage(vault, st);
    }

    // A new recovery phrase replaces the old one.
    std::string fresh = a.renew_recovery_phrase(vault);
    CHECK(word_count(fresh) == 24 && fresh != phrase);
    a.change_password(vault, "pw2");
    {
        ufs::Client c(config(tmp("dc"), "PC-C"));  // a third computer
        CHECK(error_code([&] { c.open_vault_with_phrase(st, phrase); }) == "wrong_secret");
        CHECK(error_code([&] { c.open_vault(st, "pw"); }) == "wrong_secret");
        CHECK(c.open_vault_with_phrase(st, fresh, "PC-C") == vault);
        c.unlock_vault(vault, "pw2");  // already open: nothing to do
    }

    std::string status = a.sync_status();
    CHECK(ufs::json_field(status, "running") == "false");
    b.disconnect_folder(vault, folder);
    b.forget_vault(vault);
    CHECK(ufs::json_items(b.vaults()).empty());
}

int main() {
    std::srand(static_cast<unsigned>(std::time(nullptr)));
    try {
        CHECK(!ufs::version().empty());
        test_json_helpers();
        test_smoke();
        test_two_computers();
    } catch (const ufs::Error& e) {
        std::fprintf(stderr, "FAILED: ufs::Error %s: %s\n", e.code().c_str(), e.what());
        return 1;
    } catch (const std::exception& e) {
        std::fprintf(stderr, "FAILED: %s\n", e.what());
        return 1;
    }
    std::puts("OK");
    return 0;
}
