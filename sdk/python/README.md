# ufs-sync — UFS для Python

```python
import ufs

with ufs.Client(start_sync=True) as u:
    v = u.create_vault(ufs.storage.webdav("https://cloud.example.com/remote.php/dav/files/me/UFS",
                                          "me", "app-password", flavor="nextcloud"),
                       name="Дом", password="…")
    print("Запишите ключ восстановления:", v["recovery_phrase"])
    u.add_folder(v["vault"], known="desktop")
    u.on_event(lambda e: print(e.name, e.data))
```

Библиотеку ядра ищет так: переменная `UFS_LIB`, затем папка `ufs/native/`, затем системные пути.
Любую команду из [docs/api.md](../../docs/api.md) можно вызвать через `u.call("команда", аргумент=…)`.

Тесты: `UFS_LIB=…/ufs.dll python -m unittest discover -s tests`.
