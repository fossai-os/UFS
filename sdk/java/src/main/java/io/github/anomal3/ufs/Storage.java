package io.github.anomal3.ufs;

import com.google.gson.JsonObject;

/** Storage descriptions for {@link Ufs#createVault} / {@link Ufs#openVault} (see docs/api.md). */
public final class Storage {
    private Storage() {}

    public static JsonObject local(String path) {
        return Ufs.args("type", "local", "path", path);
    }

    /** flavor: generic, nextcloud, owncloud, mail_ru, yandex. */
    public static JsonObject webdav(String url, String user, String password, String flavor) {
        return Ufs.args("type", "webdav", "url", url, "user", user, "password", password, "flavor", flavor);
    }

    public static JsonObject github(String owner, String repo, String token) {
        return Ufs.args("type", "github", "owner", owner, "repo", repo, "token", token, "create_repo", true);
    }

    /** provider: gitlab, gitea, forgejo, gogs, bitbucket, git. */
    public static JsonObject git(String url, String user, String passwordOrToken, String provider) {
        return Ufs.args("type", "git", "url", url, "provider", provider,
                "auth", Ufs.args("type", "password", "user", user, "password", passwordOrToken));
    }

    public static JsonObject gitSsh(String url, String user, String privateKeyPath, String provider) {
        return Ufs.args("type", "git", "url", url, "provider", provider,
                "auth", Ufs.args("type", "ssh_key", "user", user, "private_key", privateKeyPath));
    }

    public static JsonObject svn(String url, String user, String password) {
        return Ufs.args("type", "svn", "url", url, "user", user, "password", password);
    }

    public static JsonObject yandex(String accessToken, String refreshToken, String clientId) {
        return Ufs.args("type", "yandex", "access_token", accessToken, "refresh_token", refreshToken, "client_id", clientId);
    }

    public static JsonObject googleDrive(String accessToken, String refreshToken, String clientId, String clientSecret) {
        return Ufs.args("type", "gdrive", "access_token", accessToken, "refresh_token", refreshToken,
                "client_id", clientId, "client_secret", clientSecret);
    }

    /** In-process storage for tests and examples. */
    public static JsonObject memory(String name) {
        return Ufs.args("type", "memory", "name", name);
    }
}
