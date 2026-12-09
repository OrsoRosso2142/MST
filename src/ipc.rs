//! Local IPC over a Unix domain socket, so a second invocation of the binary
//! forwards a command to the already-running instance.

use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::shared::{Command, Shared};

/// Таймаут чтения команды от клиента: зависший клиент не блокирует поток IPC.
const CLIENT_READ_TIMEOUT: Duration = Duration::from_secs(2);

/// `$XDG_RUNTIME_DIR/mst.sock` (fallback `/tmp`).
pub fn socket_path() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join("mst.sock")
}

/// Отвечает ли кто-нибудь на этом адресе (удаётся ли подключиться).
pub fn is_alive_at(path: &Path) -> bool {
    UnixStream::connect(path).is_ok()
}

/// Отвечает ли уже запущенный экземпляр по стандартному сокету.
pub fn is_alive() -> bool {
    is_alive_at(&socket_path())
}

/// Удалить файл сокета, только если он «мёртвый» (подключение не удаётся).
///
/// Живой сокет не трогаем — иначе можно отобрать его у работающего экземпляра.
pub fn remove_stale_socket(path: &Path) -> bool {
    if !path.exists() {
        return false;
    }
    if is_alive_at(path) {
        tracing::debug!(socket = %path.display(), "IPC socket жив — оставляем");
        return false;
    }
    match std::fs::remove_file(path) {
        Ok(()) => {
            tracing::info!(socket = %path.display(), "удалён мёртвый IPC socket");
            true
        }
        Err(e) => {
            tracing::warn!("IPC: не удалось удалить {path:?}: {e}");
            false
        }
    }
}

/// Send a command to the instance listening on `path`. Returns `true` if the
/// command reached the socket (testable variant of [`send_command`]).
pub fn send_command_at(path: &Path, cmd: &Command) -> bool {
    let Ok(mut stream) = UnixStream::connect(path) else {
        return false;
    };
    let line = format!("{}\n", cmd.to_wire());
    stream.write_all(line.as_bytes()).is_ok()
}

/// Send a command to a running instance. Returns `true` if delivered.
pub fn send_command(cmd: &Command) -> bool {
    send_command_at(&socket_path(), cmd)
}

/// Bind the socket and dispatch incoming commands into the shared queue.
///
/// Возвращает `false`, если сокет уже занят другим экземпляром (или создать его
/// не удалось): демон в этом случае завершается, чтобы не плодить дубликаты
/// (версия 0.95).
pub fn try_serve(shared: Shared) -> bool {
    let path = socket_path();
    // Удаляем файл сокета только если он мёртвый: живой принадлежит
    // работающему экземпляру.
    remove_stale_socket(&path);
    let listener = match UnixListener::bind(&path) {
        Ok(listener) => listener,
        Err(e) => {
            tracing::warn!("IPC: не удалось создать сокет {path:?}: {e}");
            return false;
        }
    };
    tracing::info!(socket = %path.display(), "IPC socket ready");
    std::thread::Builder::new()
        .name("ipc".to_owned())
        .spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                // Ограниченное ожидание: зависший клиент не блокирует поток.
                let _ = stream.set_read_timeout(Some(CLIENT_READ_TIMEOUT));
                let _ = stream.set_write_timeout(Some(CLIENT_READ_TIMEOUT));
                let mut buf = String::new();
                match stream.read_to_string(&mut buf) {
                    Ok(_) => {
                        for line in buf.lines() {
                            if let Some(cmd) = Command::parse(line) {
                                // `ui_ready` показывает, известен ли уже
                                // `egui::Context` (версия 0.86).
                                tracing::info!(
                                    command = %cmd.as_str(),
                                    ui_ready = shared.has_egui_ctx(),
                                    "IPC command"
                                );
                                shared.push_command(cmd);
                            }
                        }
                        let _ = stream.write_all(b"OK\n");
                    }
                    Err(e) => {
                        tracing::warn!("IPC: клиент не прислал команду за {CLIENT_READ_TIMEOUT:?}: {e}");
                    }
                }
            }
        })
        .ok();
    true
}


#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp_socket(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mst-ipc-{}-{name}", std::process::id()));
        fs::create_dir_all(&dir).expect("temp dir");
        dir.join("mst.sock")
    }

    /// Имя сокета — `mst.sock` (версия 0.82).
    #[test]
    fn socket_name_is_mst() {
        assert_eq!(
            socket_path().file_name().and_then(|n| n.to_str()),
            Some("mst.sock")
        );
    }

    #[test]
    fn live_socket_is_kept_and_dead_socket_is_removed() {
        let path = temp_socket("live");
        let _ = fs::remove_file(&path);
        assert!(!is_alive_at(&path), "отсутствующий сокет не отвечает");

        let listener = UnixListener::bind(&path).expect("bind");
        assert!(is_alive_at(&path));
        assert!(!remove_stale_socket(&path), "живой сокет удалять нельзя");
        assert!(path.exists());

        drop(listener);
        assert!(!is_alive_at(&path), "мёртвый сокет не отвечает");
        assert!(remove_stale_socket(&path));
        assert!(!path.exists());

        let _ = fs::remove_dir_all(path.parent().expect("dir"));
    }

    #[test]
    fn missing_socket_file_is_not_an_error() {
        let path = temp_socket("missing");
        let _ = fs::remove_file(&path);
        assert!(!remove_stale_socket(&path));
        let _ = fs::remove_dir_all(path.parent().expect("dir"));
    }

    /// Команда доходит до живого сокета ровно в том виде, в каком её ждёт
    /// сервер (имя команды + перевод строки).
    #[test]
    fn command_reaches_a_live_socket() {
        let path = temp_socket("send");
        let _ = fs::remove_file(&path);
        let listener = UnixListener::bind(&path).expect("bind");
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut buf = String::new();
            let _ = stream.read_to_string(&mut buf);
            buf
        });

        assert!(send_command_at(&path, &Command::ShowHide));
        let received = server.join().expect("server thread");
        assert_eq!(received.trim(), "toggle");

        let _ = fs::remove_file(&path);
        let _ = fs::remove_dir_all(path.parent().expect("dir"));
    }

    /// Мёртвый (несуществующий) сокет: команда не доставляется, паники нет.
    #[test]
    fn command_to_a_dead_socket_returns_false() {
        let path = temp_socket("dead");
        let _ = fs::remove_file(&path);
        assert!(!send_command_at(&path, &Command::Quit));
        let _ = fs::remove_dir_all(path.parent().expect("dir"));
    }

    /// IPC-команда разового перевода области уходит по сокету как
    /// `snip-translate` (версия 0.9, флаг `--snip-translate`).
    #[test]
    fn snip_translate_command_reaches_the_socket() {
        let path = temp_socket("snip");
        let _ = fs::remove_file(&path);
        let listener = UnixListener::bind(&path).expect("bind");
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut buf = String::new();
            let _ = stream.read_to_string(&mut buf);
            buf
        });

        assert!(send_command_at(&path, &Command::SnipTranslate));
        let received = server.join().expect("server thread");
        assert_eq!(received.trim(), "snip-translate");
        assert_eq!(Command::parse(received.trim()), Some(Command::SnipTranslate));

        let _ = fs::remove_file(&path);
        let _ = fs::remove_dir_all(path.parent().expect("dir"));
    }
}
