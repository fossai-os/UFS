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

    final v = await a.call('vault.create', {'storage': st, 'name': 'Дом', 'password': 'pw', 'insecure_fast_kdf': true}) as Map;
    final vault = v['vault'] as String;
    expect((v['recovery_phrase'] as String).split(' ').length, 24);
    final folder = (await a.call('folder.add', {'vault': vault, 'local_path': fa.path, 'name': 'Docs'}) as Map)['folder'];
    File('${fa.path}/hello.txt').writeAsStringSync('привет');
    await a.call('sync.now', {'vault': vault});

    await expectLater(b.call('vault.open', {'storage': st, 'password': 'bad'}),
        throwsA(isA<UfsError>().having((e) => e.code, 'code', 'wrong_secret')));
    expect(((await b.call('vault.open', {'storage': st, 'password': 'pw'})) as Map)['vault'], vault);
    expect(((await b.call('folder.list', {'vault': vault})) as List).first['name'], 'Docs');
    expect(((await b.call('folder.connect', {'vault': vault, 'folder': folder, 'local_path': fb.path})) as Map)['result'], 'connected');
    await b.call('sync.now', {'vault': vault});
    expect(File('${fb.path}/hello.txt').readAsStringSync(), 'привет');

    File('${fa.path}/hello.txt').writeAsStringSync('A');
    File('${fb.path}/hello.txt').writeAsStringSync('BB');
    await a.call('sync.now', {'vault': vault});
    await b.call('sync.now', {'vault': vault});
    final q = ((await b.call('questions.list')) as List).first as Map;
    expect(q['kind'], 'file_conflict');
    await b.call('questions.answer', {'vault': vault, 'question': q['id'], 'choice': 'keep_both'});
    await b.call('sync.now', {'vault': vault});
    expect(fb.listSync().length, 2);
    await Future<void>.delayed(const Duration(milliseconds: 100));
    expect(events, contains('vault.opened'));
    await sub.cancel();
    await a.close();
    await b.close();
  });
}
