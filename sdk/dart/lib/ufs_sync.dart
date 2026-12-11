/// UFS (Unattended File Sync) for Dart and Flutter.
///
/// ```dart
/// final ufs = Ufs.open(const UfsConfig(startSync: true));
/// final v = await ufs.call('vault.create', {
///   'storage': Storage.webdav(url, user, appPassword, flavor: 'nextcloud'),
///   'name': 'Home', 'password': password,
/// });
/// ufs.events.listen((e) => print('${e.name} ${e.data}'));
/// ```
///
/// Every command of docs/api.md is available through [Ufs.call]. The core library is found
/// through the UFS_LIB environment variable, then by its usual name (ufs.dll, libufs.so,
/// libufs.dylib); on Flutter bundle it with the app.
library;

import 'dart:async';
import 'dart:convert';
import 'dart:ffi';
import 'dart:io';

import 'package:ffi/ffi.dart';

class UfsError implements Exception {
  final String code;
  final String message;
  UfsError(this.code, this.message);
  @override
  String toString() => 'UfsError($code): $message';
}

class UfsEvent {
  final String name;
  final String? vault;
  final Object? data;
  UfsEvent(this.name, this.vault, this.data);
}

class UfsConfig {
  final String? dataDir;

  /// 'os' (DPAPI / Keychain) or 'file'.
  final String? secretStore;
  final String? deviceName;

  /// 'ru' or 'en'.
  final String? lang;
  final bool startSync;
  const UfsConfig({this.dataDir, this.secretStore, this.deviceName, this.lang, this.startSync = false});

  String toJson() => jsonEncode({
        if (dataDir != null) 'data_dir': dataDir,
        if (secretStore != null) 'secret_store': secretStore,
        if (deviceName != null) 'device_name': deviceName,
        if (lang != null) 'lang': lang,
        'start_sync': startSync,
        // Dart runs native callbacks asynchronously: it must own the strings.
        'callback_owns_strings': true,
      });
}

typedef _CbNative = Void Function(IntPtr user, Pointer<Utf8> json);
typedef _InitN = Pointer<Void> Function(Pointer<Utf8>, Pointer<NativeFunction<_CbNative>>, IntPtr);
typedef _InitD = Pointer<Void> Function(Pointer<Utf8>, Pointer<NativeFunction<_CbNative>>, int);
typedef _CallN = Pointer<Utf8> Function(Pointer<Void>, Pointer<Utf8>);
typedef _CallAsyncN = Void Function(Pointer<Void>, Pointer<Utf8>, Pointer<NativeFunction<_CbNative>>, IntPtr);
typedef _CallAsyncD = void Function(Pointer<Void>, Pointer<Utf8>, Pointer<NativeFunction<_CbNative>>, int);

class _Lib {
  final Pointer<Utf8> Function() version;
  final _InitD init;
  final Pointer<Utf8> Function() lastError;
  final _CallN call;
  final _CallAsyncD callAsync;
  final void Function(Pointer<Utf8>) free;
  final void Function(Pointer<Void>) shutdown;

  _Lib(DynamicLibrary l)
      : version = l.lookupFunction<Pointer<Utf8> Function(), Pointer<Utf8> Function()>('ufs_version'),
        init = l.lookupFunction<_InitN, _InitD>('ufs_init'),
        lastError = l.lookupFunction<Pointer<Utf8> Function(), Pointer<Utf8> Function()>('ufs_last_error'),
        call = l.lookupFunction<_CallN, _CallN>('ufs_call'),
        callAsync = l.lookupFunction<_CallAsyncN, _CallAsyncD>('ufs_call_async'),
        free = l.lookupFunction<Void Function(Pointer<Utf8>), void Function(Pointer<Utf8>)>('ufs_free'),
        shutdown = l.lookupFunction<Void Function(Pointer<Void>), void Function(Pointer<Void>)>('ufs_shutdown');

  static _Lib? _instance;
  static _Lib get() => _instance ??= _Lib(_open());

  static DynamicLibrary _open() {
    final custom = Platform.environment['UFS_LIB'];
    if (custom != null && custom.isNotEmpty) return DynamicLibrary.open(custom);
    if (Platform.isWindows) return DynamicLibrary.open('ufs.dll');
    if (Platform.isMacOS || Platform.isIOS) return DynamicLibrary.open('libufs.dylib');
    return DynamicLibrary.open('libufs.so');
  }

  String take(Pointer<Utf8> p) {
    if (p == nullptr) return '';
    try {
      return p.toDartString();
    } finally {
      free(p);
    }
  }
}

/// Version of the native library.
String nativeVersion() => _Lib.get().version().toDartString();

/// UFS running inside this process. Call [close] to stop synchronization.
class Ufs {
  final _Lib _l;
  Pointer<Void> _h = nullptr;
  int _ids = 0;
  final _events = StreamController<UfsEvent>.broadcast();
  late final NativeCallable<_CbNative> _eventCb;
  late final NativeCallable<_CbNative> _doneCb;
  final _pending = <int, Completer<String>>{};

  Ufs._(this._l);

  /// Events from background work (sync.finished, questions.changed, …), delivered on the isolate
  /// that opened UFS. Stop listening with `StreamSubscription.cancel()`.
  Stream<UfsEvent> get events => _events.stream;

  static Ufs open([UfsConfig config = const UfsConfig()]) {
    final u = Ufs._(_Lib.get());
    u._eventCb = NativeCallable<_CbNative>.listener((int user, Pointer<Utf8> json) {
      final text = u._l.take(json);
      try {
        final m = jsonDecode(text) as Map<String, dynamic>;
        u._events.add(UfsEvent(m['event'] as String, m['vault'] as String?, m['data']));
      } catch (_) {}
    });
    u._doneCb = NativeCallable<_CbNative>.listener((int user, Pointer<Utf8> json) {
      final text = u._l.take(json);
      u._pending.remove(user)?.complete(text);
    });
    final cfg = config.toJson().toNativeUtf8();
    try {
      u._h = u._l.init(cfg, u._eventCb.nativeFunction, 0);
    } finally {
      malloc.free(cfg);
    }
    if (u._h == nullptr) {
      u._eventCb.close();
      u._doneCb.close();
      throw UfsError('init_failed', u._l.take(u._l.lastError()));
    }
    return u;
  }

  String _request(String cmd, Map<String, Object?>? args) {
    if (_h == nullptr) throw UfsError('closed', 'client is closed');
    final a = <String, Object?>{};
    args?.forEach((k, v) {
      if (v != null) a[k] = v;
    });
    return jsonEncode({'id': ++_ids, 'cmd': cmd, 'args': a});
  }

  static Object? _unwrap(String text) {
    final r = jsonDecode(text) as Map<String, dynamic>;
    if (r['ok'] == true) return r['result'];
    final e = (r['error'] as Map?) ?? const {};
    throw UfsError((e['code'] as String?) ?? 'internal', (e['message'] as String?) ?? text);
  }

  /// Runs a command on a UFS thread (does not block the UI isolate). `null` arguments are omitted.
  Future<dynamic> call(String cmd, [Map<String, Object?>? args]) {
    final String text;
    try {
      text = _request(cmd, args);
    } on UfsError catch (e) {
      return Future<dynamic>.error(e);
    }
    final req = text.toNativeUtf8();
    final key = ++_ids;
    final c = Completer<String>();
    _pending[key] = c;
    try {
      _l.callAsync(_h, req, _doneCb.nativeFunction, key);
    } finally {
      malloc.free(req);
    }
    return c.future.then(_unwrap);
  }

  /// Runs a quick command synchronously.
  dynamic callSync(String cmd, [Map<String, Object?>? args]) {
    final req = _request(cmd, args).toNativeUtf8();
    try {
      return _unwrap(_l.take(_l.call(_h, req)));
    } finally {
      malloc.free(req);
    }
  }

  // -- convenience: one method per command of docs/api.md ------------------------------------

  Future<Map<String, dynamic>> _map(String cmd, [Map<String, Object?>? args]) async =>
      ((await call(cmd, args)) as Map).cast<String, dynamic>();

  Future<List<dynamic>> _list(String cmd, [Map<String, Object?>? args]) async => (await call(cmd, args)) as List<dynamic>;

  static void _oneSecret(String? password, String? recoveryPhrase) {
    if ((password == null) == (recoveryPhrase == null)) {
      throw ArgumentError('give exactly one of password / recoveryPhrase');
    }
  }

  /// `{version, protocol, format}`.
  Future<Map<String, dynamic>> version() => _map('version');

  // vaults

  /// Returns `{vault, recovery_phrase}`: show the 24 words and ask to write them down.
  Future<Map<String, dynamic>> createVault(Map<String, Object?> storage, String name, String password,
          {String? deviceName}) =>
      _map('vault.create', {'storage': storage, 'name': name, 'password': password, 'device_name': deviceName});

  /// Connects an existing vault (second computer); exactly one of [password] / [recoveryPhrase].
  /// Returns the vault id.
  Future<String> openVault(Map<String, Object?> storage, {String? password, String? recoveryPhrase, String? deviceName}) async {
    _oneSecret(password, recoveryPhrase);
    final r = await _map('vault.open',
        {'storage': storage, 'password': password, 'recovery_phrase': recoveryPhrase, 'device_name': deviceName});
    return r['vault'] as String;
  }

  /// Unlocks a vault whose key was lost on this computer; exactly one of [password] / [recoveryPhrase].
  Future<void> unlockVault(String vault, {String? password, String? recoveryPhrase}) async {
    _oneSecret(password, recoveryPhrase);
    await call('vault.unlock', {'vault': vault, 'password': password, 'recovery_phrase': recoveryPhrase});
  }

  Future<List<dynamic>> vaults() => _list('vault.list');

  /// One element of [vaults].
  Future<Map<String, dynamic>> getVault(String vault) => _map('vault.get', {'vault': vault});

  /// New access data (token, app password, moved server). Kept only if they open the same vault.
  Future<void> setStorage(String vault, Map<String, Object?> storage) =>
      call('vault.set_storage', {'vault': vault, 'storage': storage});

  /// Disconnects this computer; data in the storage is not touched.
  Future<void> forgetVault(String vault) => call('vault.forget', {'vault': vault});

  Future<void> changePassword(String vault, String newPassword) =>
      call('vault.change_password', {'vault': vault, 'new_password': newPassword});

  /// Returns the new 24-word phrase; the old one stops working.
  Future<String> renewRecoveryPhrase(String vault) async =>
      (await _map('vault.renew_recovery', {'vault': vault}))['recovery_phrase'] as String;

  /// `[{device, name, last_seen_ms, this_computer}]`.
  Future<List<dynamic>> devices(String vault) => _list('vault.devices', {'vault': vault});

  Future<Map<String, dynamic>> capacity(String vault) => _map('vault.capacity', {'vault': vault});

  /// `{kind, location, has_vault, capacity}`: check access before creating a vault.
  Future<Map<String, dynamic>> testStorage(Map<String, Object?> storage) => _map('storage.test', {'storage': storage});

  // folders

  /// `[{known, name, path}]`: desktop, documents, downloads, pictures, music, videos.
  Future<List<dynamic>> knownFolders() => _list('known_folders.list');

  Future<List<dynamic>> folders(String vault) => _list('folder.list', {'vault': vault});

  /// Returns the folder id.
  Future<String> addFolder(String vault, String localPath, {String? name, Map<String, Object?>? settings}) async =>
      (await _map('folder.add', {'vault': vault, 'local_path': localPath, 'name': name, 'settings': settings}))['folder']
          as String;

  /// [known]: desktop, documents, downloads, pictures, music, videos. Returns the folder id.
  Future<String> addKnownFolder(String vault, String known, {String? name}) async =>
      (await _map('folder.add', {'vault': vault, 'known': known, 'name': name}))['folder'] as String;

  /// Returns a question id when the local folder already has files (answer it), otherwise `null`.
  Future<String?> connectFolder(String vault, String folder, {String? localPath}) async {
    final r = await _map('folder.connect', {'vault': vault, 'folder': folder, 'local_path': localPath});
    return r['result'] == 'needs_answer' ? r['question'] as String? : null;
  }

  /// Stops syncing the folder on this computer; local files stay.
  Future<void> disconnectFolder(String vault, String folder) =>
      call('folder.disconnect', {'vault': vault, 'folder': folder});

  Future<void> pauseFolder(String vault, String folder, bool paused) =>
      call('folder.pause', {'vault': vault, 'folder': folder, 'paused': paused});

  /// [settings]: direction, ignore, default_ignores, developer_ignores, max_file_size, exclude_shortcuts.
  Future<void> setFolderSettings(String vault, String folder, Map<String, Object?> settings) =>
      call('folder.settings', {'vault': vault, 'folder': folder, 'settings': settings});

  // sync and settings

  /// `{"<vault>": {ok, report | error}}`.
  Future<Map<String, dynamic>> syncNow([String? vault]) => _map('sync.now', {'vault': vault});

  Future<void> startSync() => call('sync.start');

  Future<void> stopSync() => call('sync.stop');

  /// `{running, paused, vaults}`.
  Future<Map<String, dynamic>> syncStatus() => _map('sync.status');

  Future<Map<String, dynamic>> settings() => _map('settings.get');

  /// `setSettings({'poll_normal_s': 60})`; returns the new settings.
  Future<Map<String, dynamic>> setSettings(Map<String, Object?> changes) => _map('settings.set', changes);

  // questions

  Future<List<dynamic>> questions([String? vault]) => _list('questions.list', {'vault': vault});

  Future<dynamic> answer(String vault, String question, String choice, {bool applyToSimilar = false}) => call(
      'questions.answer', {'vault': vault, 'question': question, 'choice': choice, 'apply_to_similar': applyToSimilar});

  // history

  /// `[{id, folder, path, reason, time_ms, size}]`.
  Future<List<dynamic>> history(String vault, {String? folder, String? path}) =>
      _list('history.list', {'vault': vault, 'folder': folder, 'path': path});

  /// Restores a version (`id` from [history]) into its folder and returns the restored path. If the
  /// original name is taken, the copy is saved next to it under a new name.
  Future<String> restore(String vault, int versionId) async =>
      (await _map('history.restore', {'vault': vault, 'id': versionId}))['path'] as String;

  /// Stops synchronization. Waits for commands still running.
  Future<void> close() async {
    if (_h == nullptr) return;
    await Future.wait(_pending.values.map((c) => c.future));
    _l.shutdown(_h);
    _h = nullptr;
    // Events still queued are delivered before the callbacks are released.
    await Future<void>.delayed(const Duration(milliseconds: 50));
    _eventCb.close();
    _doneCb.close();
    await _events.close();
  }
}

/// Storage descriptions for vault.create / vault.open (see docs/api.md).
class Storage {
  static Map<String, Object?> local(String path) => {'type': 'local', 'path': path};

  /// flavor: generic, nextcloud, owncloud, mail_ru, yandex.
  static Map<String, Object?> webdav(String url, String user, String password, {String flavor = 'generic'}) =>
      {'type': 'webdav', 'url': url, 'user': user, 'password': password, 'flavor': flavor};

  static Map<String, Object?> github(String owner, String repo, String token, {bool createRepo = true}) =>
      {'type': 'github', 'owner': owner, 'repo': repo, 'token': token, 'create_repo': createRepo};

  /// provider: gitlab, gitea, forgejo, gogs, bitbucket, git.
  static Map<String, Object?> git(String url, String user, String passwordOrToken, {String provider = 'git'}) => {
        'type': 'git',
        'url': url,
        'provider': provider,
        'auth': {'type': 'password', 'user': user, 'password': passwordOrToken},
      };

  /// Git over SSH with a private key file. provider: gitlab, gitea, forgejo, gogs, bitbucket, git.
  static Map<String, Object?> gitSsh(String url, String user, String privateKeyPath, {String provider = 'git'}) => {
        'type': 'git',
        'url': url,
        'provider': provider,
        'auth': {'type': 'ssh_key', 'user': user, 'private_key': privateKeyPath},
      };

  static Map<String, Object?> svn(String url, {String? user, String? password}) =>
      {'type': 'svn', 'url': url, if (user != null) 'user': user, if (password != null) 'password': password};

  static Map<String, Object?> yandex(String accessToken, {String? refreshToken, String? clientId}) => {
        'type': 'yandex',
        'access_token': accessToken,
        if (refreshToken != null) 'refresh_token': refreshToken,
        if (clientId != null) 'client_id': clientId,
      };

  static Map<String, Object?> gdrive(String accessToken, {String? refreshToken, String? clientId, String? clientSecret}) => {
        'type': 'gdrive',
        'access_token': accessToken,
        if (refreshToken != null) 'refresh_token': refreshToken,
        if (clientId != null) 'client_id': clientId,
        if (clientSecret != null) 'client_secret': clientSecret,
      };

  /// Same as [gdrive].
  static Map<String, Object?> googleDrive(String accessToken, {String? refreshToken, String? clientId, String? clientSecret}) =>
      gdrive(accessToken, refreshToken: refreshToken, clientId: clientId, clientSecret: clientSecret);

  /// In-process storage for tests and examples.
  static Map<String, Object?> memory(String name) => {'type': 'memory', 'name': name};
}
