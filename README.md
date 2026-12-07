# MST_0.82 (Mishenkin Screen Translator)

**MST — Mishenkin Screen Translator** — лёгкий экранный переводчик на Rust для
Linux (Wayland / X11) в стиле Windows 2000: захват области экрана, локальный
OCR (PP-OCR) и перевод через Google, Yandex, Bing / Edge, Lingva Translate,
MyMemory (включая бесплатные) или OpenRouter. Результат показывается в главном
окне, в прозрачном оверлее поверх оригинала или в отдельном окне ручного
перевода.

Бесплатные движки без API-ключей и капчи: **Google (бесплатный)**,
**Yandex (бесплатный)**, **Bing / Edge (бесплатный)**, **Lingva Translate**
и **MyMemory**. Google и Yandex работают через HTTP-клиент с имитацией
**TLS/HTTP2-отпечатка браузера Chrome** (крейты `wreq` + `wreq-util`, профиль
Chrome 136), поэтому запросы выглядят для сервера как обычный настольный
браузер. Для **MyMemory** можно указать email в настройках — дневной лимит
вырастет с 5 000 до 50 000 символов, а длинные тексты автоматически
разбиваются на части по 450 байт. Приложение использует ровно выбранный
провайдер — без скрытого авто-переключения на другой сервис.

## Системные зависимости (Ubuntu 26.04 / Debian)

```bash
sudo apt install -y build-essential pkg-config cmake clang libclang-dev \
  libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev \
  gstreamer1.0-plugins-base gstreamer1.0-plugins-good \
  gstreamer1.0-tools gstreamer1.0-pipewire libdbus-1-dev libssl-dev \
  rustc cargo xdg-desktop-portal xdg-desktop-portal-gnome gnome-keyring
```

`cmake` и `clang`/`libclang-dev` нужны для сборки BoringSSL (TLS-эмуляция
Chrome). Нужен `rustc`/`cargo` **1.92+** (проверено на 1.93.1).

## Сборка и запуск

```bash
cargo build --release
cp -f target/release/MST MST_0.82

# значок файла бинарника (необязательно, нужен gio):
gio set "$(pwd)/MST_0.82" metadata::custom-icon "file://$(pwd)/assets/icon.png"

./MST_0.82
# точный оверлей на Wayland — через XWayland:
WINIT_UNIX_BACKEND=x11 ./MST_0.82
```

Шрифт **Tahoma** устанавливается в `~/.local/share/fonts/tahoma/` (команда
`fc-cache -fv ~/.local/share/fonts/`) и подхватывается автоматически; копия
лежит в `assets/fonts/tahoma.ttf` и имеет приоритет. Если Tahoma не найден,
используется DejaVu Sans / встроенный шрифт egui.

Все данные MST хранятся в `~/.config/mst/` и `~/.local/share/mst/models/`.
При первом запуске 0.82 настройки, секреты и уже скачанные модели OCR
автоматически переносятся из прежнего каталога приложения.

При каждом запуске актуальный фирменный значок MST перезаписывается в
`~/.local/share/icons/hicolor/{48x48,64x64,128x128}/apps/mst.png` (64 и 128 —
Nearest Neighbor, без размытия) вместе с минимальным `index.theme` и ярлыком
`mst.desktop`; кэш значков обновляется, поэтому панель задач, док и меню
приложений сразу показывают новую иконку.

### Основные CLI-флаги

```bash
./MST_0.82 --toggle            # показать/скрыть окно (по умолчанию)
./MST_0.82 --select-area       # выбрать область экрана
./MST_0.82 --translate-now     # захват -> OCR -> перевод
./MST_0.82 --overlay           # включить/выключить оверлей
./MST_0.82 --pause             # пауза / старт
./MST_0.82 --quit              # выход
./MST_0.82 --install-autostart # автозапуск ~/.config/autostart/mst.desktop
```

Все кнопки и переключатели снабжены классическими жёлтыми подсказками
Windows 2000; у сквозного клика есть пометка, что отключить его можно
клавишей **Пробел (Space)**. В окне **«О программе MST»** есть кнопки
«Открыть папку» для шрифта и конфигурации.

## Первый запуск

1. В диалоге портала выберите **монитор** или **отдельное окно**.
2. Протяните рамкой **область перевода** — она сохранится в
   `~/.config/mst/config.json`.
3. Нажмите **«Старт»**; языки OCR и перевода выбираются в меню
   **«Настройки»** (язык OCR по умолчанию — русский).
4. Провайдер перевода и окно ручного перевода переключаются в главном окне.

Модели OCR скачиваются автоматически при первом запуске; настройки, горячие
клавиши и автозапуск находятся в меню **«Настройки»**.
