//! Questions to the user.
//!
//! UFS never decides a conflict on its own. Whenever two computers changed the same thing,
//! a folder is connected to a non-empty local folder, many files disappear at once or a name
//! cannot exist on this OS, a *question* is created. Until it is answered, the affected path is
//! frozen: both versions are kept, nothing is overwritten or deleted.

use crate::model::RemoteVersion;
use crate::settings::Lang;
use serde::{Deserialize, Serialize};
use ufs_format::{FolderId, QuestionId};

/// One side of a conflict as shown to the user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionInfo {
    pub exists: bool,
    pub size: u64,
    pub mtime_ms: i64,
    /// Computer that made this version.
    pub device_name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeleteOrigin {
    /// Files were deleted on this computer.
    Local,
    /// Files were deleted on another computer.
    Remote,
}

/// Comparison of a local folder with a vault folder when connecting a second computer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompareStats {
    pub local_files: usize,
    pub local_bytes: u64,
    pub remote_files: usize,
    pub remote_bytes: u64,
    pub same: usize,
    pub only_local: usize,
    pub only_remote: usize,
    pub different: usize,
    /// Up to [`LIST_CAP`] example paths per category, for the detailed view.
    pub only_local_paths: Vec<String>,
    pub only_remote_paths: Vec<String>,
    pub different_paths: Vec<String>,
}

pub const LIST_CAP: usize = 500;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum QuestionData {
    /// The same file was changed (or changed and deleted, or created twice) on two computers.
    FileConflict { local: VersionInfo, remote: VersionInfo, remote_version: RemoteVersion },
    /// Many files deleted at once.
    MassDelete {
        origin: DeleteOrigin,
        device_name: String,
        paths: Vec<String>,
        folder_total: usize,
        /// For remote deletions: the deletions being held back (parallel to `paths`).
        #[serde(default)]
        held: Vec<RemoteVersion>,
    },
    /// A vault folder is being connected to a local folder that already contains files.
    FirstConnect { local_path: String, stats: CompareStats },
    /// A name that cannot be created on this operating system.
    BadName { problem: String, suggested: String },
}

impl QuestionData {
    pub fn kind(&self) -> &'static str {
        match self {
            QuestionData::FileConflict { .. } => "file_conflict",
            QuestionData::MassDelete { .. } => "mass_delete",
            QuestionData::FirstConnect { .. } => "first_connect",
            QuestionData::BadName { .. } => "bad_name",
        }
    }

    /// Machine-readable ids of the allowed answers.
    pub fn choice_ids(&self) -> Vec<&'static str> {
        match self {
            QuestionData::FileConflict { local, remote, .. } => {
                if local.exists && remote.exists {
                    vec!["keep_local", "keep_remote", "keep_both"]
                } else {
                    vec!["keep_local", "keep_remote"]
                }
            }
            QuestionData::MassDelete { origin: DeleteOrigin::Local, .. } => vec!["delete_everywhere", "restore"],
            QuestionData::MassDelete { origin: DeleteOrigin::Remote, .. } => vec!["delete_here", "keep"],
            QuestionData::FirstConnect { .. } => vec!["merge", "take_remote", "take_local", "cancel"],
            QuestionData::BadName { .. } => vec!["rename", "skip"],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuestionState {
    Open,
    /// Answered, waiting to be carried out by the next synchronization pass.
    Answered,
    Closed,
}

impl QuestionState {
    pub fn as_str(self) -> &'static str {
        match self {
            QuestionState::Open => "open",
            QuestionState::Answered => "answered",
            QuestionState::Closed => "closed",
        }
    }
    pub fn parse(s: &str) -> Self {
        match s {
            "answered" => QuestionState::Answered,
            "closed" => QuestionState::Closed,
            _ => QuestionState::Open,
        }
    }
}

/// Stored question.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuestionRow {
    pub id: QuestionId,
    pub folder: Option<FolderId>,
    pub path: String,
    pub data: QuestionData,
    pub created_ms: u64,
    pub state: QuestionState,
    pub answer: Option<String>,
    /// Free text: how the question ended (e.g. "resolved on ПК-РАБОТА").
    pub note: Option<String>,
}

/// A question rendered for the user interface.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Question {
    pub id: QuestionId,
    pub kind: String,
    pub folder: Option<FolderId>,
    pub folder_name: String,
    pub path: String,
    pub created_ms: u64,
    pub state: QuestionState,
    pub title: String,
    pub explanation: String,
    pub choices: Vec<Choice>,
    pub data: QuestionData,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    pub id: String,
    pub label: String,
    pub description: String,
}

// ---------------------------------------------------------------------------------------------
// Texts
// ---------------------------------------------------------------------------------------------

pub fn format_time(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|t| t.with_timezone(&chrono::Local).format("%d.%m.%Y %H:%M").to_string())
        .unwrap_or_else(|| "?".into())
}

pub fn format_size(bytes: u64, lang: Lang) -> String {
    let (units, sep): (&[&str], char) = match lang {
        Lang::Ru => (&["байт", "КБ", "МБ", "ГБ", "ТБ"], ','),
        Lang::En => (&["bytes", "KB", "MB", "GB", "TB"], '.'),
    };
    if bytes < 1024 {
        return format!("{bytes} {}", units[0]);
    }
    let mut v = bytes as f64;
    let mut i = 0;
    while v >= 1024.0 && i < units.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    format!("{:.1} {}", v, units[i]).replace('.', &sep.to_string())
}

fn describe_version(v: &VersionInfo, lang: Lang) -> String {
    match (lang, v.exists) {
        (Lang::Ru, true) => format!("изменён {}, {}", format_time(v.mtime_ms), format_size(v.size, lang)),
        (Lang::Ru, false) => "удалён".into(),
        (Lang::En, true) => format!("modified {}, {}", format_time(v.mtime_ms), format_size(v.size, lang)),
        (Lang::En, false) => "deleted".into(),
    }
}

/// Name used for the second copy when the user keeps both versions:
/// `Отчёт (с ПК-РАБОТА 2026-12-11 13-58).docx`.
pub fn keep_both_name(file_name: &str, device_name: &str, when_ms: i64, lang: Lang) -> String {
    let when = chrono::DateTime::from_timestamp_millis(when_ms)
        .map(|t| t.with_timezone(&chrono::Local).format("%Y-%m-%d %H-%M").to_string())
        .unwrap_or_default();
    let device: String = device_name.chars().map(|c| if "<>:\"/\\|?*".contains(c) { '_' } else { c }).collect();
    let tag = match lang {
        Lang::Ru => format!("с {device} {when}"),
        Lang::En => format!("from {device} {when}"),
    };
    match file_name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => format!("{stem} ({tag}).{ext}"),
        _ => format!("{file_name} ({tag})"),
    }
}

fn choice(id: &str, label: String, description: String) -> Choice {
    Choice { id: id.into(), label, description }
}

/// Builds title, explanation and choice texts.
pub fn render(q: &QuestionRow, folder_name: &str, lang: Lang) -> Question {
    let name = ufs_format::path::file_name(&q.path).to_string();
    let (title, explanation, choices) = match (&q.data, lang) {
        (QuestionData::FileConflict { local, remote, .. }, Lang::Ru) => {
            let r = &remote.device_name;
            let title = format!("Конфликт: «{name}»");
            let expl = match (local.exists, remote.exists) {
                (true, true) => format!(
                    "Файл «{}» в папке «{folder_name}» изменили и на этом компьютере ({}), и на компьютере {r} ({}). \
                     UFS не знает, какая версия правильная, поэтому ничего не перезаписал: обе версии сохранены, пока вы не решите.",
                    q.path, describe_version(local, lang), describe_version(remote, lang)),
                (true, false) => format!(
                    "На компьютере {r} файл «{}» в папке «{folder_name}» удалили, а на этом компьютере его изменили ({}). \
                     Пока вы не решите, файл остаётся на месте.",
                    q.path, describe_version(local, lang)),
                (false, true) => format!(
                    "На этом компьютере файл «{}» в папке «{folder_name}» удалили, а на компьютере {r} его изменили ({}). \
                     Версия с {r} сохранена в хранилище, пока вы не решите.",
                    q.path, describe_version(remote, lang)),
                (false, false) => format!("Файл «{}» удалён на обоих компьютерах.", q.path),
            };
            let mut c = vec![
                choice("keep_local", "Оставить версию этого компьютера".into(),
                    if local.exists { format!("Версия с {r} уйдёт в историю версий, её можно вернуть.") }
                    else { "Файл будет удалён и на других компьютерах (он останется в истории версий).".into() }),
                choice("keep_remote", format!("Оставить версию с {r}"),
                    if remote.exists { "Файл на этом компьютере заменится; текущая версия сохранится в истории версий UFS.".into() }
                    else { "Файл будет удалён здесь; копия сохранится в истории версий UFS.".into() }),
            ];
            if local.exists && remote.exists {
                c.push(choice("keep_both", "Оставить обе".into(),
                    format!("Рядом появится копия «{}».", keep_both_name(&name, r, remote.mtime_ms, lang))));
            }
            (title, expl, c)
        }
        (QuestionData::FileConflict { local, remote, .. }, Lang::En) => {
            let r = &remote.device_name;
            let title = format!("Conflict: “{name}”");
            let expl = match (local.exists, remote.exists) {
                (true, true) => format!(
                    "“{}” in folder “{folder_name}” was changed both on this computer ({}) and on {r} ({}). \
                     UFS cannot know which version is right, so nothing was overwritten: both versions are kept until you decide.",
                    q.path, describe_version(local, lang), describe_version(remote, lang)),
                (true, false) => format!(
                    "“{}” in folder “{folder_name}” was deleted on {r} but changed on this computer ({}). The file stays until you decide.",
                    q.path, describe_version(local, lang)),
                (false, true) => format!(
                    "“{}” in folder “{folder_name}” was deleted on this computer but changed on {r} ({}). That version is kept in the storage until you decide.",
                    q.path, describe_version(remote, lang)),
                (false, false) => format!("“{}” was deleted on both computers.", q.path),
            };
            let mut c = vec![
                choice("keep_local", "Keep this computer's version".into(),
                    if local.exists { format!("The version from {r} goes to version history and can be restored.") }
                    else { "The file will be deleted on other computers too (it stays in version history).".into() }),
                choice("keep_remote", format!("Keep the version from {r}"),
                    if remote.exists { "The file on this computer is replaced; the current one is kept in UFS version history.".into() }
                    else { "The file is deleted here; a copy is kept in UFS version history.".into() }),
            ];
            if local.exists && remote.exists {
                c.push(choice("keep_both", "Keep both".into(),
                    format!("A copy named “{}” will appear next to it.", keep_both_name(&name, r, remote.mtime_ms, lang))));
            }
            (title, expl, c)
        }
        (QuestionData::MassDelete { origin, device_name, paths, folder_total, .. }, Lang::Ru) => {
            let n = paths.len();
            let sample = paths.iter().take(5).map(|p| format!("«{p}»")).collect::<Vec<_>>().join(", ");
            match origin {
                DeleteOrigin::Local => (
                    format!("Удалено {n} файлов в «{folder_name}»"),
                    format!("На этом компьютере в папке «{folder_name}» удалено {n} из {folder_total} файлов (например: {sample}). \
                             Это может быть случайностью, поэтому UFS пока не удаляет их на других компьютерах."),
                    vec![
                        choice("delete_everywhere", "Удалить и на других компьютерах".into(), "Файлы будут удалены везде и останутся в истории версий.".into()),
                        choice("restore", "Вернуть файлы сюда".into(), "UFS скачает удалённые файлы обратно на этот компьютер.".into()),
                    ],
                ),
                DeleteOrigin::Remote => (
                    format!("{device_name} удалил {n} файлов в «{folder_name}»"),
                    format!("На компьютере {device_name} в папке «{folder_name}» удалено {n} из {folder_total} файлов (например: {sample}). \
                             Пока вы не решите, на этом компьютере они не удаляются."),
                    vec![
                        choice("delete_here", "Удалить и здесь".into(), "Файлы будут удалены на этом компьютере (копии останутся в истории версий UFS).".into()),
                        choice("keep", "Не удалять".into(), "Файлы останутся и будут возвращены на все компьютеры.".into()),
                    ],
                ),
            }
        }
        (QuestionData::MassDelete { origin, device_name, paths, folder_total, .. }, Lang::En) => {
            let n = paths.len();
            let sample = paths.iter().take(5).map(|p| format!("“{p}”")).collect::<Vec<_>>().join(", ");
            match origin {
                DeleteOrigin::Local => (
                    format!("{n} files deleted in “{folder_name}”"),
                    format!("{n} of {folder_total} files were deleted on this computer in “{folder_name}” (e.g. {sample}). \
                             This might be an accident, so UFS has not deleted them on other computers yet."),
                    vec![
                        choice("delete_everywhere", "Delete on other computers too".into(), "Files are deleted everywhere and stay in version history.".into()),
                        choice("restore", "Restore the files here".into(), "UFS downloads the deleted files back to this computer.".into()),
                    ],
                ),
                DeleteOrigin::Remote => (
                    format!("{device_name} deleted {n} files in “{folder_name}”"),
                    format!("{n} of {folder_total} files were deleted on {device_name} in “{folder_name}” (e.g. {sample}). \
                             They are not deleted on this computer until you decide."),
                    vec![
                        choice("delete_here", "Delete them here too".into(), "Files are deleted on this computer (copies stay in UFS version history).".into()),
                        choice("keep", "Keep them".into(), "Files stay and are restored on all computers.".into()),
                    ],
                ),
            }
        }
        (QuestionData::FirstConnect { local_path, stats: s }, Lang::Ru) => (
            format!("Подключение папки «{folder_name}»"),
            format!("Папка «{local_path}» на этом компьютере не пустая: {} файлов ({}). В хранилище: {} файлов ({}). \
                     Совпадают: {}. Только здесь: {}. Только в хранилище: {}. Одинаковое имя, но разное содержимое: {}.",
                s.local_files, format_size(s.local_bytes, lang), s.remote_files, format_size(s.remote_bytes, lang),
                s.same, s.only_local, s.only_remote, s.different),
            vec![
                choice("merge", "Объединить".into(), format!("Файлы, которые есть только с одной стороны, появятся с обеих. По {} файлам с разным содержимым UFS спросит отдельно.", s.different)),
                choice("take_remote", "Взять всё из хранилища".into(), "Папка станет как в хранилище. Местные файлы, которых там нет или которые отличаются, будут перенесены в историю версий UFS (их можно вернуть).".into()),
                choice("take_local", "Отправить всё отсюда".into(), "Хранилище станет как эта папка, у других компьютеров тоже. Прежние версии останутся в истории.".into()),
                choice("cancel", "Отмена".into(), "Ничего не делать, папка не подключается.".into()),
            ],
        ),
        (QuestionData::FirstConnect { local_path, stats: s }, Lang::En) => (
            format!("Connecting folder “{folder_name}”"),
            format!("“{local_path}” on this computer is not empty: {} files ({}). The storage has {} files ({}). \
                     Identical: {}. Only here: {}. Only in the storage: {}. Same name, different content: {}.",
                s.local_files, format_size(s.local_bytes, lang), s.remote_files, format_size(s.remote_bytes, lang),
                s.same, s.only_local, s.only_remote, s.different),
            vec![
                choice("merge", "Merge".into(), format!("Files that exist on one side appear on both. UFS will ask separately about the {} files with different content.", s.different)),
                choice("take_remote", "Take everything from the storage".into(), "The folder becomes like the storage. Local files that differ or are missing there go to UFS version history (restorable).".into()),
                choice("take_local", "Send everything from here".into(), "The storage (and other computers) become like this folder. Previous versions stay in history.".into()),
                choice("cancel", "Cancel".into(), "Do nothing, the folder is not connected.".into()),
            ],
        ),
        (QuestionData::BadName { problem, suggested }, Lang::Ru) => (
            format!("Недопустимое имя: «{name}»"),
            format!("Файл «{}» из папки «{folder_name}» нельзя создать на этом компьютере: имя {problem}.", q.path),
            vec![
                choice("rename", format!("Сохранить как «{suggested}»"), "Файл появится под этим именем на всех компьютерах.".into()),
                choice("skip", "Не скачивать сюда".into(), "Файл останется в хранилище и на других компьютерах.".into()),
            ],
        ),
        (QuestionData::BadName { problem, suggested }, Lang::En) => (
            format!("Invalid name: “{name}”"),
            format!("“{}” from folder “{folder_name}” cannot be created on this computer: the name {problem}.", q.path),
            vec![
                choice("rename", format!("Save as “{suggested}”"), "The file appears under this name on all computers.".into()),
                choice("skip", "Don't download it here".into(), "The file stays in the storage and on other computers.".into()),
            ],
        ),
    };
    Question {
        id: q.id,
        kind: q.data.kind().into(),
        folder: q.folder,
        folder_name: folder_name.into(),
        path: q.path.clone(),
        created_ms: q.created_ms,
        state: q.state,
        title,
        explanation,
        choices,
        data: q.data.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_and_names() {
        assert_eq!(format_size(500, Lang::Ru), "500 байт");
        assert_eq!(format_size(2_202_009, Lang::Ru), "2,1 МБ");
        assert_eq!(format_size(2_202_009, Lang::En), "2.1 MB");
        let n = keep_both_name("Отчёт.docx", "ПК:РАБОТА", 0, Lang::Ru);
        assert!(n.starts_with("Отчёт (с ПК_РАБОТА ") && n.ends_with(").docx"), "{n}");
        assert!(keep_both_name("Makefile", "A", 0, Lang::En).starts_with("Makefile (from A "));
        assert!(keep_both_name(".bashrc", "A", 0, Lang::En).starts_with(".bashrc (from A "));
    }

    #[test]
    fn choices_match_render() {
        let v = |e| VersionInfo { exists: e, size: 1, mtime_ms: 0, device_name: "ПК".into() };
        let rv = RemoteVersion {
            device: ufs_format::DeviceId::random(),
            entry: None,
            vv: Default::default(),
            hlc: ufs_format::Hlc { wall_ms: 0, counter: 0, device: ufs_format::DeviceId::random() },
        };
        for data in [
            QuestionData::FileConflict { local: v(true), remote: v(true), remote_version: rv.clone() },
            QuestionData::FileConflict { local: v(true), remote: v(false), remote_version: rv.clone() },
            QuestionData::MassDelete { origin: DeleteOrigin::Remote, device_name: "X".into(), paths: vec!["a".into()], folder_total: 2, held: vec![] },
            QuestionData::FirstConnect { local_path: "C:\\x".into(), stats: Default::default() },
            QuestionData::BadName { problem: "p".into(), suggested: "s".into() },
        ] {
            let row = QuestionRow { id: QuestionId::random(), folder: None, path: "a/b.txt".into(), data, created_ms: 0, state: QuestionState::Open, answer: None, note: None };
            for lang in [Lang::Ru, Lang::En] {
                let q = render(&row, "F", lang);
                let ids: Vec<_> = q.choices.iter().map(|c| c.id.as_str()).collect();
                assert_eq!(ids, row.data.choice_ids());
                assert!(!q.explanation.is_empty());
            }
        }
    }
}
