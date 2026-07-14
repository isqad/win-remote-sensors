# Win Remote Sensors

Небольшой мониторинг Ubuntu-ноутбука из области уведомлений Windows 11. Вся прикладная часть написана на Rust.

## Что уже работает

- Ubuntu agent отдаёт JSON по HTTP и собирает CPU, RAM, load average, uptime и температуры из `/proc` и `hwmon`.
- NVIDIA GPU читается через `nvidia-smi`; AMD/Intel utilization и VRAM — через `/sys/class/drm` там, где драйвер экспортирует эти значения.
- Windows-клиент живёт в области уведомлений панели задач. Высота и цвет индикатора отражают CPU; наведение показывает CPU/GPU/максимальную температуру; левый клик открывает подробности; правый клик предлагает завершить приложение.
- При недоступности Ubuntu значок становится красным и явно показывает состояние offline.
- API защищается Bearer token.

## Архитектура

```text
Ubuntu                                        Windows 11
/proc + /sys + nvidia-smi                     notification area
          │                                          ▲
          ▼                                          │
remote-sensors-agent ── HTTP /v1/metrics ── remote-sensors-client
          │                   JSON                   │
          └── systemd                      Startup shortcut
```

Workspace состоит из трёх crates:

- `remote-sensors-protocol` — общие сериализуемые модели и версия API;
- `remote-sensors-agent` — Linux collector и HTTP server;
- `remote-sensors-client` — нативный Win32 tray client.

## Быстрый запуск

### 1. Ubuntu

Нужен стабильный Rust toolchain. Для разработки:

```bash
cp config/server.toml.example server.toml
openssl rand -hex 32
# вставьте результат как auth_token в server.toml
cargo run --release -p remote-sensors-agent -- --config ./server.toml
```

Проверьте с самой Ubuntu:

```bash
curl -H 'Authorization: Bearer ВАШ_ТОКЕН' http://127.0.0.1:9845/v1/metrics
```

Разрешите порт только для IP Windows-машины (пример для UFW):

```bash
sudo ufw allow from 192.168.1.20 to any port 9845 proto tcp
```

Узнать IP Ubuntu можно командой `hostname -I`. Желательно закрепить адрес ноутбука в DHCP-настройках роутера.

### 2. Windows 11

Установите Rust через rustup, откройте PowerShell в корне репозитория и выполните:

```powershell
.\packaging\windows\install.ps1 -ServerUrl "http://IP_UBUNTU:9845" -AuthToken "ВАШ_ТОКЕН"
```

Скрипт собирает release executable, копирует его в `%LOCALAPPDATA%\Programs\RemoteSensors`, создаёт `%APPDATA%\RemoteSensors\client.toml` и ярлык автозапуска. Windows первоначально помещает новые значки в скрытую часть области уведомлений; перетащите значок на панель или включите его в **Параметры → Персонализация → Панель задач → Другие значки области уведомлений**.

### 3. DEB-пакет

На Ubuntu установите `cargo-deb` и соберите пакет из корня проекта:

```bash
cargo install cargo-deb
cargo deb -p remote-sensors-agent
sudo dpkg -i target/debian/win-remote-sensors-agent_0.1.0_amd64.deb
sudoedit /etc/win-remote-sensors/server.toml
sudo systemctl restart remote-sensors-agent
systemctl status remote-sensors-agent
```

Пакет устанавливает и включает unit автоматически. После изменения токена используйте то же значение в клиенте.

## Почему это не плитка погоды

Windows 11 не предоставляет обычному приложению API для произвольного постоянно видимого текста внутри панели задач. Сторонние Windows Widgets отображаются в доске **Win+W**, а Win32 provider должен быть упакован в MSIX и использовать Windows App SDK/Adaptive Cards. Поэтому MVP использует официальную область уведомлений — единственную поддерживаемую постоянно видимую точку расширения taskbar для обычного desktop-приложения.

Второй UI можно позже добавить как MSIX widget provider, сохранив текущий HTTP API и Ubuntu agent. Сам provider потребует небольшой слой Windows App SDK (официально поддерживаются C# и C++/WinRT); основное приложение и протокол всё равно могут остаться на Rust.

## Безопасность и ограничения

- HTTP в локальной сети не шифрует метрики и токен. Ограничьте порт firewall конкретным IP. Для недоверенной сети используйте WireGuard/Tailscale либо reverse proxy с TLS.
- Agent запускается от root, потому что доступность hwmon зависит от железа и драйвера; unit сильно ограничен systemd sandboxing. На системе, где все нужные sysfs-файлы доступны обычному пользователю, можно создать отдельного системного пользователя.
- Температура GPU AMD/Intel часто уже присутствует в общем списке hwmon. Название GPU из sysfs может быть `card0`, если драйвер не экспортирует `product_name`.
- Период опроса по умолчанию — 2 секунды; это намеренный баланс между отзывчивостью и нагрузкой.

## Разработка

```bash
cargo fmt --all -- --check
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

Agent предназначен для Linux, клиент — для Windows; на другой ОС соответствующий бинарник собирается как диагностическая заглушка.

