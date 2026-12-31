# PoC T0.2: read-only доступ к winget через COM API

Дата проверки: 2026-12-31 (UTC). Статус: выполнено, read-only доступ подтверждён.

## 1. Окружение

| Параметр | Значение |
|---|---|
| ОС | Windows 10 Pro (ProductName в реестре), DisplayVersion 25H2, сборка 26200.10251, x64 |
| winget (`winget --version`) | `v1.30.320` |
| App Installer (`Get-AppxPackage Microsoft.DesktopAppInstaller`) | `1.30.320.0` |
| Rust / Cargo | `rustc 1.101.0`, `cargo 1.101.0` |
| `windows-bindgen` (только генерация) | `0.104.0` (Edition 2024, требует Rust >= 1.93) |
| Runtime-крейты | `windows-core`, `windows-collections`, `windows-future`, `windows-reference`, `windows-time` `0.101.0` |
| Права | обычные (medium IL), без UAC |

Пакеты не устанавливались и не удалялись, настройки winget не менялись. Выполнялись только
чтение и запросы `GetPackageCatalogs` / `Connect` / `FindPackages` / `IsUpdateAvailable`.
Сервер winget при этом сам обновляет индекс источников (в ходе сессии версия MSIX-пакета
источника сменилась с `...1001.8` на `...1344.43`); это штатное поведение winget, не
явный `winget source update`.

## 2. Источник метаданных и генерация привязок

- NuGet: `Microsoft.WindowsPackageManager.ComInterop` **1.29.380**
  (`https://api.nuget.org/v3-flatcontainer/microsoft.windowspackagemanager.cominterop/1.29.380/microsoft.windowspackagemanager.cominterop.1.29.380.nupkg`,
  SHA-256 `09656D66CF4F5D101EA4ED3FEDB0733CA76FA224DFE6AD758BE247903E9DE696`).
- Закоммичены в `crates/winget/third_party/microsoft.windowspackagemanager.cominterop.1.29.380/`:
  - `Microsoft.Management.Deployment.winmd` (64 280 байт, SHA-256
    `b101a7a50b4698af369a57ec4cfbcd2df934333e2b4b8fe4ba27968f3faf7d69`) — из
    `lib/uap10.0/Microsoft.Management.Deployment.winmd`;
  - `NOTICE.txt` (из корня пакета), `Microsoft.WindowsPackageManager.ComInterop.nuspec`,
    `SOURCE.md` с происхождением и хешами.
- Генератор: `tools/winget-bindgen` — отдельный пакет **вне корневого workspace**
  (собственный `Cargo.lock`, зависимость `windows-bindgen = "=0.104.0"` + `sha2` для
  проверки хеша WinMD). Обычная сборка `wingui-winget` не требует .NET, Windows SDK,
  `windows-bindgen` или установленного `clr`/`dotnet`.
- Воспроизводимый скрипт: `scripts/gen-winget-bindings.ps1`. Если WinMD отсутствует или
  передан `-ForceDownload`, скрипт скачивает закреплённый `.nupkg`, проверяет SHA-256,
  распаковывает WinMD/NOTICE/nuspec и запускает
  `cargo run --manifest-path tools/winget-bindgen/Cargo.toml --locked --target-dir target/winget-bindgen-tool`.
- Результат: `crates/winget/src/com/bindings.rs` (~8 100 строк) с шапкой: источник, версия,
  SHA-256, дата UTC, команда генерации, «DO NOT EDIT BY HAND». Модуль помечен
  `#[rustfmt::skip]` и локальным `#[allow(...)]` для сгенерированного кода.
- Версия WinMD из NuGet (1.29.380) успешно работает с сервером winget 1.30.320. В самом
  App Installer 1.30.320 лежит более новый `Microsoft.Management.Deployment.winmd`
  (64 832 байт), но для MBM достаточно закреплённого 1.29.380.

## 3. Активация COM: что работает и что нет

`PackageManager` и вспомогательные классы — out-of-proc COM-серверы
(`WindowsPackageManagerServer.exe`) из MSIX-пакета Desktop App Installer.

### 3.1. Рабочий способ

1. Поток инициализируется как MTA: `CoInitializeEx(nullptr, COINIT_MULTITHREADED)`.
2. Класс создаётся напрямую:
   `CoCreateInstance(CLSID, nullptr, CLSCTX_LOCAL_SERVER, IID_default_interface, &ptr)`.
3. `Microsoft.Management.Deployment.winmd` лежит **рядом с исполняемым файлом**
   (`winget-poc.exe`). Это обязательно: в App Installer 1.30.320 в `AppxManifest.xml`
   proxyStub-расширение перечисляет только интерфейсы `Microsoft.Management.Configuration`,
   а для `Microsoft.Management.Deployment` MBM (Metadata-Based Marshaling) берёт метаданные
   из WinMD, развёрнутого вместе с приложением. Без WinMD рядом с exe типизированная
   активация падает с `0x80073D54` («Не удалось найти регистрацию прокси-сервера для IID:
   {B375E3B9-...}»). WinMD в текущем каталоге или в `PATH` **не** находится — только рядом
   с exe.

Для PoC `apps/winget-poc/build.rs` копирует закреплённый WinMD в каталог профиля
(`target/<profile>/`) рядом с `winget-poc.exe`. Для будущего приложения WinMD должен
устанавливаться рядом с exe установщиком.

| Класс | CLSID (prod, из AppxManifest / winget-cli `Factory.cpp`) | Default IID, запрашиваемый `CoCreateInstance` |
|---|---|---|
| `PackageManager` | `C53A4F16-787E-42A4-B304-29EFFB4BF597` | `IPackageManager` `B375E3B9-F2E0-5C93-87A7-B67497F7E593` |
| `FindPackagesOptions` | `572DED96-9C60-4526-8F92-EE7D91D38C1A` | `IFindPackagesOptions` `A5270EDD-7DA7-57A3-BACE-F2593553561F` |
| `PackageMatchFilter` | `D02C9DAF-99DC-429C-B503-4E504E4AB000` | `IPackageMatchFilter` `D981ECA3-4DE5-5AD7-967A-698C7D60FC3B` |
| `CreateCompositePackageCatalogOptions` | `526534B8-7E46-47C8-8416-B1685C327D37` | `ICreateCompositePackageCatalogOptions` `21ABAA76-089D-51C5-A745-C85EEFE70116` |

`IPackageManager7` (`90EEFB2D-222A-550A-8B52-31095EF7CE0A`, метод `Version`) и остальные
версионные интерфейсы получаются через `QueryInterface` (`cast`) от `IPackageManager`.

### 3.2. Что не сработало (и почему)

- `RoGetActivationFactory("Microsoft.Management.Deployment.PackageManager")` →
  `REGDB_E_CLASSNOTREG` (0x80040154): класс не зарегистрирован для обычной WinRT-активации.
- `PackageManager::new()` из сгенерированных биндингов (reg-free активация через
  `Microsoft.Management.Deployment.dll` из NuGet) без WinMD падает на `QueryInterface` с
  `0x80073D54`; с WinMD + нативной DLL работает. Нативная DLL
  (`bin/win-x64/native/{static,dynamic}/Microsoft.Management.Deployment.dll`) не нужна, если
  использовать прямой `CoCreateInstance`; в репозиторий она не добавлялась.
- `CoCreateInstance` без WinMD:
  - `IID_IUnknown` / `IID_IInspectable` → `S_OK` (объект создаётся);
  - любой типизированный `IPackageManager`..`IPackageManager8` → `0x80073D54`;
  - `QI` с `IUnknown` на `IPackageManager` → `0x80073D54` (нет proxy-регистрации).
  После копирования WinMD рядом с exe все типизированные IID активируются успешно.
- `FindPackagesOptions::new()` из биндингов без нативной DLL → `REGDB_E_CLASSNOTREG`;
  прямой `CoCreateInstance` по CLSID работает.
- Инициализация без COM (`none`) → `CO_E_NOTINITIALIZED` (0x800401F0). MTA через
  `CoInitializeEx`, `RoInitialize(MTA)` и `CoInitializeEx(STA)` одинаково успешны для
  типизированной активации при наличии WinMD; используем MTA.

## 4. Реализация в репозитории

- `crates/winget` (`wingui-winget`):
  - `src/com/bindings.rs` — сгенерированные привязки (не редактировать вручную);
  - `src/com/classes.rs` — CLSID/IID и `activate::<T>()` через `CoCreateInstance`;
  - `src/com/session.rs` — `ComSession`: владеет `PackageManager`, кэширует описание
    источников и подключённые композитные каталоги, выполняет все COM-вызовы;
  - `src/com/util.rs` — преобразование ошибок/статусов, nullable-результаты, обход
    `IVectorView<T>` по индексу;
  - `src/client.rs` — публичный `WingetClient`: отдельный OS-поток `winget-com` с MTA,
    команды через `std::sync::mpsc`, результат через oneshot-канал; при `Drop` канал
    закрывается, поток освобождает COM-объекты и вызывает `CoUninitialize`;
  - `src/dto.rs`, `src/error.rs` — публичные DTO (`SourceInfo`, `PackageHit`, `InstalledHit`,
    `UpgradeHit`, `ListResult<T>`, `SourceAgreement`, `SourceOrigin`) и `WingetError`
    (COM HRESULT, статусы `Connect`/`FindPackages`, `InvalidArgument`, `NoUsableSources`,
    `WorkerUnavailable`). Публичный API не зависит от биндингов и `windows-*` типов.
- `apps/winget-poc` — тонкий CLI (`version`, `sources`, `search <q> [--limit N]`,
  `installed [--limit N]`, `upgrades`); парсинг аргументов на `std::env::args`, вывод
  таблицами, консоль переключается в UTF-8 (`SetConsoleOutputCP(65001)`). `build.rs`
  кладёт WinMD рядом с exe.
- `crates/winget/tests/live.rs` — `#[ignore]` live-smoke (запуск:
  `cargo test -p wingui-winget --test live -- --ignored --nocapture`).

Публичный API `WingetClient`:

```rust
WingetClient::new() -> Result<WingetClient, WingetError>
version(&self) -> Result<String, WingetError>
list_sources(&self) -> Result<Vec<SourceInfo>, WingetError>
search(&self, query: &str, limit: u32) -> Result<ListResult<PackageHit>, WingetError>
installed(&self, limit: u32) -> Result<ListResult<InstalledHit>, WingetError>
upgrades(&self) -> Result<ListResult<UpgradeHit>, WingetError>
```

## 5. Подтверждённые COM-вызовы и поведение

### 5.1. Версия и источники

- `IPackageManager7::Version()` → `"1.30.320"`.
- `IPackageManager::GetPackageCatalogs()` → 3 источника:

| name | id | type | origin | trusted | explicit | agreements | argument |
|---|---|---|---|---|---|---|---|
| `msstore` | `StoreEdgeFD` | `Microsoft.Rest` | Predefined (0) | да | нет | 1, принято | `https://storeedgefd.dsx.mp.microsoft.com/v9.0` |
| `winget` | `Microsoft.Winget.Source_8wekyb3d8bbwe` | `Microsoft.PreIndexed.Package` | Predefined (0) | да | нет | 0, `AcceptSourceAgreements=true` | `https://cdn.winget.microsoft.com/cache` |
| `winget-font` | `Microsoft.Winget.Fonts.Source_8wekyb3d8bbwe` | `Microsoft.PreIndexed.Package` | Predefined (0) | да | **да** | 0 | `https://cdn.winget.microsoft.com/fonts` |

- Поля `PackageCatalogInfo`: `Id`, `Name`, `Type`, `Argument`, `Origin`, `TrustLevel`
  (`IPackageCatalogInfo`); `Explicit` (`IPackageCatalogInfo2`); `Priority`
  (`IPackageCatalogInfo3`). `SourceAgreements`/`AcceptSourceAgreements`
  (`IPackageCatalogReference3`): у `msstore` одно соглашение, уже принято; `winget` и
  `winget-font` — 0 соглашений.
- `PackageCatalogReference.Connect()` (синхронный) для всех трёх → `Status = Ok (0)`.
- Политика composite-операций: участвуют источники с `explicit = false` и
  `agreements.is_empty() || agreements_accepted` (сейчас `msstore` + `winget`).
  `winget-font` исключён как explicit. Если ни одного источника не осталось, `search`
  возвращает `WingetError::NoUsableSources`, а `installed`/`upgrades` откатываются на
  локальный каталог без корреляции.

### 5.2. Поиск

- `CreateCompositePackageCatalog` с `Catalogs = [msstore, winget]`,
  `CompositeSearchBehavior::RemotePackagesFromAllCatalogs (2)`.
- `FindPackagesOptions` (CLSID `572DED96-...`): `ResultLimit`, `Selectors` (IVector),
  `Filters`. Селектор: `PackageMatchFilter` с `Field = CatalogDefault (0)`,
  `Option = ContainsCaseInsensitive (3)`, `Value = <query>`.
- `PackageCatalog.FindPackages(&options)` (синхронный) и
  `FindPackagesAsync(&options).join()` — оба работают; в библиотеке используется
  синхронный вызов в выделенном MTA-потоке.
- Результат `FindPackagesResult`: `Status`, `Matches` (`MatchResult → CatalogPackage`),
  `WasLimitExceeded`; `ExtendedErrorCode` через `IFindPackagesResult2` (при `Ok` — 0).
- `CatalogPackage`: `Id`, `Name`, `InstalledVersion` (nullable), `DefaultInstallVersion`
  (nullable), `AvailableVersions` (`PackageVersionId`: `Version`, `Channel`,
  `PackageCatalogId`), `IsUpdateAvailable`.
- Источник пакета определяется через `DefaultInstallVersion.PackageCatalog().Info()`
  (`Id`, `Name`): для выдачи из composite это `winget` / `msstore`.
- `ResultLimit = 0` означает «без ограничения»: поиск `git` по каталогу `winget` напрямую
  вернул **530** совпадений за ~102 мс, `WasLimitExceeded = false`.
- Composite (`msstore` + `winget`), `search "git"`:
  - `limit = 10` → 10 совпадений, `WasLimitExceeded = true`, ~0.78–1.1 с (первый вызов
    после старта — до ~7.7 с, холодный запрос к `msstore`);
  - `limit = 0` → 531 совпадение, ~13.4 с (медленно из-за `msstore`).
- Пагинации нет: при `WasLimitExceeded = true` нужно сужать запрос или увеличивать лимит.

### 5.3. Установленные пакеты и обновления

Ключевой вывод: **локальный каталог `GetLocalPackageCatalog(InstalledPackages)` сам по
себе не определяет обновления.**

- Локальный каталог, `Connect()` → `Ok`; `FindPackages` с `ResultLimit`:
  - всего 289 записей (совпадает с числом строк `winget list`, включая несколько ARP/MSIX
    записей на один пакет), `WasLimitExceeded` работает;
  - `InstalledVersion` заполнен (`Version`, `Publisher`, `Id`, `DisplayName`), но
    `DefaultInstallVersion` = null, `AvailableVersions` пуст, `IsUpdateAvailable` = `false`
    у всех.
- Композитный каталог `CreateCompositePackageCatalog` с `Catalogs = [msstore, winget]` и
  `CompositeSearchBehavior::LocalCatalogs (0)` (в winget-cli это внутренний
  `CompositeSearchBehavior::Installed`): `Connect()` → `Ok`, `FindPackages` без селекторов
  возвращает установленные пакеты, **сопоставленные** с удалёнными:
  - `DefaultInstallVersion` заполнен для сопоставленных пакетов, `IsUpdateAvailable`
    становится `true` для обновляемых, `Id` — winget-id (например `GitHub.cli`), а не
    `ARP\...`;
  - всего **272** уникальных пакета (дубли ARP/MSIX-записей, соответствующие одному
    winget-пакету, схлопываются; `winget list` показывает 289 строк);
  - `IsUpdateAvailable = true` у **33** пакетов;
  - `ResultLimit = 10` → 10 совпадений, `WasLimitExceeded = true` (~70 мс после Connect);
  - селектор `Id + EqualsCaseInsensitive("GitHub.cli")` → 1 совпадение: installed
    `2.102.0`, available/default `2.108.0`, `IsUpdateAvailable = true`.
- `upgrades()` в библиотеке = композитный `LocalCatalogs`, `FindPackages` с
  `ResultLimit = 0`, затем фильтр по `IsUpdateAvailable == true`.
- Сравнение с `winget upgrade` на этой машине: CLI показал 34 обновления, COM
  `IsUpdateAvailable` — 33:
  - **нет в COM-выдаче**: `Microsoft.PowerShell` (installed 7.6.11.0 → 7.7.1.0) и
    `Gluon.SceneBuilder` (24.0.1 → 27.0.0). Для них `DefaultInstallVersion` возвращает
    новую версию, но `IsUpdateAvailable = false`. Причина в реализации winget:
    `CatalogPackage::IsUpdateAvailable` вызывает `GetLatestApplicableVersion`, который
    дополнительно требует, чтобы `ManifestComparator::GetPreferredInstaller` нашёл
    применимый установщик; CLI `winget list --upgrade-available` использует
    `GetLatestAvailableVersionForPins` + `IsUpdate` (просто сравнение версий/каналов).
  - **лишний в COM-выдаче**: `PaperCutSoftware.GhostTrap` (installed `"Unknown"` →
    `1.6.10.08`, `IsUpdateAvailable = true`); CLI по умолчанию скрывает пакеты с
    неопределённой версией (нужен `--include-unknown`), и в его 34 строки он не входит.
  - Остальные 31 совпадают. Для T2.1 это основной риск расхождения с CLI-семантикой
    «upgrade available».

### 5.4. Найденные статусы и enum-значения

В живых вызовах встречались только `Ok (0)` для `ConnectResultStatus` и
`FindPackagesResultStatus`. В биндингах и маппинге ошибок зафиксированы:

| Enum | Значения |
|---|---|
| `ConnectResultStatus` | `Ok=0`, `CatalogError=1`, `SourceAgreementsNotAccepted=2` |
| `FindPackagesResultStatus` | `Ok=0`, `BlockedByPolicy=1`, `CatalogError=2`, `InternalError=3`, `InvalidOptions=4`, `AuthenticationError=5`, `AccessDenied=6` |
| `CompositeSearchBehavior` | `LocalCatalogs=0`, `RemotePackagesFromRemoteCatalogs=1`, `RemotePackagesFromAllCatalogs=2`, `AllCatalogs=3` |
| `PackageMatchField` | `CatalogDefault=0`, `Id=1`, `Name=2`, `Moniker=3`, `Command=4`, `Tag=5`, `PackageFamilyName=6`, `ProductCode=7` |
| `PackageFieldMatchOption` | `Equals=0`, `EqualsCaseInsensitive=1`, `StartsWithCaseInsensitive=2`, `ContainsCaseInsensitive=3` |
| `LocalPackageCatalog` | `InstalledPackages=0`, `InstallingPackages=1` |
| `PackageCatalogOrigin` | `Predefined=0`, `User=1` |
| `PackageCatalogTrustLevel` | `None=0`, `Trusted=1` |

Не-`Ok` статусы `Connect`/`FindPackages` возвращаются как `WingetError::CatalogConnect` /
`WingetError::FindPackages` с именем статуса и `ExtendedErrorCode` (если есть). В
экспериментах `CompositeSearchBehavior` 0, 2 и 3 с селектором по `Id` дали одинаковый
результат по `GitHub.cli` (installed + update); для `search` используется 2
(`RemotePackagesFromAllCatalogs`), для `installed`/`upgrades` — 0 (`LocalCatalogs`).

### 5.5. Особенности и грабли

- **`IVectorView<T>` нельзя обходить через `for`/`IntoIterator`**: `IntoIterator` вызывает
  `IIterable<T>::First`, `QueryInterface` за параметризованный `IIterable<T>` возвращает
  `E_NOINTERFACE` (0x80004002), и `windows-collections` паникует на `.unwrap()`. Обход
  сделан через `Size()` + `GetAt(i)` — работает для каталогов, `Matches` и соглашений.
- **Nullable WinRT-свойства** (`InstalledVersion`, `DefaultInstallVersion`) при отсутствии
  значения возвращаются как `Err` с `HRESULT 0` (`S_OK`), а не `Ok(null)`; обрабатываются
  как `None`.
- `FindPackages` с селекторами `Id` на композитном каталоге без совпадений возвращает
  `Status = Ok`, пустой `Matches`, `WasLimitExceeded = false`.
- `Publisher` есть только в `IPackageVersionInfo3`; при отсутствии интерфейса поле
  становится `None`.
- `winget` автоматически обновляет индекс источника при работе сервера (см. §1).

## 6. Время ответов

Замеры `target\debug\winget-poc.exe` (3 запуска подряд, мс, включает старт процесса):

| Команда | Время, мс | Примечание |
|---|---|---|
| `version` | 71, 43, 42 | `CoCreateInstance(PackageManager)` ~23 мс + `Version` |
| `sources` | 67, 64, 63 | `GetPackageCatalogs` + соглашения |
| `search git --limit 10` | 7738, 788, 776 | первый вызов — холодный запрос к `msstore`; далее ~0.8 с |
| `installed --limit 10` | 309, 299, 300 | композитный `LocalCatalogs`, Connect + 10 совпадений |
| `upgrades` | 3464, 3174, 3146 | все 272 установленных, 33 обновления, `msstore` + `winget` |

Внутренние замеры (`ComSession`, мс): активация `PackageManager` ~23; `Connect`
композита ~83–95; `search` composite limit 10 ~1.1 с (после прогрева); `search` по одному
`winget` (limit 0, 530 совпадений) ~102; `installed` composite limit 10 ~70; полный
`installed` composite (272) ~3.34 с с `msstore` / ~2.67 с только `winget`; `upgrades` —
столько же плюс фильтрация; первый `FindPackagesAsync().join()` ~92 мс.

`cargo run -q -p winget-poc -- ...` добавляет ~0.1–0.5 с на проверку Cargo (и перед
сборкой печатает предсуществующие предупреждения workspace о неиспользуемых зависимостях).

## 7. Ограничения и что не получилось

- **Точное совпадение `upgrades()` с `winget upgrade` не достигнуто** (33 против 34):
  см. §5.3. Это различие семантики `IsUpdateAvailable` и CLI-фильтра, а не ошибка
  активации; для T2.1 нужно решить, принимать ли семантику COM или считать доступность
  обновления самостоятельно по `AvailableVersions` + `DefaultInstallVersion`.
- **Дубли установленных записей**: композитный `LocalCatalogs` возвращает 272 уникальных
  пакета вместо 289 строк `winget list` (схлопываются несколько ARP/MSIX-записей одного
  пакета). Если T2.1 нужна построчная совместимость с `winget list`, потребуется отдельный
  проход по локальному каталогу (289) и сопоставление с композитной выдачей.
- **`msstore`**: на этой машине соглашение уже принято (`AcceptSourceAgreements = true`),
  поэтому `Connect` и поиск работают. Если соглашение не принято, библиотека исключает
  источник из composite (принятие соглашений — задача онбординга T2.2, не PoC). Запросы к
  `msstore` медленные и зависят от сети (до ~7.7 с на первый поиск, ~13 с на выдачу без
  лимита); `installed`/`upgrades` с `msstore` занимают ~3.2–3.5 с против ~2.7 с только с
  `winget`.
- **Отмена/таймауты** для чтения не реализованы: синхронные `Connect`/`FindPackages`
  блокируют поток-актор до ответа сервера. Для T0.3 (мутации, прогресс, `Cancel`) нужно
  использовать `IAsyncOperationWithProgress` + колбэк завершения/`Cancel`, как описано в
  §5.2 архитектуры; `FindPackagesAsync().join()` уже проверен и работает.
- **Официальная поддержка версий**: проверено только на App Installer 1.30.320 ×64 с
  WinMD 1.29.380. Минимальная поддерживаемая версия winget для провайдера не определялась.

## 8. Выводы для T2.1 (что переиспользовать и риски)

Что переиспользовать:

1. `crates/winget` целиком как COM-адаптер: `WingetClient` (MTA-поток + канал) и
   `ComSession` уже дают потокобезопасный последовательный доступ к `PackageManager`,
   подключённым каталогам и DTO. T2.1 оборачивает `WingetClient` в `PackageProvider`
   (`core`), маппит `WingetError` в `ProviderError`, а DTO — в доменные типы.
2. Закреплённый WinMD и скрипт генерации; при обновлении WinMD — перегенерировать
   биндинги и проверять `scripts/gen-winget-bindings.ps1` (хеши закреплены).
3. Схему активации: `CoInitializeEx(MTA)` + прямой `CoCreateInstance(CLSID, CLSCTX_LOCAL_SERVER,
   IID)`; не использовать `PackageManager::new()`/`RoGetActivationFactory`.
4. Композитные каталоги: `RemotePackagesFromAllCatalogs` для `search`, `LocalCatalogs` для
   `installed`/`upgrades`; кэшировать подключённые каталоги в акторе (уже сделано).

Риски и что учесть:

- **Обязательный WinMD рядом с exe** в финальном установщике (Tauri-приложение и
  `wingui-helper`, если он будет ходить в COM). Health check (§5.4 архитектуры) должен
  проверять наличие `Microsoft.Management.Deployment.winmd` рядом с exe и давать понятную
  ошибку: `0x80073D54` без WinMD — «нет proxy/winmd», `REGDB_E_CLASSNOTREG` — нет App
  Installer. Иначе COM-путь будет «Unavailable» с неочевидной причиной.
- **Версия WinMD vs версия winget**: сейчас 1.29.380 WinMD работает с 1.30.320. При
  обновлении winget контракт интерфейсов может расширяться; новые методы скрывать за
  проверкой версии (`IPackageManager7::Version`) и `cast` к версионным интерфейсам.
- **`upgrades()` и `installed()` семантика**: расхождение с CLI (33 vs 34) и схлопывание
  дублей (272 vs 289) — задокументировать в контракте провайдера или реализовать
  собственную оценку обновлений/сопоставление; не выдавать за полный аналог `winget list`.
- **Производительность и сеть**: `msstore` в composite заметно замедляет `search` и
  `upgrades`; для UI имеет смысл ленивый/параллельный прогрев, кэш и таймауты. Первый
  холодный поиск может занимать секунды.
- **Версии зависимостей**: в корневом `Cargo.toml` workspace до сих пор объявлены
  неиспользуемые `windows = "0.61"` / `windows-core = "0.61"`; `wingui-winget` использует
  `windows-core` и соседние крейты `0.101` (их требует `windows-bindgen 0.104`). При
  добавлении Windows-зависимостей в другие крейты версии нужно унифицировать.
- **Отсутствие таймаутов/отмены чтения** и синхронный характер вызовов: для T2.1
  обернуть вызовы в `spawn_blocking`/асинхронный фасад, для T0.3 — перейти на
  `FindPackagesAsync`/`InstallPackageAsync` с `Cancel` и прогрессом.

## 9. Проверочные команды

```powershell
pwsh scripts/gen-winget-bindings.ps1
cargo fmt --all -- --check
cargo clippy -p wingui-winget -p winget-poc --all-targets -- -D warnings
cargo test -p wingui-winget
cargo test -p wingui-winget --test live -- --ignored --nocapture
cargo run -p winget-poc -- version
cargo run -p winget-poc -- sources
cargo run -p winget-poc -- search git --limit 10
cargo run -p winget-poc -- installed --limit 10
cargo run -p winget-poc -- upgrades
```
