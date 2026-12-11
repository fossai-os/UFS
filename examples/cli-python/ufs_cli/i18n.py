"""Russian and English texts. Language: --lang, UFS_LANG, otherwise the system language."""

from __future__ import annotations

import locale
import os
import sys

_lang = "en"

MESSAGES = {
    # status
    "no_vaults": ("Хранилищ пока нет. Создайте: ufs create, или подключите существующее: ufs open",
                  "No storage yet. Create one: ufs create, or connect an existing one: ufs open"),
    "col_vault": ("ХРАНИЛИЩЕ", "VAULT"), "col_name": ("ИМЯ", "NAME"), "col_type": ("ТИП", "TYPE"),
    "col_state": ("СОСТОЯНИЕ", "STATE"), "col_folders": ("ПАПКИ", "FOLDERS"),
    "col_questions": ("ВОПРОСЫ", "QUESTIONS"), "col_last": ("ПОСЛЕДНЯЯ СИНХР.", "LAST SYNC"),
    "col_folder": ("ПАПКА", "FOLDER"), "col_files": ("ФАЙЛОВ", "FILES"), "col_path": ("ПУТЬ", "LOCAL PATH"),
    "col_size": ("РАЗМЕР", "SIZE"), "col_time": ("ВРЕМЯ", "TIME"), "col_reason": ("ПРИЧИНА", "REASON"),
    "col_device": ("КОМПЬЮТЕР", "COMPUTER"), "col_seen": ("БЫЛ В СЕТИ", "LAST SEEN"),
    "ph_up": ("отправка", "uploading"), "ph_down": ("получение", "downloading"),
    "ph_check": ("проверка изменений", "checking for changes"),
    "of": ("из", "of"), "files": ("файлов", "files"),
    "st_ok": ("всё синхронизировано", "up to date"), "st_sync": ("синхронизация…", "syncing…"),
    "st_locked": ("закрыто, нужен пароль", "locked, password needed"),
    "st_error": ("ошибка", "error"), "st_paused": ("пауза", "paused"),
    "never": ("—", "—"),
    "fs_active": ("синхронизируется", "syncing"), "fs_paused": ("пауза", "paused"),
    "fs_unconnected": ("не подключена здесь", "not connected here"),
    "fs_awaiting": ("ждёт ответа", "waiting for an answer"),
    "fs_unavailable": ("папка недоступна", "folder unavailable"),
    "where_agent": ("служба ufs-agent {0} ({1}, PID {2})", "ufs-agent service {0} ({1}, PID {2})"),
    "where_embedded": ("ядро UFS {0} в этой программе", "UFS core {0} in this program"), "this_pc": ("этот компьютер", "this computer"),
    "via": ("Работает через", "Connected to"),
    # vault
    "ask_name": ("Имя хранилища (например «Дом»): ", "Storage name (e.g. \"Home\"): "),
    "ask_pw_new": ("Новый пароль хранилища: ", "New storage password: "),
    "ask_pw_again": ("Повторите пароль: ", "Repeat the password: "),
    "pw_mismatch": ("Пароли не совпадают.", "The passwords do not match."),
    "pw_short": ("Пароль слишком короткий: нужно не меньше 8 символов.",
                 "The password is too short: at least 8 characters."),
    "ask_pw": ("Пароль хранилища: ", "Storage password: "),
    "ask_phrase": ("Фраза восстановления (24 слова через пробел): ", "Recovery phrase (24 words): "),
    "created": ("Хранилище создано: {0}", "Storage created: {0}"),
    "phrase_title": ("ФРАЗА ВОССТАНОВЛЕНИЯ — перепишите эти 24 слова на бумагу и храните в надёжном месте.\n"
                     "Это единственный способ открыть файлы, если пароль забыт:",
                     "RECOVERY PHRASE — write these 24 words down and keep them safe.\n"
                     "They are the only way to open your files if the password is lost:"),
    "opened": ("Хранилище подключено: {0}", "Storage connected: {0}"),
    "unlocked": ("Хранилище открыто.", "Storage unlocked."),
    "forgot": ("Этот компьютер отключён от хранилища. Данные в хранилище и файлы в папках не тронуты.",
               "This computer is disconnected from the storage. Data in the storage and local files are kept."),
    "confirm_forget": ("Отключить этот компьютер от «{0}»? Введите yes / да: ",
                       "Disconnect this computer from \"{0}\"? Type yes: "),
    "cancelled": ("Отменено.", "Cancelled."),
    "storage_updated": ("Новые данные доступа сохранены, синхронизация продолжается.",
                        "The new access data is saved; synchronization continues."),
    "pw_changed": ("Пароль изменён.", "Password changed."),
    # folders
    "folder_added": ("Папка добавлена: {0} → {1}", "Folder added: {0} → {1}"),
    "user_files": ("Файлы пользователя — все стандартные папки сразу", "User files — all standard folders at once"),
    "user_files_present": ("Все стандартные папки уже добавлены.", "All standard folders are already added."),
    "connected": ("Папка подключена.", "Folder connected."),
    "needs_answer": ("В локальной папке уже есть файлы. Ответьте на вопрос, чтобы продолжить:",
                     "The local folder already has files. Answer the question to continue:"),
    "disconnected": ("Папка больше не синхронизируется на этом компьютере. Файлы остались на месте.",
                     "The folder is no longer synchronized on this computer. The files stay where they are."),
    "paused": ("Пауза включена.", "Paused."), "resumed": ("Синхронизация продолжена.", "Resumed."),
    "no_folders": ("В хранилище пока нет папок. Добавьте: ufs add-folder", "No folders yet. Add one: ufs add-folder"),
    # sync
    "sync_done": ("{0}: отправлено {1}, получено {2}, новых вопросов {3}",
                  "{0}: uploaded {1}, downloaded {2}, new questions {3}"),
    "sync_fail": ("{0}: ошибка — {1}", "{0}: failed — {1}"),
    # questions
    "no_questions": ("Вопросов нет.", "No questions."),
    "answer_hint": ("ответ: ufs answer {0} ВАРИАНТ", "answer: ufs answer {0} CHOICE"),
    "pick": ("Ваш выбор (номер, Enter — пропустить): ", "Your choice (number, Enter to skip): "),
    "pick_all": ("Сделать так же для всех похожих вопросов? [y/N]: ", "Do the same for all similar questions? [y/N]: "),
    "answered": ("Готово.", "Done."),
    # history
    "no_history": ("Сохранённых версий нет.", "No saved versions."),
    "restored": ("Восстановлено: {0}", "Restored: {0}"),
    "reason_replaced": ("заменён новой версией", "replaced by a newer version"),
    "reason_deleted": ("удалён на другом компьютере", "deleted on another computer"),
    "reason_take_remote": ("заменён при подключении папки", "replaced when the folder was connected"),
    # run / events
    "run_started": ("UFS работает в этом окне ({0}). Ctrl+C — остановить.",
                    "UFS is running in this window ({0}). Press Ctrl+C to stop."),
    "run_agent_running": ("Уже работает ufs-agent для этой папки данных — синхронизацию ведёт он.",
                          "ufs-agent is already running for this data folder; it does the syncing."),
    "stopping": ("Останавливаю…", "Stopping…"),
    # errors
    "err": ("ошибка", "error"),
    "not_found_vault": ("Хранилище «{0}» не найдено. Список: ufs status", "No storage matches \"{0}\". See: ufs status"),
    "ambiguous": ("«{0}» подходит к нескольким: {1}", "\"{0}\" matches several: {1}"),
    "not_found_folder": ("Папка «{0}» не найдена. Список: ufs folders", "No folder matches \"{0}\". See: ufs folders"),
    "not_found_question": ("Вопрос «{0}» не найден. Список: ufs questions", "No question matches \"{0}\". See: ufs questions"),
    "need_vault": ("Хранилищ несколько — укажите, какое: {0}", "There are several storages; say which one: {0}"),
    "bad_storage": ("Не понял описание хранилища: {0}", "Cannot read the storage description: {0}"),
    "agent_required": ("ufs-agent не запущен для папки данных {0}", "ufs-agent is not running for data folder {0}"),
    "lib_missing": ("Не найдена библиотека ядра UFS. Положите ufs.dll / libufs.so / libufs.dylib рядом или задайте UFS_LIB.\n{0}",
                    "The UFS core library was not found. Put ufs.dll / libufs.so / libufs.dylib next to it or set UFS_LIB.\n{0}"),
    # storage wizard
    "wiz_title": ("Где хранить данные?", "Where should the data be stored?"),
    "wiz_kinds": ((
        "1  Папка, флешка или сетевой диск (NAS)",
        "2  Nextcloud / ownCloud",
        "3  Облако Mail.ru (WebDAV)",
        "4  Другой WebDAV-сервер",
        "5  GitHub",
        "6  GitLab, Gitea, Forgejo, Gogs, Bitbucket или свой git-сервер",
        "7  SVN",
        "8  Яндекс.Диск (вход через браузер, без паролей)",
    ), (
        "1  A folder, USB stick or network share (NAS)",
        "2  Nextcloud / ownCloud",
        "3  Mail.ru Cloud (WebDAV)",
        "4  Another WebDAV server",
        "5  GitHub",
        "6  GitLab, Gitea, Forgejo, Gogs, Bitbucket or your own git server",
        "7  SVN",
        "8  Yandex Disk (sign in through the browser, no passwords)",
    )),
    "ya_steps": ("Вход в Яндекс.Диск: откройте {0} (на этом компьютере или на телефоне), войдите в аккаунт Яндекса,\nвведите код и нажмите «Принять». UFS получит доступ только к своей папке «Приложения/UFS».",
                 "Signing in to Yandex Disk: open {0} (on this computer or a phone), sign in to Yandex,\nenter the code and press \"Allow\". UFS gets access only to its own folder \"Apps/UFS\"."),
    "ya_done": ("Вход выполнен.", "Signed in."),
    "ya_expired": ("Время на ввод кода вышло — запустите команду заново.", "The code has expired; run the command again."),
    "wiz_pick": ("Номер: ", "Number: "),
    "wiz_path": ("Путь к папке: ", "Folder path: "),
    "wiz_url": ("Адрес (URL): ", "Address (URL): "),
    "wiz_user": ("Логин: ", "User name: "),
    "wiz_pass": ("Пароль приложения / токен (не основной пароль): ", "App password / token (not the main password): "),
    "wiz_owner": ("Владелец репозитория (ваш логин или организация): ", "Repository owner (your login or organization): "),
    "wiz_repo": ("Имя репозитория [ufs-data]: ", "Repository name [ufs-data]: "),
    "wiz_token": ("Токен доступа GitHub (права repo): ", "GitHub access token (repo scope): "),
    "wiz_provider": ("Сервер (gitlab, gitea, forgejo, gogs, bitbucket, git) [gitlab]: ",
                     "Server (gitlab, gitea, forgejo, gogs, bitbucket, git) [gitlab]: "),
    "wiz_oauth": ("Google Drive пока подключается только токенами в JSON-описании (--storage).",
                  "Google Drive can so far be connected only with tokens in a JSON description (--storage)."),
    "testing": ("Проверяю доступ…", "Checking access…"),
    "test_ok": ("Доступ есть: {0}", "Access works: {0}"),
    "test_has_vault": ("В этом месте уже есть хранилище UFS — подключите его командой ufs open.",
                       "There is already a UFS storage here: connect it with ufs open."),
    # tui
    "tui_title": ("UFS — синхронизация папок", "UFS — folder sync"),
    "tui_keys": ("[S] синхронизировать  [Q] вопросы  [F] папки  [A] добавить папку  [H] история  [D] компьютеры  [P] пауза  [X] выход",
                 "[S] sync now  [Q] questions  [F] folders  [A] add folder  [H] history  [D] computers  [P] pause  [X] exit"),
    "tui_events": ("Последние события:", "Recent events:"),
    "tui_questions_waiting": ("Ждут ответа: {0} — нажмите Q", "Waiting for an answer: {0} — press Q"),
    "tui_pick_vault": ("Хранилище (номер): ", "Storage (number): "),
    "tui_press": ("Нажмите любую клавишу…", "Press any key…"),
    "tui_add_how": ("Номер известной папки или путь к любой папке: ", "Number of a known folder or path to any folder: "),
    "tui_restore": ("Номер версии для восстановления (Enter — назад): ", "Version number to restore (Enter to go back): "),
    "tui_paused_all": ("Синхронизация на паузе", "Synchronization is paused"),
}


def _system_lang() -> str:
    if sys.platform == "win32":
        try:
            import ctypes
            return "ru" if ctypes.windll.kernel32.GetUserDefaultUILanguage() & 0x3FF == 0x19 else "en"
        except Exception:
            pass
    for v in ("LC_ALL", "LC_MESSAGES", "LANG"):
        if os.environ.get(v):
            return "ru" if os.environ[v].lower().startswith("ru") else "en"
    try:
        loc = locale.getlocale()[0] or ""
    except Exception:
        loc = ""
    return "ru" if loc.lower().startswith("ru") else "en"


def set_lang(lang: str | None) -> str:
    global _lang
    lang = (lang or os.environ.get("UFS_LANG") or _system_lang()).lower()[:2]
    _lang = "ru" if lang == "ru" else "en"
    return _lang


def lang() -> str:
    return _lang


def t(key: str, *args) -> str:
    ru, en = MESSAGES[key]
    s = ru if _lang == "ru" else en
    return s.format(*args) if args else s
