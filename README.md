# HydraVPN Setup

## Быстрый старт

### Вариант 1: Через терминал

```bash
cd /mnt/c/Project/HydraVPN
./start_hydravpn.sh
```

### Вариант 2: Через меню приложений

1. Откройте меню приложений
2. Найдите "HydraVPN"
3. Нажмите для запуска

## Автозапуск при старте системы

### Способ 1: Через .desktop файл (рекомендуется)

```bash
# Скопировать desktop entry в автозагрузку
mkdir -p ~/.config/autostart
cp ~/.local/share/applications/hydravpn.desktop ~/.config/autostart/

# Или создать symlink
ln -s ~/.local/share/applications/hydravpn.desktop ~/.config/autostart/hydravpn.desktop
```

### Способ 2: Через systemd user service

Создайте файл `~/.config/systemd/user/hydravpn.service`:

```ini
[Unit]
Description=HydraVPN Client
After=network.target

[Service]
Type=simple
ExecStart=/mnt/c/Project/HydraVPN/start_hydravpn.sh
Restart=always
RestartSec=10

[Install]
WantedBy=default.target
```

Затем:

```bash
systemctl --user daemon-reload
systemctl --user enable hydravpn.service
systemctl --user start hydravpn.service
```

## Ручной запуск компонентов

### Только бэкенд

```bash
cd /mnt/c/Project/HydraVPN
cargo run --bin hydravpn
```

### Только фронтенд

```bash
cd frontend
flutter run -d linux
# или на Windows
cd frontend
$f = "C:\Users\selem\AppData\Local\Flutter\flutter\bin\flutter.bat"; & $f build windows; & $f build apk; & $f build web
```

## Остановка

### Если запущено через скрипт

Нажмите `Ctrl+C` в терминале, где запущен скрипт.

### Если запущено через systemd

```bash
systemctl --user stop hydravpn.service
```

### Принудительная остановка

```bash
pkill -f "hydravpn"
pkill -f "frontend"
```

## Устранение проблем

### Бэкенд не запускается

```bash
# Проверить порт 8081
sudo netstat -tlnp | grep 8081

# Перезапустить
cd /mnt/c/Project/HydraVPN
cargo clean
cargo run --bin hydravpn
```

### Фронтенд не запускается

```bash
# Пересобрать
cd /mnt/c/Project/HydraVPN/frontend
flutter clean
flutter pub get
flutter build linux
```

### Нет иконки в меню

```bash
# Обновить desktop database
update-desktop-database ~/.local/share/applications/
```

## Файлы конфигурации

- **Скрипт запуска**: `/mnt/c/Project/HydraVPN/start_hydravpn.sh`
- **Desktop entry**: `~/.local/share/applications/hydravpn.desktop`
- **Systemd service**: `~/.config/systemd/user/hydravpn.service`
- **Бэкенд**: `/mnt/c/Project/HydraVPN/target/debug/hydravpn`
- **Фронтенд**: `/mnt/c/Project/HydraVPN/frontend/build/linux/x64/release/bundle/frontend`
