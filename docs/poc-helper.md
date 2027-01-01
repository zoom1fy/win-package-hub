# Elevated helper: протокол, транспорт, безопасность и исполнение мутаций (T0.4 + T4.1)

Документ фиксирует протокол `wingui-helper-proto`, named-pipe транспорт и
Win32-обёртки `wingui-platform-win`, а также рабочий сервер `win-package-hub-helper.exe`,
который выполняет `Install`/`Uninstall`/`Upgrade` через `WingetProvider` с
потоковым прогрессом, логами и отменой (T4.1).

Всё проверено **без elevation** (in-process тесты: сервер и клиент в одном
medium-IL процессе, провайдер — `FakeProvider`). Реальный запуск через UAC и
проверка standard-user сценария — ручной шаг T4.4, в T4.1 он не выполнялся.
Статусы в `docs/implementation-plan.md` обновляет оркестратор.

## Состав

| Компонент | Где | Назначение |
|---|---|---|
| `wingui-helper-proto` | `crates/helper-proto/**` | wire-DTO, кодек кадров, handshake, nonce |
| `wingui-platform-win` | `crates/platform-win/**` | named pipe server/client (DACL, split), impersonation/SID/PID/путь образа, Job Object, `ShellExecuteExW runas` |
| `wingui-helper` (`win-package-hub-helper.exe`) | `apps/elevated-helper/**` | сервер: handshake, проверка клиента, jobs через `PackageProvider`, логи, манифест, копирование WinMD |
| этот документ | `docs/poc-helper.md` | протокол, безопасность, запуск, ограничения |

`helper-proto` самодостаточен и не зависит от `wingui-core`: wire-DTO собраны из
простых типов, `Uuid` и `serde_json::Value`. Маппинг доменных типов `core` ↔
wire-DTO живёт в `apps/elevated-helper/src/convert.rs` (сторона helper'а) и
появится в runtime-адаптере в T4.2.

Зависимости:

- `helper-proto`: `getrandom 0.3`, `serde`, `serde_json`, `thiserror`,
  `tokio` (`io-util`), `uuid`.
- `platform-win`: `windows` 0.61 (features `Win32_Foundation`, `Win32_Security`,
  `Win32_Security_Authorization`, `Win32_System_JobObjects`, `Win32_System_Pipes`,
  `Win32_System_Registry`, `Win32_System_Threading`, `Win32_UI_Shell`,
  `Win32_UI_WindowsAndMessaging`), `tokio` (named pipes), `helper-proto`.
- `wingui-helper`: `wingui-core`, `wingui-winget` (production-провайдер),
  `wingui-platform-win`, `helper-proto`, `tokio`, `tokio-util` (CancellationToken),
  `chrono` (UTC-метки в логе), `serde_json`; build-dependency `embed-resource 3`;
  dev-dependency `wingui-testkit` (FakeProvider).
- `winget` требует `Microsoft.Management.Deployment.winmd` рядом с exe
  (`WingetProvider` использует Metadata-Based Marshaling для out-of-proc COM).
  `apps/elevated-helper/build.rs` копирует закреплённый WinMD
  (`crates/winget/third_party/microsoft.windowspackagemanager.cominterop.1.29.380/`)
  в `target/<profile>/Microsoft.Management.Deployment.winmd` рядом с
  `win-package-hub-helper.exe`. **Установщик T6.1 обязан класть этот WinMD рядом с
  `win-package-hub-helper.exe` и рядом с `win-package-hub.exe` (T2.2).**

## Модель доверия, handshake и проверка клиента

```
win-package-hub.exe (medium IL)                                  win-package-hub-helper.exe (high IL)
  generate_nonce() -> 32 random bytes hex (64 chars)
  ShellExecuteExW(runas, --pipe-name, --nonce, --app-version, --client-sid, ...)
        │  UAC prompt (пользователь подтверждает)
        └──────────────────────────────────────────────► bind_for_sid(name, client_sid)
                                                         DACL: client_sid RW + SY/BA full
  PipeClient::connect(pipe_name, timeout)                   accept()
        │
        │  ClientMsg::Hello { protocol, app_version, nonce }  (обязательный первый кадр)
        ├──────────────────────────────────────────────────► verify_client():
        │                                                       ImpersonateNamedPipeClient
        │                                                       OpenThreadToken(TokenUser)
        │                                                       SID == --client-sid (иначе client_rejected)
        │                                                       PID + process_image_path → имя образа
        │                                                       == --require-client-name (win-package-hub.exe)
        │                                                       validate_hello_with_winget(...)
        │  ServerMsg::HelloAck { protocol, helper_version, winget_version }
        ◄──────────────────────────────────────────────────┤  (при ошибке: Error + закрытие)
        │
        │  Ping / Install / Uninstall / Upgrade / Cancel / Shutdown
        ├──────────────────────────────────────────────────►
        │  Pong / Accepted / Progress / LogChunk / Finished / Error
        ◄──────────────────────────────────────────────────┤
```

Правила `validate_hello` (`crates/helper-proto/src/handshake.rs`):

1. `hello.protocol == helper_protocol` (`PROTOCOL_VERSION = 1`).
2. `expected_nonce` непустой, `hello.nonce` совпадает побайтно; сравнение
   constant-time. Проверка nonce идёт до проверки версии.
3. `hello.app_version == helper_app_version` — точное совпадение.

`validate_hello_with_winget(..., winget_version)` заполняет
`HelloAck.winget_version`. Helper берёт версию из `provider.status()` с
таймаутом `HELLO_STATUS_TIMEOUT = 2 с`: только `ProviderStatus::Ready(info)`
даёт `info.version` (у `WingetProvider` это версия winget/COM); при таймауте
или не-`Ready` статусе в ack уходит `null`, handshake не блокируется дольше
2 секунд. Для `WingetProvider` первый вызов `status()` может инициализировать
COM дольше 2 с — тогда ack придёт с `winget_version = null`, а инициализация
продолжится в фоне; мутации всё равно идут через провайдер и при его
недоступности завершаются `Error`/`Finished` с типизированной ошибкой.

Ошибки handshake и их стабильные коды (`HandshakeError::code()`) уходят в
`ServerMsg::Error { job_id: None, error }` перед закрытием соединения:

| Вариант | `code` | Когда |
|---|---|---|
| `ProtocolMismatch { client, helper }` | `protocol_mismatch` | разные версии протокола |
| `BadNonce` | `bad_nonce` | nonce пустой/не совпал (или ожидаемый nonce пуст) |
| `VersionMismatch { client, helper }` | `version_mismatch` | `app_version` не совпал точно |

Дополнительные ошибки до/вместо handshake (`job_id: None`):

| `code` | Когда |
|---|---|
| `invalid_frame` | первый кадр не декодируется / превышает лимит (поток рассинхронизирован — закрытие) |
| `client_rejected` | не удалось определить SID клиента, SID ≠ `--client-sid`, либо имя образа клиента не совпало с `--require-client-name` (или не определилось при включённой проверке имени) |
| `handshake_required` | первый валидный кадр — не `Hello` |

Nonce: `generate_nonce() -> String` — 32 случайных байта из ОС CSPRNG
(`getrandom`), 64 hex-символа в нижнем регистре; `is_valid_nonce` проверяет
формат; `try_generate_nonce() -> Result<String, getrandom::Error>`. Nonce
передаётся helper'у аргументом `--nonce` и живёт только на время запуска.

## Формат кадров

- Заголовок: `u32` big-endian — длина тела в байтах.
- Тело: ровно `length` байт UTF-8 JSON.
- Максимум тела: `MAX_FRAME_LEN = 1_048_576` (1 МиБ).
- При чтении длина проверяется **до** выделения буфера и чтения тела: заголовок с
  `len > MAX_FRAME_LEN` сразу даёт `FrameError::TooLarge { len, max }`.
- Нулевая длина — `FrameError::InvalidJson`, тело не читается.
- EOF на заголовке или внутри тела — `FrameError::UnexpectedEof`.
- После `TooLarge` (и после таймаута чтения) поток рассинхронизирован — соединение
  нужно закрывать, а не читать следующий кадр.
- `write_frame` проверяет длину сериализованного тела и возвращает `TooLarge` при
  превышении лимита.

Кодек (`crates/helper-proto/src/codec.rs`): `write_frame`, `read_frame`,
`write_frame_with_limit`, `read_frame_with_limit` поверх
`tokio::io::{AsyncRead, AsyncWrite}`. `platform-win` использует их в
`PipeConnection::{send_frame, recv_frame}`, половинах `PipeReadHalf`/
`PipeWriteHalf`, `PipeClient::{send_frame, recv_frame}` и половинах
`PipeClientReadHalf`/`PipeClientWriteHalf` с лимитом по умолчанию.

JSON-представление: перечисления — internally tagged объекты с полем `"type"` в
`snake_case`; `Scope` и `InstallMode` — строки `snake_case`.

Примеры (успешный install и отменённая job):

```json
{"type":"hello","protocol":1,"app_version":"0.1.0","nonce":"<64 hex>"}
{"type":"hello_ack","protocol":1,"helper_version":"0.1.0","winget_version":"1.9.25200"}
{"type":"install","job_id":"0195...","spec":{"provider":"winget","id":"7zip.7zip","source":"winget","version":null,"scope":"machine","mode":"silent","install_location":null,"accept_package_agreements":true,"skip_dependencies":false}}
{"type":"accepted","job_id":"0195..."}
{"type":"progress","job_id":"0195...","event":{"type":"phase","phase":"downloading"}}
{"type":"log_chunk","job_id":"0195...","seq":0,"lines":["[system] winget install started: ..."]}
{"type":"finished","job_id":"0195...","outcome":{"installed_version":"24.09","reboot_required":false,"already_satisfied":false,"message":null}}
{"type":"error","job_id":"0195...","error":{"code":"cancelled","message":"operation cancelled","retryable":false,"details":"cancelled"}}
```

### Сообщения (`crates/helper-proto/src/message.rs`)

`ClientMsg`:

| Вариант | Поля |
|---|---|
| `Hello(ClientHello)` | `protocol: u32`, `app_version: String`, `nonce: String` |
| `Install` | `job_id: Uuid`, `spec: OpSpec` |
| `Uninstall` | `job_id: Uuid`, `spec: OpSpec` |
| `Upgrade` | `job_id: Uuid`, `spec: OpSpec` |
| `Cancel` | `job_id: Uuid` |
| `Ping` | — |
| `Shutdown` | — |

`ServerMsg`:

| Вариант | Поля |
|---|---|
| `HelloAck(HelloAck)` | `protocol: u32`, `helper_version: String`, `winget_version: Option<String>` |
| `Accepted` | `job_id: Uuid` |
| `Progress` | `job_id: Uuid`, `event: ProgressEvent` |
| `LogChunk` | `job_id: Uuid`, `seq: u64`, `lines: Vec<String>` |
| `Finished` | `job_id: Uuid`, `outcome: OpOutcome` |
| `Pong` | — |
| `Error` | `job_id: Option<Uuid>` (может отсутствовать в JSON), `error: HelperError` |

`OpSpec` (wire-DTO запроса мутации): `provider`, `id`, `source: Option<String>`,
`version: Option<String>`, `scope: Scope`, `mode: InstallMode`,
`install_location: Option<String>`, `accept_package_agreements: bool`,
`skip_dependencies: bool`. `Scope`: `user | machine | any | default | unknown`;
`InstallMode`: `default | silent | interactive`. Опциональные поля при
десериализации по умолчанию `None`; булевы флаги обязательны (согласие
`accept_package_agreements` всегда явное).

`ProgressEvent` (tag `type`): `phase { phase: String }`,
`download { bytes: u64, total: Option<u64>, fraction: Option<f64> }`,
`install { fraction: Option<f64> }`, `message { text: String }`.

`OpOutcome`: `installed_version: Option<String>`, `reboot_required: bool`,
`already_satisfied: bool`, `message: Option<String>`.

`HelperError`: `code: String` (стабильный машинный код), `message: String` (для
логов/диагностики, UI его не парсит), `retryable: bool`,
`details: Option<serde_json::Value>`.

## Имена pipe и DACL

- Полный путь: `\\.\pipe\<name>`; префикс — `PIPE_NAME_PREFIX = r"\\.\pipe\"`.
- Имя по умолчанию (без префикса): `DEFAULT_PIPE_NAME = "win-package-hub-helper"`.
- `<name>` непустое, ≤ 200 символов, без управляющих символов и `\`/`/`.
- Сервер создаёт первый экземпляр с `FILE_FLAG_FIRST_PIPE_INSTANCE` и держит один
  ожидающий экземпляр постоянно: после `accept()` следующий экземпляр создаётся до
  возврата соединения (с тем же security descriptor), поэтому переподключение не
  ловит `ERROR_FILE_NOT_FOUND`.
- Для реального запуска T4.2 генерирует уникальное имя на запуск (например,
  `win-package-hub-helper-<pid>-<random>`), чтобы исключить столкновение с другим
  экземпляром.

Безопасность pipe (`platform-win::security`, `platform-win::pipe`):

- `PipeSecurity::for_client_sid(client_sid)` → SDDL
  `D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;<canonical_sid>)`:
  - `D:P` — protected DACL (без наследуемых ACE);
  - `SY` (LocalSystem) и `BA` (Built-in Administrators) — `GENERIC_ALL`;
  - SID клиента — `GENERIC_READ | GENERIC_WRITE` (`GRGW`), достаточно для
    byte-mode клиента Tokio (`ClientOptions` открывает pipe с read+write);
  - никаких `Everyone`/`Authenticated Users`.
- SID из аргументов/конфига **никогда не подставляется в SDDL сырым**:
  `normalize_sid_string` вызывает `ConvertStringSidToSidW`, затем
  `ConvertSidToStringSidW` и возвращает каноническую строку `S-1-...`
  (SDDL-алиасы `BA`/`SY` тоже канонизируются в числовой SID). Невалидный SID →
  ошибка `ConfigError::InvalidValue { arg: "--client-sid" }` в `parse_args` и
  `ServerError::Security`/`io::ErrorKind::InvalidInput` при повторной проверке в
  `run_server`/`bind_for_sid`.
- `PipeServer::bind_for_sid(pipe_name, client_sid)` и
  `PipeServer::bind_with_security(pipe_name, &PipeSecurity)` (плюс `_with_limit`
  варианты) создают **каждый** экземпляр через
  `ServerOptions::create_with_security_attributes_raw` с
  `SECURITY_ATTRIBUTES { bInheritHandle = false, lpSecurityDescriptor = SD }`;
  security descriptor строится из SDDL через
  `ConvertStringSecurityDescriptorToSecurityDescriptorW` и освобождается
  `LocalFree` сразу после `CreateNamedPipeW` (ядро копирует его в объект pipe).
- `PipeServer::bind(pipe_name)` (default DACL процесса) оставлен для
  транспортных тестов/дефолта; helper использует только `bind_for_sid`.
- После accept helper читает первый кадр и **затем** проверяет клиента: Windows
  разрешает `ImpersonateNamedPipeClient` только после того, как клиент записал в
  pipe, а сервер прочитал из него (`ERROR_CANNOT_IMPERSONATE` = 1368 до этого).
  Проверка SID происходит до `validate_hello` и до отправки `HelloAck`.
  - `PipeConnection::client_sid()` →
    `security::impersonate_client_sid(HANDLE)`: `ImpersonateNamedPipeClient` →
    `OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, OpenAsSelf = true)` →
    `GetTokenInformation(TokenUser)` → `ConvertSidToStringSidW`;
    `RevertToSelf` вызывается RAII-guard'ом на всех путях, включая ошибки.
    Функция полностью синхронная: между impersonation и `RevertToSelf` нет
    `.await`, поток не мигрирует между worker-потоками.
  - `PipeConnection::client_process_id()` → `GetNamedPipeClientProcessId`.
  - `security::process_image_path(pid)` → `OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION)`
    + `QueryFullProcessImageNameW`.
- Сравнение SID — точное равенство канонических строк; сравнение имени образа
  клиента — `eq_ignore_ascii_case` по `file_name` (basename), без пути.

Ограничения модели безопасности (остаток на T4.4/T6.1 и последующие задачи):

- **Подпись клиента (Authenticode / WinVerifyTrust) не проверяется.** Сейчас
  защита — DACL + SID + (опционально) имя образа `win-package-hub.exe` + 256-битный
  nonce. Подмена/подделка `win-package-hub.exe` в каталоге пользователя до T6.1
  (установка в `%ProgramFiles%\win-package-hub\`, подпись) не отсекается. Решение —
  T4.4/T6.1 (подпись helper'а и клиента, проверка издателя/хеша).
- **Нет теста с реальным другим пользователем/низким IL и с UAC.** В medium-IL
  тестах «чужой» SID (`S-1-5-18`) проверяется так: `connect` получает
  `ERROR_ACCESS_DENIED` (raw 5), потому что DACL не пускает medium-IL
  пользователя; если тест запущен elevated-администратором, подключение
  проходит по ACE `BA`, но helper отклоняет клиента с `client_rejected` по SID.
  Отклонение по имени образа (`client_rejected`) проверено детерминированно.
- **Совпадение имени процесса и PID — не аутентификация.** PID/имя пишутся в лог
  и проверяются по настройке, но окончательная аутентификация — SID + nonce +
  (в будущем) подпись.
- **Elevation-диалог UAC и запуск `ShellExecuteExW runas`** в тестах не
  выполняются (см. `docs/poc-helper.md` ниже и T4.4).

## Аргументы `win-package-hub-helper.exe`

```
win-package-hub-helper --pipe-name <name> --nonce <64 hex chars> --app-version <version>
              [--client-sid <SID>] [--log-file <path>]
              [--require-client-name <exe> | --no-client-name-check]
              [--idle-timeout-sec <seconds>]
```

| Аргумент | Обязателен | Описание |
|---|---|---|
| `--pipe-name <name>` | да | короткое имя или полный путь `\\.\pipe\<name>` |
| `--nonce <hex>` | да | 64 hex-символа (32 случайных байта) |
| `--app-version <ver>` | да | ожидаемая версия клиента; helper отвечает ею же в `HelloAck.helper_version` |
| `--client-sid <SID>` | нет (production — да) | SID пользователя-клиента; валидируется и канонизируется. Если не задан — helper пишет предупреждение в лог и использует SID своего процесса (fallback для тестов/ручного запуска). T4.2 передаёт SID явно |
| `--log-file <path>` | нет | путь лог-файла; по умолчанию `%PROGRAMDATA%\win-package-hub\logs\helper.log` (`ProgramData` из окружения, иначе `C:\ProgramData`). Если файл/каталог недоступен — предупреждение и fallback в stderr |
| `--require-client-name <exe>` | нет | требуемое имя файла образа клиента (без пути, сравнение case-insensitive); по умолчанию `win-package-hub.exe` |
| `--no-client-name-check` | нет | отключает проверку имени образа клиента (взаимоисключимо с `--require-client-name`) |
| `--idle-timeout-sec <N>` | нет | 1..=86400, по умолчанию 600 (10 мин) |
| `--help`, `-h` | нет | печатает usage и выходит с кодом 0 |

Поддерживаются формы `--flag value` и `--flag=value` (для `--no-client-name-check`
значение не допускается). Повтор аргумента, неизвестный аргумент, пустое
значение, неверный nonce/имя pipe/SID/таймаут, имя образа с разделителями
пути, конфликт `--require-client-name` + `--no-client-name-check` — ошибка
конфигурации.

Коды выхода: `0` — `Shutdown` от клиента, idle-таймаут, внешний останов (Ctrl+C)
или `ClientLost` (disconnect с активной job'ой); `1` — фатальная ошибка pipe/SID
(bind/accept/security); `2` — ошибка аргументов.

`HelperConfig` (библиотека) содержит: `pipe_name`, `nonce`, `app_version`,
`idle_timeout`, `client_sid: Option<String>`, `log_file: Option<PathBuf>`
(`None` = только stderr; `parse_args` по умолчанию ставит путь в ProgramData),
`require_client_name: Option<String>` (`None` = проверка выключена).

## Протокол исполнения job'ов

Сервер (`wingui_helper::run_server(config, provider: Arc<dyn PackageProvider>, shutdown)`)
принимает подключения последовательно; в одном подключении одновременно
активна **не более одной** job'ы.

1. **Handshake и проверка клиента** (см. выше). После `HelloAck` соединение
   делится на read-half и write-half (`PipeConnection::into_split`).
   Читатель — задача обработки соединения, писатель — отдельная writer-задача,
   единственный владелец write-half.
2. **Очередь исходящих сообщений.** Все `ServerMsg` (кроме handshake-ответов)
   идут через один `mpsc::unbounded_channel<ServerMsg>` в writer-задачу. Это
   гарантирует порядок кадров и отсутствие перемешивания байтов; writer пишет
   кадры последовательно и при ошибке записи завершается (соединение считается
   потерянным).
3. **Install / Uninstall / Upgrade `{ job_id, spec }`**:
   - если уже есть активная job'а →
     `Error { job_id: Some(job_id), error: { code: "busy", retryable: true } }`;
     провайдер не вызывается;
   - `OpSpec` конвертируется в core-запрос (`convert.rs`), с проверкой
     `provider == provider.id()` (в production `"winget"`, в тестах `"fake"`),
     `validate()` core-запроса (id/source/version/install_location) и правил
     маппинга:
     - `scope`: `user → User`, `machine → Machine`, `any | default → Any`;
       `unknown` → `invalid_request` (не является осмысленным scope для новой
       мутации);
     - `mode`: `default | silent | interactive` один-в-один;
     - `version`: `Some` → `Version` (для `install`/`upgrade`), для `uninstall`
       `version` запрещён;
     - `install_location`: принимается только для `install`; для
       `uninstall`/`upgrade` запрещён (core-запросы этих типов не имеют поля —
       молча игнорировать явно заданный путь нельзя);
     - ошибка конвертации/валидации →
       `Error { job_id: Some(job_id), error: { code: "invalid_request", retryable: false, message } }`;
       job не стартует, провайдер не вызывается;
   - иначе создаются `CancellationToken`, `mpsc::channel<core::ProgressEvent>(64)`
     (`PROGRESS_CHANNEL_CAPACITY`), `LogSink` с `JobLogWriter` и `OpCtx`;
     в очередь **сначала** кладётся `Accepted { job_id }`, затем спавнится
     job-задача (провайдер + forwarder прогресса). `Accepted` не может
     оказаться после `Progress`/`LogChunk`/терминального кадра.
   - **Progress**: отдельная forwarder-задача читает `ProgressEvent` из
     core-канала и конвертирует в wire `Progress { job_id, event }`
     (`phase` строки `preparing/downloading/installing/finalizing`, `fraction`
     f32 → f64, `message.text`). После возврата future провайдера (при этом
     `OpCtx` с `ProgressSender` уничтожается) forwarder дожидается закрытия
     канала (ограничено `PROGRESS_DRAIN_TIMEOUT = 2 с`, затем abort) — все
     накопленные progress-события уходят до терминального кадра.
   - **LogChunk**: `JobLogWriter::write_line(stream, line)` синхронно
     форматирует `"[<stream>] <text>"` и кладёт
     `LogChunk { job_id, seq, lines: vec![formatted] }` в тот же FIFO-канал
     writer'а; `seq` — `AtomicU64`, начиная с 0, +1 на каждый chunk (одна
     строка = один chunk). Логи не теряются и не обгоняют `Accepted`/
     терминальный кадр, потому что пишутся до возврата provider-future.
   - **Терминальный кадр** (ровно один, последний):
     - `Ok(outcome)` → `Finished { job_id, outcome }` (core `OpOutcome` →
       wire: `installed_version`, `reboot_required`, `already_satisfied`,
       `message`);
     - `Err(e)` → `Error { job_id: Some(job_id), error: HelperError { code: e.code(),
       message: e.to_string(), retryable: e.is_retryable(), details: serde_json::to_value(&e) } }`.
       В протоколе `Finished` несёт только `OpOutcome`, поэтому ошибка job'ы
       (включая `cancelled`) — это job-scoped `Error` с её `job_id`, а не
       `Finished`; T4.2 должна трактовать `Error { job_id: Some(id) }` как
       терминальный кадр соответствующей job'ы (как до `Accepted` для
       `busy`/`invalid_request`/`unknown_job`, так и после `Accepted` для
       провайдерских ошибок/отмены).
   - После терминального кадра job-задача завершается; reader замечает
     завершение (`JoinHandle`) и очищает активную job'у — можно запускать
     следующую. Если job-задача паникнула, клиент получает
     `Error { job_id: Some(id), error.code: "internal_error" }`.
4. **Cancel `{ job_id }`**:
   - совпадает с активной job'ой → `cancel.cancel()`; отдельного ack в
     протоколе нет, терминальный кадр придёт от job-задачи (обычно
     `Error(code = "cancelled")` от провайдера; если провайдер уже успел
     завершиться успехом — `Finished`). Токен взводится и до старта job-задачи:
     провайдер, проверяющий `ctx.is_cancelled()`/`CancellationToken`, вернёт
     `Cancelled`;
   - нет активной job'ы или `job_id` другой →
     `Error { job_id: Some(job_id), error: { code: "unknown_job", retryable: false } }`.
5. **Ping** → `Pong` в любой момент, в том числе во время активной job'ы
   (Ping'и обновляют idle-таймер и служат heartbeat'ом; рекомендуется каждые
   10 с).
6. **Повторный `Hello`** → `Error { job_id: None, error.code: "unexpected_message" }`,
   соединение остаётся открытым.
7. **Битый/слишком большой кадр** → `Error { job_id: None, error.code: "invalid_frame" }`
   и закрытие соединения (поток рассинхронизирован); если была активная job'а —
   она отменяется, helper завершается с `ClientLost`.
8. **Shutdown**:
   - если активная job'а есть — она отменяется, helper ждёт её завершения до
     `JOB_STOP_GRACE = 5 с` (терминальный кадр `cancelled`/`Finished` успевает
     уйти клиенту через writer; затем writer дожидается очереди до
     `WRITER_JOIN_TIMEOUT = 2 с` и при необходимости абортится), после чего
     выходит `ServerExit::Shutdown`; при превышении grace job-задача абортится;
   - если job'ы нет — writer закрывается, выход `Shutdown`.
9. **Disconnect/EOF**:
   - без активной job'ы — writer закрывается, сервер возвращается к `accept()`
     с тем же nonce (переподключение клиента работает, handshake заново);
   - с активной job'ой — job отменяется и ожидается (до grace), helper выходит
     с `ServerExit::ClientLost` (не продолжает висеть без клиента).
10. **Idle-таймаут** (`--idle-timeout-sec`, по умолчанию 600 с; в тестах
    миллисекунды):
    - на ожидание подключения — выход `IdleTimeout`;
    - на ожидание первого кадра `Hello` — `min(idle_timeout, HELLO_TIMEOUT = 10 с)`,
      по истечении соединение закрывается (сервер продолжает принимать новых
      клиентов);
    - на ожидание каждого следующего кадра клиента — каждый полученный кадр
      (включая `Ping`) перезапускает таймер; при молчании с активной job'ой
      job отменяется и helper выходит `IdleTimeout`; без job'ы — закрывает
      соединение и выходит `IdleTimeout`. Во время долгой job'ы клиент обязан
      слать `Ping`, иначе сработает idle-таймаут.
11. **Внешний `shutdown` future** (Ctrl+C в `main.rs`/сигнал в тестах) —
    отменяет активную job'у (с ожиданием grace) и выходит
    `ServerExit::ExternalShutdown`.

`ServerExit`: `Shutdown | IdleTimeout | ExternalShutdown | ClientLost`.

Любая ошибка отдельного соединения (битый кадр, отказ handshake/проверки
клиента, обрыв) не роняет сервер: она логируется, соединение закрывается, цикл
возвращается к `accept()` (кроме обрыва с активной job'ой — там выход
`ClientLost`).

## Логирование

- `run_server` создаёт простой файловый логгер: `--log-file` (по умолчанию
  `%PROGRAMDATA%\win-package-hub\logs\helper.log`), каталог создаётся при необходимости
  (`create_dir_all`), запись в append-режиме с flush после каждой строки,
  UTC-метка `YYYY-MM-DDTHH:MM:SSZ [win-package-hub-helper] ...`.
- Если файл нельзя открыть/создать (например, нет прав, путь — каталог), helper
  пишет предупреждение в stderr и продолжает работать с логированием в stderr
  (не падает).
- В тестах `HelperConfig.log_file = None` (stderr) или временный путь; ProgramData
  не трогается. `tests/server_flow.rs` проверяет содержимое файла (старт,
  listening, client connected, client verified, handshake accepted, job accepted,
  finished, shutdown) и fallback при недоступном пути.
- Логируются: старт (pipe, app_version, idle_timeout, protocol, client_sid,
  log_file), listening, подключения, проверка клиента (pid/image/SID), handshake
  accepted/rejected, job accepted/invalid/busy/cancel/finished/stopped, ошибки
  writer/accept, idle/external shutdown.

## WinMD рядом с `win-package-hub-helper.exe`

`WingetProvider` активирует out-of-proc COM-сервер winget через
`Microsoft.Management.Deployment.winmd`; без WinMD в каталоге exe активация
падает с `0x80073D54` (`winmd_missing`) и job завершается типизированной ошибкой
провайдера. `build.rs`:

1. встраивает `helper.manifest` (requireAdministrator, dpiAware) через
   `embed_resource::compile("helper.rc", embed_resource::NONE).manifest_required()`
   — только в bin-таргеты, тестовые бинарники остаются без манифеста;
2. копирует закреплённый
   `crates/winget/third_party/microsoft.windowspackagemanager.cominterop.1.29.380/Microsoft.Management.Deployment.winmd`
   в `target/<profile>/Microsoft.Management.Deployment.winmd` (рядом с
   `win-package-hub-helper.exe`; `PROFILE`/`OUT_DIR` учитывают layout build-dir).

Проверка после `cargo build -p wingui-helper`:

```powershell
Get-Item .\target\debug\win-package-hub-helper.exe, .\target\debug\Microsoft.Management.Deployment.winmd
```

**T6.1 (установщик):** положить WinMD рядом с установленным
`win-package-hub-helper.exe` и рядом с `win-package-hub.exe` (T2.2), а также подписывать оба
бинарника. T4.4/T6.1 также должны проверить подпись клиента (Authenticode) в
helper'е.

## Манифест `requireAdministrator`

`apps/elevated-helper/helper.manifest` подключается через `helper.rc`:

```rc
#define RT_MANIFEST 24
1 RT_MANIFEST "helper.manifest"
```

`embed-resource 3` сам находит `rc.exe` из Windows SDK и линкует ресурс только в
бинарные таргеты (`cargo:rustc-link-arg-bins`), у `[[bin]] win-package-hub-helper` стоит
`test = false`. Manifest: `requestedExecutionLevel level="requireAdministrator"
uiAccess="false"`, `supportedOS` Win10/11, `dpiAware = true`
(+ `dpiAwareness = PerMonitorV2, PerMonitor`).

Проверка встроенного манифеста:

```powershell
cargo build -p wingui-helper
$exe = (Resolve-Path .\target\debug\win-package-hub-helper.exe).Path
& 'C:\Program Files (x86)\Windows Kits\10\bin\10.0.26100.0\x64\mt.exe' `
  "-inputresource:$exe;#1" "-out:$env:TEMP\win-package-hub-helper.manifest"
Get-Content "$env:TEMP\win-package-hub-helper.manifest"   # requireAdministrator, dpiAware
# или:
Select-String -Path $exe -Pattern 'requireAdministrator' -Encoding utf8
```

## Ручной запуск elevated helper (manual, требует UAC)

> В T4.1 этот шаг **не выполнялся**; ручной UAC-смоук — T4.4. Запуск
> `win-package-hub-helper.exe` из обычной консоли завершится ошибкой 740 «требуется
> повышение прав»; нужен `Start-Process -Verb RunAs` и подтверждение UAC.

```powershell
cargo build -p wingui-helper

$bytes = [byte[]]::new(32)
[System.Security.Cryptography.RandomNumberGenerator]::Fill($bytes)
$nonce = -join ($bytes | ForEach-Object { $_.ToString('x2') })
$sid = [System.Security.Principal.WindowsIdentity]::GetCurrent().User.Value

$exe = (Resolve-Path .\target\debug\win-package-hub-helper.exe).Path
Start-Process -FilePath $exe `
  -ArgumentList @('--pipe-name', 'win-package-hub-helper-manual', '--nonce', $nonce,
    '--app-version', '0.1.0', '--client-sid', $sid,
    '--require-client-name', 'win-package-hub.exe', '--idle-timeout-sec', '120') `
  -Verb RunAs
```

Ожидаемое поведение:

1. Появляется диалог UAC; после подтверждения запускается elevated
   `win-package-hub-helper.exe` (high IL) и слушает `\\.\pipe\win-package-hub-helper-manual` с
   DACL для `$sid` + SYSTEM + Administrators.
2. Без клиента helper завершается по idle-таймауту (120 с в примере).
3. Клиентский CLI для ручного подключения к pipe в репозитории не входит
   (полноценный клиент — `ElevationBroker` в T4.2); для ручной проверки без
   UAC-клиента достаточно факта появления pipe и процесса. При ручном запуске
   без `--client-sid` helper возьмёт SID своего elevated-процесса и
   предупредит в логе; при UAC с вводом учётных данных другого администратора
   SID запустившего пользователя будет отличаться от SID helper'а — клиент
   обязан передавать `--client-sid` (архитектура §7, T4.2/T4.4).
4. Отказ в UAC означает, что процесс не запущен; `launch_elevated` вернёт
   `LaunchError::Cancelled` (проверяется unit-тестом классификации
   `HRESULT_FROM_WIN32(1223)` без реального диалога).

## Проверки без elevation (T4.1)

```powershell
cargo fmt -p wingui-helper-proto -p wingui-platform-win -p wingui-helper -- --check
cargo clippy -p wingui-helper-proto -p wingui-platform-win -p wingui-helper --all-targets -- -D warnings
cargo test -p wingui-helper-proto -p wingui-platform-win -p wingui-helper
cargo build -p wingui-helper
```

Что покрыто тестами:

- `helper-proto`: roundtrip всех сообщений, формат кадров, `TooLarge` по
  заголовку до чтения тела, нулевой кадр, битый JSON, EOF, несколько кадров
  подряд, handshake (успех, protocol/version/nonce-ошибки, порядок проверок),
  генерация nonce.
- `platform-win` unit: `resolve_pipe_path`; `normalize_sid_string` (валидные SID,
  алиасы, инъекции вроде `S-1-5-18)(A;;GA;;;WD`); `PipeSecurity` SDDL и парсинг
  в security descriptor; `process_image_path` (свой процесс, невалидный PID);
  `quote_args`, классификация ошибок `ShellExecuteExW`, Job Object (terminate,
  kill-on-close), SID текущего пользователя, `is_process_elevated`.
- `platform-win` интеграция (`tests/pipe_integration.rs`): handshake, Ping/Pong,
  обрыв и переподключение, неверный nonce → `Error` + закрытие, не-Hello первый
  кадр, таймаут connect, эксклюзивность имени pipe.
- `platform-win` безопасность (`tests/pipe_security.rs`): `bind_for_sid(current
  user)` принимает нашего клиента, `client_sid() == SID сервера`,
  `client_process_id() == pid теста`, `process_image_path` указывает на текущий
  exe; невалидный SID → ошибка; pipe для чужого SID (`S-1-5-18`) не пускает
  medium-IL пользователя (`ERROR_ACCESS_DENIED`; под elevated-администратором
  подключение проходит по ACE `BA`, но SID-проверка helper'а его отклонит);
  `into_split()` на сервере и клиенте с одновременным чтением/записью.
- `wingui-helper` unit: `parse_args` (все флаги, формы `--flag=value`,
  `--help`, SID/имя/конфликты/дубли/ошибки), конвертация
  `convert.rs` (install/uninstall/upgrade, scope/mode/provider/id/version/
  install_location, outcome, progress, логи, `ProviderError → HelperError` с
  `details`).
- `wingui-helper` интеграция (`tests/server_flow.rs`, in-process, FakeProvider):
  handshake/Ping/Shutdown и повторный Hello; ошибки handshake с закрытием и
  последующим валидным подключением; переподключение; idle без клиента, при
  молчащем клиенте и с активной job'ой (job отменяется); внешний shutdown;
  install/uninstall/upgrade (Accepted → ≥1 Progress и LogChunk с
  последовательными `seq` → Finished, состояние FakeProvider обновилось);
  ошибка провайдера → терминальный `Error` с `code`/`retryable`/`details`,
  Ping и следующая job'а работают; Cancel активной job'ы → `cancelled`, Ping и
  новая job'а работают; unknown Cancel → `unknown_job`; busy на вторую job'у,
  Ping во время job'ы → Pong; невалидные `OpSpec` → `invalid_request` без вызова
  провайдера; disconnect с активной job'ой → отмена и выход `ClientLost`;
  Shutdown с активной job'ой → `cancelled` клиенту и выход `Shutdown`; Ping'и
  удерживают долгую job'у живой дольше idle-таймаута; проверка имени образа
  клиента (свой exe — ok, `win-package-hub.exe` — `client_rejected`); чужой `client_sid`
  → `ERROR_ACCESS_DENIED` или `client_rejected`; fallback `client_sid = None`;
  файловый лог и fallback при недоступном пути.

## Ограничения и открытые вопросы (T4.2 / T4.4 / T6.1)

- **Проверка подписи клиента (Authenticode/WinVerifyTrust)** не реализована;
  остаётся на T4.4/T6.1 (нужен тестовый/реальный сертификат и политика
  издателя). Сейчас проверяются DACL, SID клиента, опционально имя образа;
- **UAC/реальный другой пользователь/standard-user** — только manual (T4.4):
  запуск с `Start-Process -Verb RunAs`, запуск из-под обычного пользователя,
  проверка SID при вводе других учётных данных, отказ UAC;
- **T4.2 (`ElevationBroker`)**: терминальная ошибка job'ы приходит как
  `ServerMsg::Error { job_id: Some(id), error }` (в `Finished` нет поля ошибки);
  `Error` без `job_id` до/вместо handshake означает отказ соединения
  (`client_rejected`, `bad_nonce`, `protocol_mismatch`, `version_mismatch`,
  `invalid_frame`, `handshake_required`); `Accepted` всегда первый кадр job'ы;
  `LogChunk` — одна строка `"[stream] text"` на chunk, `seq` с 0; `busy` и
  `unknown_job` — `retryable = false/true` соответственно; клиент должен
  передавать `--client-sid` и слать `Ping` (рекомендуется каждые 10 с), пока
  job активна; имена pipe уникальны на запуск; helper завершается с
  `ClientLost` при обрыве с активной job'ой (runtime должен показать
  `Interrupted { HelperLost }` и не ретраить мутацию автоматически);
- **`HelloAck.winget_version`** заполняется из `provider.status()` с таймаутом
  2 с; для `WingetProvider` при холодном COM-инициализации может прийти `null`.
  Если T4.2 нужна гарантированная версия — кэшировать/повторять в broker'е;
- **Job Object для дочерних установщиков** (`wingui_platform_win::job_object`)
  реализован и покрыт тестами на уровне API, но в серверный цикл T4.1 не
  встроен: `WingetProvider` запускает COM/CLI-мутации внутри своего процесса,
  а не произвольные дочерние процессы helper'а. При необходимости изоляции
  установщиков это отдельная задача T4.2/T4.4;
- **Один активный job на соединение/helper** — по дизайну T4.1; параллельные
  job'ы отклоняются `busy`. T4.2 сериализует machine-операции (архитектура §7,
  очередь);
- **`wingui-helper` версия/обновление**: handshake требует точного совпадения
  `app_version`; политика обновления helper'а (остановка при пустой очереди) —
  T4.2/T6.1;
- **T6.1 (установщик):** положить `Microsoft.Management.Deployment.winmd` рядом
  с `win-package-hub-helper.exe` и `win-package-hub.exe`, подписать оба бинарника, установить в
  `%ProgramFiles%\win-package-hub\`;
- **Несколько экземпляров helper'а**: имя pipe задаёт запускающая сторона;
  helper использует `FILE_FLAG_FIRST_PIPE_INSTANCE` и упадёт с ошибкой bind при
  коллизии имени (ожидаемо; T4.2 генерирует уникальное имя);
- **Ограничение размера кадра** 1 МиБ (общее для протокола); `LogChunk`
  содержит одну строку, длинные строки winget-логов ограничены провайдером
  (tail ≤ 4000 строк, строки читаются из лог-файла winget).
