// Needs the core library: set UFS_LIB to ufs.dll / libufs.so / libufs.dylib.
import 'dart:io';
import 'dart:math';

import 'package:test/test.dart';
import 'package:ufs_sync/ufs_sync.dart';

Directory tmp(String tag) => Directory.systemTemp.createTempSync('ufs-dart-$tag-');

Ufs open(String name) => Ufs.open(UfsConfig(dataDir: tmp('d').path, secretStore: 'file', deviceName: name));

void main() {
  test('version and errors', () async {
    expect(nativeVersion(), isNotEmpty);
    final u = open('PC');
    expect((u.callSync('version') as Map)['protocol'], 1);
    await expectLater(u.call('no.such'), throwsA(isA<UfsError>().having((e) => e.code, 'code', 'unknown_command')));
    await u.close();
  });

  test('two computers', () async {
    final st = Storage.memory('dart-${Random().nextInt(1 << 31)}');
    final fa = tmp('fa'), fb = tmp('fb');
    final a = open('PC-A'), b = open('PC-B');
    final events = <String>[];
    final sub = a.events.listen((e) => events.add(e.name));

    // insecure_fast_kdf is a test-only switch, so the vault is created through the generic call.
    final v = await a.call('vault.create', {'storage': st, 'name': 'Дом', 'password': 'pw', 'insecure_fast_kdf': true}) as Map;
    final vault = v['vault'] as String;
    expect((v['recovery_phrase'] as String).split(' ').length, 24);
    final folder = await a.addFolder(vault, fa.path, name: 'Docs');
    File('${fa.path}/hello.txt').writeAsStringSync('привет');
    expect((await a.syncNow(vault))[vault]['ok'], isTrue);

    await expectLater(b.openVault(st, password: 'bad'), throwsA(isA<UfsError>().having((e) => e.code, 'code', 'wrong_secret')));
    expect(await b.openVault(st, password: 'pw'), vault);
    expect((await b.folders(vault)).first['name'], 'Docs');
    expect(await b.connectFolder(vault, folder, localPath: fb.path), isNull);
    await b.syncNow(vault);
    expect(File('${fb.path}/hello.txt').readAsStringSync(), 'привет');

    File('${fa.path}/hello.txt').writeAsStringSync('A');
    File('${fb.path}/hello.txt').writeAsStringSync('BB');
    await a.syncNow(vault);
    await b.syncNow(vault);
    final q = (await b.questions()).first as Map;
    expect(q['kind'], 'file_conflict');
    await b.answer(vault, q['id'] as String, 'keep_both');
    await b.syncNow(vault);
    expect(fb.listSync().length, 2);
    await Future<void>.delayed(const Duration(milliseconds: 100));
    expect(events, contains('vault.opened'));

    // Devices: both computers are registered in the vault.
    expect((await b.devices(vault)).length, 2);
    expect((await b.getVault(vault))['vault'], vault);

    // History: B's copy is replaced by A's new version; the old one can be restored.
    await a.syncNow(vault); // A takes the answer made on B first
    final old = File('${fb.path}/hello.txt').readAsStringSync();
    File('${fa.path}/hello.txt').writeAsStringSync('version two');
    await a.syncNow(vault);
    await b.syncNow(vault);
    expect(File('${fb.path}/hello.txt').readAsStringSync(), 'version two');
    final versions = (await b.history(vault, folder: folder)).where((h) => h['path'] == 'hello.txt').toList();
    expect(versions, isNotEmpty);
    final restored = await b.restore(vault, versions.first['id'] as int);
    // The name is taken, so the version comes back next to it ("hello (восстановлено …).txt").
    expect(File(restored).readAsStringSync(), old);

    // New access data must open the same vault.
    await expectLater(b.setStorage(vault, Storage.memory('dart-other-${Random().nextInt(1 << 31)}')), throwsA(isA<UfsError>()));
    await b.setStorage(vault, st);

    // New recovery phrase: 24 words, and it opens the vault on a third computer.
    final phrase = await a.renewRecoveryPhrase(vault);
    expect(phrase.split(' ').length, 24);
    final c = open('PC-C');
    expect(await c.openVault(st, recoveryPhrase: phrase), vault);
    await c.unlockVault(vault, password: 'pw');
    await c.close();
    expect(() => b.openVault(st), throwsArgumentError);

    await sub.cancel();
    await a.close();
    await b.close();
  });

  test('storage helpers', () {
    expect(Storage.gitSsh('git@host:me/r.git', 'git', 'C:/k/id_ed25519', provider: 'gitea'), {
      'type': 'git',
      'url': 'git@host:me/r.git',
      'provider': 'gitea',
      'auth': {'type': 'ssh_key', 'user': 'git', 'private_key': 'C:/k/id_ed25519'},
    });
    expect(Storage.svn('u'), {'type': 'svn', 'url': 'u'});
    expect(Storage.googleDrive('t'), {'type': 'gdrive', 'access_token': 't'});
    expect(Storage.github('o', 'r', 't', createRepo: false)['create_repo'], isFalse);
  });

  test('closed client', () async {
    final u = open('PC-X');
    await u.close();
    await expectLater(u.vaults(), throwsA(isA<UfsError>().having((e) => e.code, 'code', 'closed')));
  });
}
