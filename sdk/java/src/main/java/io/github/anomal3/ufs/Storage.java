package io.github.anomal3.ufs;

import com.google.gson.JsonObject;

/**
 * Storage descriptions for {@link Ufs#createVault} / {@link Ufs#openVault} (see docs/api.md).
 * Null optional values are left out of the description.
 */
public final class Storage {
    private Storage() {}

    /** A folder: USB stick, network share. */
    public static JsonObject local(String path) {
        return Ufs.args("type", "local", "path", path);
    }

    /** WebDAV with flavor "generic". */
    public static JsonObject webdav(String url, String user, String password) {
        return webdav(url, user, password, "generic");
    }

    /** flavor: generic, nextcloud, owncloud, mail_ru, yandex. */
    public static JsonObject webdav(String url, String user, String password, String flavor) {
        return Ufs.args("type", "webdav", "url", url, "user", user, "password", password, "flavor", flavor);
    }

    /** GitHub; the repository is created when missing. */
    public static JsonObject github(String owner, String repo, String token) {
        return github(owner, repo, token, true);
    }

    public static JsonObject github(String owner, String repo, String token, boolean createRepo) {
        return Ufs.args("type", "github", "owner", owner, "repo", repo, "token", token, "create_repo", createRepo);
    }

    /** Any git server over HTTPS, provider "git". */
    public static JsonObject git(String url, String user, String passwordOrToken) {
        return git(url, user, passwordOrToken, "git");
    }

    /** provider: gitlab, gitea, forgejo, gogs, bitbucket, git. */
    public static JsonObject git(String url, String user, String passwordOrToken, String provider) {
        return Ufs.args("type", "git", "url", url, "provider", provider,
                "auth", Ufs.args("type", "password", "user", user, "password", passwordOrToken));
    }

    /** Git over SSH with a private key file, provider "git". */
    public static JsonObject gitSsh(String url, String user, String privateKeyPath) {
        return gitSsh(url, user, privateKeyPath, "git");
    }

    public static JsonObject gitSsh(String url, String user, String privateKeyPath, String provider) {
        return Ufs.args("type", "git", "url", url, "provider", provider,
                "auth", Ufs.args("type", "ssh_key", "user", user, "private_key", privateKeyPath));
    }

    public static JsonObject svn(String url) {
        return svn(url, null, null);
    }

    /** user and password may be null. */
    public static JsonObject svn(String url, String user, String password) {
        return Ufs.args("type", "svn", "url", url, "user", user, "password", password);
    }

    public static JsonObject yandex(String accessToken) {
        return yandex(accessToken, null, null);
    }

    /** refreshToken and clientId may be null. */
    public static JsonObject yandex(String accessToken, String refreshToken, String clientId) {
        return Ufs.args("type", "yandex", "access_token", accessToken, "refresh_token", refreshToken, "client_id", clientId);
    }

    public static JsonObject googleDrive(String accessToken) {
        return googleDrive(accessToken, null, null, null);
    }

    /** refreshToken, clientId and clientSecret may be null. */
    public static JsonObject googleDrive(String accessToken, String refreshToken, String clientId, String clientSecret) {
        return Ufs.args("type", "gdrive", "access_token", accessToken, "refresh_token", refreshToken,
                "client_id", clientId, "client_secret", clientSecret);
    }

    /** Same as {@link #googleDrive(String)}. */
    public static JsonObject gdrive(String accessToken) {
        return googleDrive(accessToken);
    }

    /** Same as {@link #googleDrive(String, String, String, String)}. */
    public static JsonObject gdrive(String accessToken, String refreshToken, String clientId, String clientSecret) {
        return googleDrive(accessToken, refreshToken, clientId, clientSecret);
    }

    /** In-process storage for tests and examples. */
    public static JsonObject memory(String name) {
        return Ufs.args("type", "memory", "name", name);
    }
}
