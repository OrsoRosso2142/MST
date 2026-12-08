//! Системные горячие клавиши MST (KDE Plasma).
//!
//! MST 0.93.1 поддерживает только KDE Plasma (Wayland / X11). Системные
//! сочетания назначаются тремя способами:
//! * **в один клик из настроек** — блок «Системный шорткат KDE Plasma» на
//!   вкладке «Горячие клавиши»: MST сам создаёт `.desktop`-действие
//!   `~/.local/share/applications/mst-snip.desktop`, прописывает комбинацию в
//!   `~/.config/kglobalshortcutsrc` и уведомляет демон `kglobalaccel`
//!   ([`install_kde_shortcut`]);
//! * **XDG GlobalShortcuts Portal** (`ashpd::desktop::global_shortcuts`) —
//!   нативно поддерживается в KDE Plasma 6 Wayland: сочетания назначаются
//!   системным диалогом портала, команды доходят до MST, даже когда окно
//!   скрыто в трее;
//! * **Параметры системы → Клавиатура → Сочетания клавиш** — пользователь
//!   вставляет готовую команду `/полный/путь/к/MST_0.93.1 --snip-translate`
//!   (или `--toggle`), скопированную кнопкой «Скопировать команду» на вкладке
//!   «Настройки → Горячие клавиши».
//!
//! Команда запуска всегда указывает на текущий бинарник (`current_exe()`),
//! поэтому после обновления на `MST_0.93.1` путь `Exec=` в уже установленном
//! `.desktop`-файле обновляется автоматически при запуске
//! ([`refresh_kde_shortcut_exe`]).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use anyhow::{anyhow, Context, Result};
use ashpd::desktop::global_shortcuts::{GlobalShortcuts, NewShortcut};
use futures_util::StreamExt;

use crate::config::HotkeysConfig;
use crate::shared::{Command, Shared};

/// Абсолютный канонический путь к текущему бинарнику MST.
///
/// `current_exe()` может вернуть путь через символическую ссылку или с
/// относительными компонентами. KDE запускает команду системного сочетания из
/// собственного окружения, где относительный `./MST_0.93.1` не существует,
/// поэтому в настройки клавиатуры обязан попадать именно канонический
/// абсолютный путь (`/home/mine/coding/MST/MST_0.93.1 --snip-translate`).
pub fn current_exe_path() -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?;
    Some(std::fs::canonicalize(&exe).unwrap_or(exe))
}

/// Абсолютный путь к текущему бинарнику в виде строки (или `MST_0.93.1`).
fn current_exe_string() -> String {
    current_exe_path()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "MST_0.93.1".to_string())
}

/// Идентификатор `.desktop`-файла действия в KDE GlobalAccel.
pub const KDE_DESKTOP_ID: &str = "mst-snip.desktop";

/// Имя действия в `.desktop`-файле и в KDE GlobalAccel.
pub const KDE_SHORTCUT_NAME: &str = "MST: Перевести область экрана";

/// Ключ действия в `kglobalshortcutsrc` (`[mst-snip.desktop] _launch=…`).
pub const KDE_ACTION_KEY: &str = "_launch";

/// Действие, на которое ставится системный шорткат KDE (перевод области).
const KDE_ACTION_FLAG: &str = "--snip-translate";

/// `~/.local/share/applications/mst-snip.desktop`.
///
/// Именно этот файл KDE GlobalAccel превращает в действие `mst-snip.desktop`:
/// `X-KDE-GlobalAccel-CommandShortcut=true` разрешает повесить на него
/// сочетание клавиш на уровне всей системы.
pub fn kde_desktop_path() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("applications")
        .join(KDE_DESKTOP_ID)
}

/// `~/.config/kglobalshortcutsrc` — файл сочетаний KDE Plasma.
pub fn kglobalshortcuts_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("kglobalshortcutsrc")
}

/// Привести комбинацию к нотации KDE: `Ctrl+Alt+Shift+Meta+Клавиша`.
///
/// Регистр и порядок модификаторов не важны (`shift+ctrl+x` → `Ctrl+Shift+X`),
/// `print` распознаётся как `Print`. `None` — если клавиши нет вовсе
/// (`""`, `"Ctrl+"`).
pub fn kde_shortcut(shortcut: &str) -> Option<String> {
    let (mut ctrl, mut alt, mut shift, mut meta) = (false, false, false, false);
    let mut key = String::new();
    for part in shortcut.split('+') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => ctrl = true,
            "alt" => alt = true,
            "shift" => shift = true,
            "meta" | "super" | "win" | "cmd" | "command" => meta = true,
            _ => key = kde_key_name(part),
        }
    }
    if key.is_empty() {
        return None;
    }
    let mut combo = String::new();
    for (enabled, name) in [
        (ctrl, "Ctrl"),
        (alt, "Alt"),
        (shift, "Shift"),
        (meta, "Meta"),
    ] {
        if enabled {
            combo.push_str(name);
            combo.push('+');
        }
    }
    combo.push_str(&key);
    Some(combo)
}

/// Имя клавиши в нотации Qt/KDE (`print` → `Print`, `q` → `Q`, `f1` → `F1`).
fn kde_key_name(part: &str) -> String {
    match part.to_ascii_lowercase().as_str() {
        "print" | "prtsc" | "printscreen" | "sysrq" => "Print".to_owned(),
        "esc" | "escape" => "Escape".to_owned(),
        "space" => "Space".to_owned(),
        "del" | "delete" => "Delete".to_owned(),
        "ins" | "insert" => "Insert".to_owned(),
        "pgup" | "pageup" => "PageUp".to_owned(),
        "pgdown" | "pagedown" => "PageDown".to_owned(),
        "return" | "enter" => "Return".to_owned(),
        _ => {
            let mut chars = part.chars();
            match (chars.next(), chars.next()) {
                // Одиночная буква/цифра — в верхнем регистре (`q` → `Q`).
                (Some(c), None) => c.to_ascii_uppercase().to_string(),
                // `F1`, `Home`, `F12` — как есть.
                _ => part.to_owned(),
            }
        }
    }
}

/// Аргумент `Exec=` в нотации `.desktop` (пробелы — в кавычках).
fn exec_arg(exe: &Path) -> String {
    let path = exe.display().to_string();
    if path.contains(' ') {
        format!("\"{path}\"")
    } else {
        path
    }
}

/// Содержимое `mst-snip.desktop` — командный шорткат KDE Plasma 6.
///
/// Формат проверен на KDE Plasma 6.6 (`kglobalaccel` внутри `kwin_wayland`):
/// * `X-KDE-GlobalAccel-CommandShortcut=true` — разрешает повесить сочетание на
///   команду и заставляет GlobalAccel зарегистрировать компонент
///   `mst-snip.desktop` с действием `_launch`;
/// * **`NoDisplay=true` НЕ ставится** — с ним KCM «Параметры системы →
///   Сочетания клавиш» не показывает приложение в списке Applications
///   (именно поэтому `MST: Перевести область экрана` не появлялся);
/// * `StartupNotify=false` — вызов по клавише не показывает «запускается…»;
/// * `Terminal=false` — команда запускается без терминала.
pub fn kde_desktop_entry(exe: &Path) -> String {
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name={name}\n\
         Exec={exec} {flag}\n\
         Icon=mst\n\
         Terminal=false\n\
         StartupNotify=false\n\
         X-KDE-GlobalAccel-CommandShortcut=true\n",
        name = KDE_SHORTCUT_NAME,
        exec = exec_arg(exe),
        flag = KDE_ACTION_FLAG
    )
}

/// Значение ключа `_launch` в `kglobalshortcutsrc` для KDE Plasma 6.
///
/// Формат `<сочетание>,<сочетание по умолчанию>,<имя действия>`; при первом
/// старте демон сам переписывает его в сокращённый вид
/// `[services][mst-snip.desktop] _launch=<сочетание>`.
pub fn kde_shortcut_value(combo: &str) -> String {
    format!("{combo},none,{KDE_SHORTCUT_NAME}")
}

/// Аргументы `kwriteconfig6`/`kwriteconfig5` для записи шортката.
///
/// Plasma 6 хранит командные шорткаты в составной группе
/// `[services][mst-snip.desktop]`, поэтому передаются **два** `--group`
/// (`services`, `mst-snip.desktop`). Вектор можно передать прямо в
/// `std::process::Command::args`.
pub fn kwriteconfig_args(group: &[&str], key: &str, value: &str) -> Vec<String> {
    let mut args = vec!["--file".to_string(), "kglobalshortcutsrc".to_string()];
    for part in group {
        args.push("--group".to_string());
        args.push((*part).to_string());
    }
    args.push("--key".to_string());
    args.push(key.to_string());
    args.push(value.to_string());
    args
}

/// Записать `key=value` в секцию `section` INI-файла (создать при отсутствии).
///
/// Секция передаётся **без** квадратных скобок (`mst-snip.desktop`,
/// `services][mst-snip.desktop`). Существующая строка ключа заменяется,
/// отсутствующая — добавляется в конец секции, отсутствующая секция — в конец
/// файла. Так `kglobalshortcutsrc` правится без потери остальных сочетаний KDE.
pub fn ini_set(contents: &str, section: &str, key: &str, value: &str) -> String {
    let header = format!("[{section}]");
    let mut out: Vec<String> = Vec::new();
    let mut in_section = false;
    let mut written = false;

    for line in contents.lines() {
        let trimmed = line.trim();
        let is_header = trimmed.starts_with('[') && trimmed.ends_with(']');
        if is_header {
            if in_section && !written {
                out.push(format!("{key}={value}"));
                written = true;
            }
            in_section = trimmed == header;
        } else if in_section && !written {
            if trimmed
                .split_once('=')
                .is_some_and(|(existing, _)| existing.trim() == key)
            {
                out.push(format!("{key}={value}"));
                written = true;
                continue;
            }
        }
        out.push(line.to_string());
    }

    if !written {
        if in_section {
            out.push(format!("{key}={value}"));
        } else {
            if out.last().is_some_and(|line| !line.trim().is_empty()) {
                out.push(String::new());
            }
            out.push(header);
            out.push(format!("{key}={value}"));
        }
    }

    let mut text = out.join("\n");
    text.push('\n');
    text
}

/// Прочитать значение `key` из секции `section` INI-файла.
pub fn ini_get(contents: &str, section: &str, key: &str) -> Option<String> {
    let header = format!("[{section}]");
    let mut in_section = false;
    for line in contents.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_section = trimmed == header;
            continue;
        }
        if !in_section {
            continue;
        }
        if let Some((existing, value)) = trimmed.split_once('=')
            && existing.trim() == key
        {
            return Some(value.trim().to_string());
        }
    }
    None
}

/// Удалить секцию `section` из INI-файла вместе со всеми её ключами.
pub fn ini_remove_section(contents: &str, section: &str) -> String {
    let header = format!("[{section}]");
    let mut out: Vec<String> = Vec::new();
    let mut skipping = false;
    for line in contents.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            skipping = trimmed == header;
            if skipping {
                continue;
            }
        }
        if skipping {
            continue;
        }
        out.push(line.to_string());
    }
    let mut text = out.join("\n");
    if !text.is_empty() {
        text.push('\n');
    }
    text
}

/// Записать сочетание в `~/.config/kglobalshortcutsrc` через `kwriteconfig6`
/// (KDE Plasma 6) или `kwriteconfig5` (Plasma 5).
///
/// Возвращает `false`, если ни один инструмент KDE недоступен — тогда вызывающий
/// пишет тот же ключ встроенным INI-редактором.
fn write_kglobalaccel_rc(value: &str) -> bool {
    for tool in ["kwriteconfig6", "kwriteconfig5"] {
        // Plasma 6: `[services][mst-snip.desktop]`, Plasma 5 — та же составная
        // секция; дополнительно пишем верхнеуровневую `[mst-snip.desktop]`.
        let services = kwriteconfig_args(&["services", KDE_DESKTOP_ID], KDE_ACTION_KEY, value);
        let direct = kwriteconfig_args(&[KDE_DESKTOP_ID], KDE_ACTION_KEY, value);
        if run_tool_args(tool, &services) && run_tool_args(tool, &direct) {
            return true;
        }
    }
    false
}

/// Записать `_launch` в `kglobalshortcutsrc` встроенным INI-редактором.
///
/// Используется, когда `kwriteconfig6/5` недоступны (и в юнит-тестах с явным
/// путём): формат тот же, что у `kwriteconfig`.
fn write_kglobalaccel_rc_at(rc_path: &Path, value: &str) -> Result<()> {
    let mut rc = fs::read_to_string(rc_path).unwrap_or_default();
    rc = ini_set(&rc, KDE_DESKTOP_ID, KDE_ACTION_KEY, value);
    // Plasma 6 держит действия служб в составной секции
    // `[services][<desktop id>]` — пишем обе, чтобы сочетание подхватилось.
    let service_section = format!("services][{KDE_DESKTOP_ID}");
    rc = ini_set(&rc, &service_section, KDE_ACTION_KEY, value);
    if let Some(dir) = rc_path.parent() {
        fs::create_dir_all(dir).with_context(|| format!("create {dir:?}"))?;
    }
    fs::write(rc_path, rc).with_context(|| format!("write {rc_path:?}"))
}

/// Установить системный шорткат KDE Plasma в один клик.
///
/// 1. Создаёт/обновляет `.desktop`-действие
///    `~/.local/share/applications/mst-snip.desktop` с абсолютным `Exec=`
///    в формате командного шортката Plasma 6 (без `NoDisplay=true`);
/// 2. записывает комбинацию через `kwriteconfig6` (или `kwriteconfig5`) в
///    `~/.config/kglobalshortcutsrc`: `[services][mst-snip.desktop]` и
///    `[mst-snip.desktop]`, ключ `_launch=<combo>,none,<имя>`;
/// 3. пересобирает кэш служб (`kbuildsycoca6 --noincremental`), вызывает
///    D-Bus `doRegister` и перезапускает standalone-демон `kglobalacceld`
///    (Plasma 5) — в Plasma 6 демон живёт внутри KWin, и компонент
///    подхватывается при следующем запуске KWin.
pub fn install_kde_shortcut(shortcut: &str, exe_path: &Path) -> Result<()> {
    let combo = kde_shortcut(shortcut)
        .ok_or_else(|| anyhow!("не удалось распознать комбинацию «{shortcut}»"))?;
    let desktop_path = kde_desktop_path();
    if let Some(dir) = desktop_path.parent() {
        fs::create_dir_all(dir).with_context(|| format!("create {dir:?}"))?;
    }
    fs::write(&desktop_path, kde_desktop_entry(exe_path))
        .with_context(|| format!("write {desktop_path:?}"))?;

    let value = kde_shortcut_value(&combo);
    if !write_kglobalaccel_rc(&value) {
        write_kglobalaccel_rc_at(&kglobalshortcuts_path(), &value)?;
    }
    notify_kde_globalaccel(true);
    Ok(())
}

/// [`install_kde_shortcut`] с явными путями (используется в юнит-тестах).
///
/// Не вызывает инструменты KDE: правит только переданные файлы, поэтому тесты
/// не трогают настройки реального сеанса.
#[cfg(test)]
pub fn install_kde_shortcut_at(
    shortcut: &str,
    exe_path: &Path,
    desktop_path: &Path,
    rc_path: &Path,
) -> Result<()> {
    let combo = kde_shortcut(shortcut)
        .ok_or_else(|| anyhow!("не удалось распознать комбинацию «{shortcut}»"))?;
    if let Some(dir) = desktop_path.parent() {
        fs::create_dir_all(dir).with_context(|| format!("create {dir:?}"))?;
    }
    fs::write(desktop_path, kde_desktop_entry(exe_path))
        .with_context(|| format!("write {desktop_path:?}"))?;
    write_kglobalaccel_rc_at(rc_path, &kde_shortcut_value(&combo))
}

/// Удалить системный шорткат KDE (файл действия и обе секции конфигурации).
pub fn remove_kde_shortcut() -> Result<()> {
    remove_kde_shortcut_at(&kde_desktop_path(), &kglobalshortcuts_path())?;
    notify_kde_globalaccel(false);
    Ok(())
}

/// [`remove_kde_shortcut`] с явными путями (используется в юнит-тестах).
pub fn remove_kde_shortcut_at(desktop_path: &Path, rc_path: &Path) -> Result<()> {
    match fs::remove_file(desktop_path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(anyhow::Error::new(e).context(format!("remove {desktop_path:?}"))),
    }
    if rc_path.is_file() {
        let rc = fs::read_to_string(rc_path).with_context(|| format!("read {rc_path:?}"))?;
        let service_section = format!("services][{KDE_DESKTOP_ID}");
        let rc = ini_remove_section(&rc, KDE_DESKTOP_ID);
        let rc = ini_remove_section(&rc, &service_section);
        fs::write(rc_path, rc).with_context(|| format!("write {rc_path:?}"))?;
    }
    Ok(())
}

/// Комбинация, установленная в KDE (`Установлен в KDE: Alt+Q`), или `None`.
pub fn installed_kde_shortcut() -> Option<String> {
    installed_kde_shortcut_at(&kglobalshortcuts_path())
}

/// [`installed_kde_shortcut`] с явным путём к `kglobalshortcutsrc`.
pub fn installed_kde_shortcut_at(rc_path: &Path) -> Option<String> {
    let rc = fs::read_to_string(rc_path).ok()?;
    let service_section = format!("services][{KDE_DESKTOP_ID}");
    let value = ini_get(&rc, KDE_DESKTOP_ID, KDE_ACTION_KEY)
        .or_else(|| ini_get(&rc, &service_section, KDE_ACTION_KEY))?;
    // Формат значения KDE: `<сочетание>,<сочетание по умолчанию>,<имя>`.
    let combo = value.split(',').next().unwrap_or("").trim().to_string();
    if combo.is_empty() || combo.eq_ignore_ascii_case("none") {
        None
    } else {
        Some(combo)
    }
}

/// Обновить `Exec=` (и формат) в уже установленном `mst-snip.desktop`.
///
/// Вызывается при запуске новой версии: установленный ранее шорткат KDE
/// продолжает работать, даже если файл бинарника переименован (`MST_0.93.1` →
/// `MST_0.93.1`). KService кэширует `Exec=` в sycoca, поэтому после изменения
/// файла кэш служб пересобирается — иначе клавиша запускала бы старый бинарник.
/// Возвращает `true`, если файл действия был обновлён.
pub fn refresh_kde_shortcut_exe(exe_path: &Path) -> bool {
    let path = kde_desktop_path();
    if !path.is_file() {
        return false;
    }
    let entry = kde_desktop_entry(exe_path);
    if fs::read_to_string(&path).ok().as_deref() == Some(entry.as_str()) {
        return false;
    }
    match fs::write(&path, entry) {
        Ok(()) => {
            tracing::info!(path = %path.display(), "путь шортката KDE обновлён");
            // Компонент уже зарегистрирован в демоне: достаточно пересобрать
            // кэш служб, чтобы новый `Exec=` подхватился (KWin не трогаем).
            rebuild_sycoca();
            kglobalaccel_register_action(true);
            true
        }
        Err(e) => {
            tracing::warn!("не удалось обновить {}: {e}", path.display());
            false
        }
    }
}

/// Запустить инструмент KDE (best-effort): `true`, если он есть и успешен.
fn run_tool(bin: &str, args: &[&str]) -> bool {
    let owned: Vec<String> = args.iter().map(|a| (*a).to_string()).collect();
    run_tool_args(bin, &owned)
}

/// [`run_tool`] с аргументами, собранными во время выполнения.
fn run_tool_args(bin: &str, args: &[String]) -> bool {
    match std::process::Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
    {
        Ok(status) => status.success(),
        Err(e) => {
            tracing::debug!(bin, "инструмент KDE недоступен: {e}");
            false
        }
    }
}

/// Вывод успешно выполненного инструмента (`None` — нет инструмента/ошибка).
fn tool_output(bin: &str, args: &[&str]) -> Option<String> {
    let output = std::process::Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).to_string())
}

/// Пересобрать кэш служб KDE (`kbuildsycoca6/5 --noincremental`).
///
/// Sycoca — единственный источник KService для KDE: без пересборки ни KCM
/// «Сочетания клавиш», ни GlobalAccel не видят новый `mst-snip.desktop`
/// (именно поэтому «MST: Перевести область экрана» не появлялся в списке
/// Applications).
fn rebuild_sycoca() {
    for bin in ["kbuildsycoca6", "kbuildsycoca5"] {
        if run_tool(bin, &["--noincremental"]) {
            return;
        }
    }
    tracing::debug!("kbuildsycoca не найден — кэш служб KDE не пересобран");
}

/// Зарегистрировать (`true`) или снять (`false`) действие в живом демоне.
///
/// Вызывается `doRegister`/`unRegister` для `[mst-snip.desktop, _launch]`.
/// Используются только безопасные методы: `setForeignShortcutKeys` и
/// `globalShortcutsByKey` в KWin 6.6 роняют композитор, поэтому их нет.
fn kglobalaccel_register_action(register: bool) {
    let method = if register { "doRegister" } else { "unRegister" };
    let action = format!("['{KDE_DESKTOP_ID}','{KDE_ACTION_KEY}']");
    // gdbus понимает GVariant-нотацию массива строк.
    if run_tool_args(
        "gdbus",
        &[
            "call".to_string(),
            "--session".to_string(),
            "--dest".to_string(),
            "org.kde.kglobalaccel".to_string(),
            "--object-path".to_string(),
            "/kglobalaccel".to_string(),
            "--method".to_string(),
            format!("org.kde.KGlobalAccel.{method}"),
            action,
        ],
    ) {
        return;
    }
    // busctl: типизированный строковый массив (`as`).
    if run_tool_args(
        "busctl",
        &[
            "--user".to_string(),
            "call".to_string(),
            "org.kde.kglobalaccel".to_string(),
            "/kglobalaccel".to_string(),
            "org.kde.KGlobalAccel".to_string(),
            method.to_string(),
            "as".to_string(),
            "2".to_string(),
            KDE_DESKTOP_ID.to_string(),
            KDE_ACTION_KEY.to_string(),
        ],
    ) {
        return;
    }
    tracing::debug!(method, "D-Bus kglobalaccel недоступен");
}

/// Процесс, владеющий D-Bus-сервисом `org.kde.kglobalaccel`.
///
/// * Plasma 5 — отдельный демон `kglobalacceld`: его можно перезапустить, и он
///   перечитает `kglobalshortcutsrc` и `.desktop` без перезагрузки ПК;
/// * Plasma 6.6 — сервис встроен в `kwin_wayland` (`libKGlobalAccelD.so`):
///   перезапуск KWin закрыл бы графический сеанс, поэтому новый компонент
///   подхватывается при следующем запуске KWin, а не перезапуском сервиса.
fn kglobalaccel_owner() -> Option<String> {
    let status = tool_output("busctl", &["--user", "status", "org.kde.kglobalaccel"])?;
    let pid = status
        .lines()
        .find_map(|line| line.trim().strip_prefix("PID="))?
        .trim();
    let comm = fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
    Some(comm.trim().to_string())
}

/// Уведомить KDE о новом сочетании: кэш служб + живой демон GlobalAccel.
///
/// 1. `kbuildsycoca6/5` пересобирает кэш `.desktop`-файлов;
/// 2. `doRegister`/`unRegister` сообщает действие демону;
/// 3. standalone-демон `kglobalacceld` (Plasma 5) перезапускается, чтобы
///    перечитать `kglobalshortcutsrc`; если сервисом владеет KWin (Plasma 6),
///    перезапуск не выполняется — это закрыло бы сеанс.
///
/// Все операции — best-effort: при их отсутствии сочетание подхватится после
/// входа в сеанс.
fn notify_kde_globalaccel(register: bool) {
    rebuild_sycoca();
    kglobalaccel_register_action(register);
    match kglobalaccel_owner().as_deref() {
        Some(owner) if owner.contains("kwin") => {
            tracing::info!(
                owner,
                "kglobalaccel обслуживается KWin — компонент подхватится при следующем запуске KWin"
            );
        }
        _ => {
            if !run_tool(
                "systemctl",
                &["--user", "restart", "plasma-kglobalaccel.service"],
            ) {
                tracing::debug!(
                    "plasma-kglobalaccel не перезапущен — KDE применит сочетание после входа в сеанс"
                );
            }
        }
    }
}

/// Зарегистрирован ли компонент `mst-snip.desktop` в живом демоне GlobalAccel.
///
/// Проверка — `getComponent`: существующий компонент возвращает объектный путь
/// (`/component/...`), неизвестный — ошибку `NoSuchComponent`. По этому
/// признаку вкладка настроек сообщает, активно сочетание уже сейчас или его
/// подхватит следующий запуск KWin.
pub fn kde_shortcut_live() -> bool {
    if let Some(out) = tool_output(
        "gdbus",
        &[
            "call",
            "--session",
            "--dest",
            "org.kde.kglobalaccel",
            "--object-path",
            "/kglobalaccel",
            "--method",
            "org.kde.KGlobalAccel.getComponent",
            KDE_DESKTOP_ID,
        ],
    ) {
        return out.contains("/component/");
    }
    tool_output(
        "busctl",
        &[
            "--user",
            "call",
            "org.kde.kglobalaccel",
            "/kglobalaccel",
            "org.kde.KGlobalAccel",
            "getComponent",
            "s",
            KDE_DESKTOP_ID,
        ],
    )
    .is_some_and(|out| out.contains("/component/"))
}

/// Действия, для которых MST регистрирует системные сочетания.
///
/// В версии 0.93.1 остались только две операции: снимок области экрана
/// (Spectacle → RapidOCR → перевод) и показ/скрытие окна.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ShortcutAction {
    SnipTranslate,
    ToggleWindow,
}

impl ShortcutAction {
    /// Все действия в порядке приоритета (перевод области — первым).
    pub const ALL: [ShortcutAction; 2] = [
        ShortcutAction::SnipTranslate,
        ShortcutAction::ToggleWindow,
    ];

    /// Имя действия для пользователя.
    pub fn label(self) -> &'static str {
        match self {
            Self::SnipTranslate => "Перевести область экрана (разовый)",
            Self::ToggleWindow => "Показать/скрыть окно",
        }
    }

    /// Название сочетания в системном диалоге XDG GlobalShortcuts Portal.
    pub fn portal_name(self) -> &'static str {
        match self {
            Self::SnipTranslate => "MST: Перевести область экрана",
            Self::ToggleWindow => "MST: Показать/скрыть окно",
        }
    }

    /// CLI-флаг команды.
    pub fn cli_flag(self) -> &'static str {
        match self {
            Self::SnipTranslate => "snip-translate",
            Self::ToggleWindow => "toggle",
        }
    }

    /// Назначенная пользователем комбинация из конфига.
    pub fn binding(self, cfg: &HotkeysConfig) -> &str {
        match self {
            Self::SnipTranslate => &cfg.snip_translate,
            Self::ToggleWindow => &cfg.show_hide,
        }
    }

    /// Команда запуска бинарника `exe` с нужным флагом.
    pub fn command(self, exe: &str) -> String {
        format!("\"{exe}\" --{}", self.cli_flag())
    }

    /// Команда для текущего исполняемого файла (или `MST_0.93.1`, если путь
    /// недоступен — например, в очень ограниченной песочнице).
    pub fn current_command(self) -> String {
        self.command(&current_exe_string())
    }

    /// Команда IPC/портала для этого действия.
    pub fn portal_command(self) -> Command {
        match self {
            Self::SnipTranslate => Command::SnipTranslate,
            Self::ToggleWindow => Command::ShowHide,
        }
    }
}

/// Скомпилировать портальные шорткаты (ID совпадают с `Activated`).
fn portal_shortcuts() -> [NewShortcut; 2] {
    [
        NewShortcut::new("snip_translate", ShortcutAction::SnipTranslate.portal_name()),
        NewShortcut::new("show_hide", ShortcutAction::ToggleWindow.portal_name()),
    ]
}

/// Spawn the global-shortcut listener on a dedicated thread.
pub fn spawn(shared: Shared) {
    std::thread::Builder::new()
        .name("hotkeys".to_owned())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                Ok(rt) => rt,
                Err(e) => {
                    tracing::warn!("hotkeys runtime: {e}");
                    return;
                }
            };
            rt.block_on(async move {
                if let Err(e) = run(shared).await {
                    tracing::warn!("global shortcuts недоступны: {e:#}");
                }
                std::future::pending::<()>().await;
            });
        })
        .ok();
}

async fn run(shared: Shared) -> Result<()> {
    let proxy = GlobalShortcuts::new().await.context("GlobalShortcuts")?;
    let session = proxy
        .create_session(Default::default())
        .await
        .context("create_session")?;
    let shortcuts = portal_shortcuts();
    proxy
        .bind_shortcuts(&session, &shortcuts, None, Default::default())
        .await
        .context("bind_shortcuts")?
        .response()
        .context("bind response")?;
    tracing::info!("global shortcuts bound");

    let mut stream = proxy
        .receive_activated()
        .await
        .context("receive_activated")?;
    loop {
        tokio::select! {
            activated = stream.next() => {
                let Some(activated) = activated else { break };
                let action = match activated.shortcut_id() {
                    "snip_translate" => ShortcutAction::SnipTranslate,
                    "show_hide" => ShortcutAction::ToggleWindow,
                    other => {
                        tracing::debug!(shortcut = other, "ignored shortcut");
                        continue;
                    }
                };
                tracing::info!(shortcut = action.cli_flag(), "global shortcut");
                shared.push_command(action.portal_command());
            }
            _ = shared.wait_configure_shortcuts() => {
                if let Err(e) = proxy
                    .configure_shortcuts(&session, None, Default::default())
                    .await
                {
                    tracing::warn!("не удалось открыть настройку шорткатов портала: {e:#}");
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// У каждого действия свой CLI-флаг и своё имя в диалоге портала.
    #[test]
    fn actions_have_unique_flags_and_portal_names() {
        let cmds: Vec<String> = ShortcutAction::ALL
            .iter()
            .map(|a| a.command("/opt/MST/MST_0.93.1"))
            .collect();
        assert!(cmds.iter().all(|c| c.contains("--")));
        assert!(cmds.iter().any(|c| c.ends_with("--snip-translate")));
        assert!(cmds.iter().any(|c| c.ends_with("--toggle")));

        let mut names: Vec<&str> = ShortcutAction::ALL.iter().map(|a| a.portal_name()).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), ShortcutAction::ALL.len());
        assert!(names.iter().all(|name| name.starts_with("MST:")));

        let mut flags: Vec<&str> = ShortcutAction::ALL.iter().map(|a| a.cli_flag()).collect();
        flags.sort_unstable();
        flags.dedup();
        assert_eq!(flags.len(), ShortcutAction::ALL.len());
    }

    /// Портальные сочетания отправляют в UI те же команды, что и трей.
    #[test]
    fn portal_commands_match_the_shared_commands() {
        assert_eq!(
            ShortcutAction::SnipTranslate.portal_command(),
            Command::SnipTranslate
        );
        assert_eq!(
            ShortcutAction::ToggleWindow.portal_command(),
            Command::ShowHide
        );
        // Портальные шорткаты собираются по одному на действие.
        assert_eq!(portal_shortcuts().len(), ShortcutAction::ALL.len());
    }

    /// Команда системного шортката содержит **абсолютный канонический** путь
    /// к бинарнику: KDE запускает её из своего окружения, где относительный
    /// `./MST_0.93.1` не существует.
    #[test]
    fn shortcut_command_uses_the_canonical_absolute_path() {
        let exe = current_exe_path().expect("путь к тестовому бинарнику");
        assert!(exe.is_absolute(), "путь {} не абсолютный", exe.display());
        let command = ShortcutAction::SnipTranslate.current_command();
        assert_eq!(
            command,
            format!("\"{}\" --snip-translate", exe.display()),
            "команда должна указывать на текущий бинарник"
        );
        assert!(!command.contains("./"), "относительных путей быть не должно");
    }

    /// Комбинация из конфига читается для каждого действия (подписи в UI).
    #[test]
    fn bindings_are_taken_from_the_config() {
        let cfg = HotkeysConfig::default();
        assert_eq!(
            ShortcutAction::SnipTranslate.binding(&cfg),
            cfg.snip_translate
        );
        assert_eq!(ShortcutAction::ToggleWindow.binding(&cfg), cfg.show_hide);
    }

    /// Комбинации форматируются в нотацию KDE: порядок модификаторов
    /// фиксирован (`Ctrl+Alt+Shift+Meta+Клавиша`), регистр не важен.
    #[test]
    fn kde_shortcut_combinations_are_formatted_for_kde() {
        assert_eq!(kde_shortcut("Alt+Q").as_deref(), Some("Alt+Q"));
        assert_eq!(kde_shortcut("alt+q").as_deref(), Some("Alt+Q"));
        assert_eq!(kde_shortcut("shift+ctrl+x").as_deref(), Some("Ctrl+Shift+X"));
        assert_eq!(
            kde_shortcut("Ctrl+Shift+X").as_deref(),
            Some("Ctrl+Shift+X")
        );
        assert_eq!(
            kde_shortcut("meta+shift+s").as_deref(),
            Some("Shift+Meta+S")
        );
        // Print — системное имя KDE для клавиши Print Screen.
        assert_eq!(kde_shortcut("Print").as_deref(), Some("Print"));
        assert_eq!(kde_shortcut("prtsc").as_deref(), Some("Print"));
        // Пустая комбинация и одни модификаторы недопустимы.
        assert_eq!(kde_shortcut(""), None);
        assert_eq!(kde_shortcut("Ctrl+"), None);
        assert_eq!(kde_shortcut("Ctrl+Alt+Shift"), None);
    }

    /// `.desktop`-файл действия: запуск `--snip-translate` текущего бинарника
    /// с `Icon=mst`, `StartupNotify=false` и разрешением GlobalAccel.
    /// `NoDisplay=true` обязан **отсутствовать** — с ним KCM Shortcuts не
    /// показывает «MST: Перевести область экрана» в списке Applications.
    #[test]
    fn kde_desktop_entry_runs_the_snip_action() {
        let entry = kde_desktop_entry(Path::new("/opt/MST/MST_0.93.1"));
        assert!(entry.starts_with("[Desktop Entry]\n"), "entry: {entry}");
        assert!(entry.contains("Type=Application"));
        assert!(entry.contains(&format!("Name={KDE_SHORTCUT_NAME}")));
        assert!(
            entry.contains("Exec=/opt/MST/MST_0.93.1 --snip-translate"),
            "entry: {entry}"
        );
        assert!(entry.contains("Icon=mst"));
        assert!(entry.contains("Terminal=false"));
        assert!(entry.contains("StartupNotify=false"));
        assert!(entry.contains("X-KDE-GlobalAccel-CommandShortcut=true"));
        // Ключ, из-за которого приложение пропадало из KCM Shortcuts.
        assert!(
            !entry.contains("NoDisplay"),
            "NoDisplay скрывает приложение из списка Applications: {entry}"
        );
        // Путь с пробелом экранируется кавычками (требование .desktop).
        let spaced = kde_desktop_entry(Path::new("/opt/MST build/MST_0.93.1"));
        assert!(
            spaced.contains("Exec=\"/opt/MST build/MST_0.93.1\" --snip-translate"),
            "entry: {spaced}"
        );
    }

    /// Значение `_launch` и аргументы `kwriteconfig6` для Plasma 6: ключ
    /// пишется в составную группу `[services][mst-snip.desktop]`.
    #[test]
    fn kwriteconfig_args_target_the_plasma6_service_group() {
        assert_eq!(
            kde_shortcut_value("Alt+Q"),
            format!("Alt+Q,none,{KDE_SHORTCUT_NAME}")
        );
        let args = kwriteconfig_args(&["services", KDE_DESKTOP_ID], KDE_ACTION_KEY, "Alt+Q,none,MST");
        assert_eq!(
            args,
            [
                "--file",
                "kglobalshortcutsrc",
                "--group",
                "services",
                "--group",
                KDE_DESKTOP_ID,
                "--key",
                "_launch",
                "Alt+Q,none,MST",
            ]
        );
        // Верхнеуровневая группа (совместимость с Plasma 5) — один --group.
        let direct = kwriteconfig_args(&[KDE_DESKTOP_ID], KDE_ACTION_KEY, "Alt+Q");
        assert_eq!(
            direct.iter().filter(|a| a.as_str() == "--group").count(),
            1
        );
        assert!(direct.contains(&KDE_DESKTOP_ID.to_string()));
    }

    /// INI-правка `kglobalshortcutsrc`: ключ добавляется, заменяется и удаляется
    /// вместе с секцией, остальные сочетания KDE не теряются.
    #[test]
    fn ini_helpers_update_kglobalshortcutsrc() {
        let base = "[services][org.kde.konsole.desktop]\n_new_tab=Ctrl+Shift+T,none,New Tab\n\n\
                    [org.kde.konsole.desktop]\n_new_tab=Ctrl+Shift+T,none,New Tab\n";
        let value = format!("Alt+Q,none,{KDE_SHORTCUT_NAME}");
        let updated = ini_set(base, KDE_DESKTOP_ID, KDE_ACTION_KEY, &value);
        assert_eq!(
            ini_get(&updated, KDE_DESKTOP_ID, KDE_ACTION_KEY).as_deref(),
            Some(value.as_str())
        );
        // Чужие сочетания сохранились.
        assert_eq!(
            ini_get(&updated, "org.kde.konsole.desktop", "_new_tab").as_deref(),
            Some("Ctrl+Shift+T,none,New Tab")
        );
        // Повторная запись заменяет значение, а не дублирует ключ.
        let replaced = ini_set(&updated, KDE_DESKTOP_ID, KDE_ACTION_KEY, "Print,none,Ответ");
        assert_eq!(
            replaced.matches(&format!("{KDE_ACTION_KEY}=")).count(),
            1,
            "ключ задвоен: {replaced}"
        );
        assert_eq!(
            ini_get(&replaced, KDE_DESKTOP_ID, KDE_ACTION_KEY).as_deref(),
            Some("Print,none,Ответ")
        );
        // Удаление секции убирает и ключ, и заголовок.
        let removed = ini_remove_section(&replaced, KDE_DESKTOP_ID);
        assert!(!removed.contains(&format!("[{KDE_DESKTOP_ID}]")));
        assert!(removed.contains("[org.kde.konsole.desktop]"));
        assert!(ini_get(&removed, KDE_DESKTOP_ID, KDE_ACTION_KEY).is_none());
    }

    /// Установка шортката: создаётся `.desktop`, комбинация попадает в обе
    /// секции `kglobalshortcutsrc`, статус читается обратно, удаление чистит всё.
    #[test]
    fn kde_shortcut_install_and_remove_roundtrip() {
        let dir = std::env::temp_dir().join(format!("mst-kde-hotkey-{}", std::process::id()));
        let apps = dir.join("applications");
        let desktop = apps.join(KDE_DESKTOP_ID);
        let rc = dir.join("kglobalshortcutsrc");
        std::fs::create_dir_all(&apps).unwrap();
        std::fs::write(
            &rc,
            "[services][org.kde.konsole.desktop]\n_new_tab=Ctrl+Shift+T,none,Tab\n",
        )
        .unwrap();

        install_kde_shortcut_at("Ctrl+Shift+X", Path::new("/opt/MST/MST_0.93.1"), &desktop, &rc)
            .expect("шорткат устанавливается");
        assert!(desktop.is_file(), "не создан {}", desktop.display());
        let entry = std::fs::read_to_string(&desktop).unwrap();
        assert!(entry.contains("Exec=/opt/MST/MST_0.93.1 --snip-translate"));
        assert_eq!(
            installed_kde_shortcut_at(&rc).as_deref(),
            Some("Ctrl+Shift+X")
        );

        let rc_text = std::fs::read_to_string(&rc).unwrap();
        let expected = format!("Ctrl+Shift+X,none,{KDE_SHORTCUT_NAME}");
        for section in [KDE_DESKTOP_ID, "services][mst-snip.desktop"] {
            assert_eq!(
                ini_get(&rc_text, section, KDE_ACTION_KEY).as_deref(),
                Some(expected.as_str()),
                "секция {section}"
            );
        }
        // Остальные сочетания KDE не пострадали.
        assert!(rc_text.contains("_new_tab=Ctrl+Shift+T,none,Tab"));

        // Повторная установка обновляет путь и комбинацию.
        install_kde_shortcut_at("Alt+W", Path::new("/usr/local/MST_0.93.1"), &desktop, &rc)
            .expect("шорткат обновляется");
        assert_eq!(installed_kde_shortcut_at(&rc).as_deref(), Some("Alt+W"));
        let entry = std::fs::read_to_string(&desktop).unwrap();
        assert!(entry.contains("Exec=/usr/local/MST_0.93.1 --snip-translate"));

        remove_kde_shortcut_at(&desktop, &rc).expect("шорткат удаляется");
        assert!(!desktop.exists(), "файл действия не удалён");
        assert_eq!(installed_kde_shortcut_at(&rc), None);
        // Повторное удаление — не ошибка.
        remove_kde_shortcut_at(&desktop, &rc).expect("повторное удаление безопасно");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Значение `none` в `kglobalshortcutsrc` означает «сочетание не назначено».
    #[test]
    fn kde_installed_shortcut_ignores_none() {
        let dir = std::env::temp_dir().join(format!("mst-kde-none-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let rc = dir.join("kglobalshortcutsrc");
        std::fs::write(
            &rc,
            format!("[{KDE_DESKTOP_ID}]\n{KDE_ACTION_KEY}=none,none,{KDE_SHORTCUT_NAME}\n"),
        )
        .unwrap();
        assert_eq!(installed_kde_shortcut_at(&rc), None);
        std::fs::write(
            &rc,
            format!(
                "[services][{KDE_DESKTOP_ID}]\n{KDE_ACTION_KEY}=Alt+Q,none,{KDE_SHORTCUT_NAME}\n"
            ),
        )
        .unwrap();
        assert_eq!(installed_kde_shortcut_at(&rc).as_deref(), Some("Alt+Q"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Plasma 6 переписывает значение в сокращённый вид `_launch=Alt+Q` —
    /// статус «Установлен в KDE: Alt+Q» читается и из него.
    #[test]
    fn kde_installed_shortcut_reads_the_compact_plasma6_form() {
        let dir = std::env::temp_dir().join(format!("mst-kde-compact-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let rc = dir.join("kglobalshortcutsrc");
        std::fs::write(
            &rc,
            format!("[services][{KDE_DESKTOP_ID}]\n{KDE_ACTION_KEY}=Alt+Q\n"),
        )
        .unwrap();
        assert_eq!(installed_kde_shortcut_at(&rc).as_deref(), Some("Alt+Q"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
