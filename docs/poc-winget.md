# PoC T0.2–T0.3: winget через COM API (чтение, мутации, прогресс, отмена)

Дата проверки: 2026-12-31 (UTC). Статус: T0.2 (read-only доступ) и T0.3 (мутации, прогресс,
отмена, конкурентность) выполнены. Разделы 1–9 описывают T0.2; результаты T0.3 — в
разделе 10.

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
  - `src/com/classes.rs` — CLSID/IID и `activate::<T>()` через `CoCreateInstance`
    (в T0.3 добавлены CLSID `InstallOptions` и `UninstallOptions`);
  - `src/com/session.rs` — `ComSession`: владеет `PackageManager`, кэширует описание
    источников и подключённые композитные каталоги, выполняет все COM-вызовы;
  - `src/com/mutate.rs` — (T0.3) `install`/`uninstall`/`upgrade`: резолв пакета/версии,
    заполнение `InstallOptions`/`UninstallOptions`, WinRT async с прогрессом и отменой,
    маппинг `InstallResult`/`UninstallResult` в публичный `MutationOutcome`;
  - `src/com/util.rs` — преобразование ошибок/статусов, nullable-результаты, обход
    `IVectorView<T>` по индексу;
  - `src/client.rs` — публичный `WingetClient`: read-only OS-поток `winget-com-read` с MTA
    и ленивый поток мутаций `winget-com-mutate` со своей `ComSession`; команды через
    `std::sync::mpsc`, результат через oneshot-канал; при `Drop` каналы закрываются,
    потоки освобождают COM-объекты и вызывают `CoUninitialize`;
  - `src/mutation.rs` — (T0.3) публичные DTO мутаций (`MutationOptions`,
    `UninstallOptions`, `MutationScope`, `MutationMode`, `MutationProgress`,
    `MutationPhase`, `MutationStatus`, `MutationOutcome`), `CancelToken`,
    `MutationContext` и чистые функции маппинга статусов;
  - `src/dto.rs`, `src/error.rs` — публичные DTO чтения (`SourceInfo`, `PackageHit`,
    `InstalledHit`, `UpgradeHit`, `ListResult<T>`, `SourceAgreement`, `SourceOrigin`) и
    `WingetError` (COM HRESULT, статусы `Connect`/`FindPackages`, `InvalidArgument`,
    `NoUsableSources`, `SourceNotFound`, `PackageNotFound`, `PackageNotInstalled`,
    `VersionNotFound`, `LogPath`, `WorkerUnavailable`). Публичный API не зависит от
    биндингов и `windows-*` типов.
- `apps/winget-poc` — тонкий CLI (`version`, `sources`, `search <q> [--limit N]`,
  `installed [--limit N]`, `upgrades`, а с T0.3 — `install`, `uninstall`, `upgrade` с
  прогрессом, `--cancel-after-ms`, `--log`, `--probe-reads`); парсинг аргументов на
  `std::env::args`, вывод таблицами, консоль переключается в UTF-8
  (`SetConsoleOutputCP(65001)`). `build.rs` кладёт WinMD рядом с exe.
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
// T0.3:
install(&self, id: &str, source: Option<&str>, options: &MutationOptions, context: &MutationContext) -> Result<MutationOutcome, WingetError>
uninstall(&self, id: &str, source: Option<&str>, options: &UninstallOptions, context: &MutationContext) -> Result<MutationOutcome, WingetError>
upgrade(&self, id: &str, source: Option<&str>, options: &MutationOptions, context: &MutationContext) -> Result<MutationOutcome, WingetError>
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
  `win-package-hub-helper`, если он будет ходить в COM). Health check (§5.4 архитектуры) должен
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
- **Отсутствие таймаутов/отмены чтения** и синхронный характер вызовов: мутации уже
  идут через `InstallPackageAsync`/`UninstallPackageAsync`/`UpgradePackageAsync` с
  прогрессом и `Cancel` (T0.3, §10), а чтения по-прежнему синхронные (`FindPackages`) и
  выполняются на отдельном read-воркере. Для T2.1 обернуть вызовы в
  `spawn_blocking`/асинхронный фасад и при необходимости добавить таймауты чтения.

## 9. Проверочные команды

```powershell
pwsh scripts/gen-winget-bindings.ps1
cargo fmt -p wingui-winget -p winget-poc -- --check
cargo clippy -p wingui-winget -p winget-poc --all-targets -- -D warnings
cargo test -p wingui-winget
cargo test -p wingui-winget --test live -- --ignored --nocapture
cargo run -p winget-poc -- version
cargo run -p winget-poc -- sources
cargo run -p winget-poc -- search git --limit 10
cargo run -p winget-poc -- installed --limit 10
cargo run -p winget-poc -- upgrades
# T0.3 (мутации — только для заранее выбранного безопасного тестового пакета!):
cargo run -p winget-poc -- install <id> --source winget --scope user --silent --accept-agreements
cargo run -p winget-poc -- install <id> --source winget --scope user --silent --accept-agreements --cancel-after-ms 1000
cargo run -p winget-poc -- install <id> --source winget --scope user --silent --accept-agreements --probe-reads 2
cargo run -p winget-poc -- uninstall <id> --source winget --scope user --silent
cargo run -p winget-poc -- upgrade <id> --source winget --scope user --silent --accept-agreements
```

## 10. T0.3: мутации, прогресс, отмена, конкурентность

Дата проверки: 2026-12-31 (UTC). Окружение то же, что в §1 (Windows 10 25H2 x64,
winget 1.30.320, WinMD 1.29.380, medium IL, без UAC). Тестовый пакет —
`BurntSushi.ripgrep.MSVC` (portable zip, 1 782 487 байт, версия 16.0.0): перед тестами
проверено, что он не установлен (`winget list --id BurntSushi.ripgrep.MSVC --exact` —
«не найдены», `winget-poc installed --limit 0` — нет совпадений). Другие пакеты не
устанавливались и не изменялись; machine-scope не использовался.

### 10.1. Что реализовано

**Публичный API `crates/winget`** (`src/mutation.rs`, реэкспорт из `lib.rs`):

- `MutationOptions { version: Option<String>, scope: MutationScope, mode: MutationMode,
  install_location: Option<String>, accept_package_agreements: bool,
  skip_dependencies: bool, log_path: Option<PathBuf>, correlation_data: Option<String> }`
  для `install`/`upgrade`; `UninstallOptions { scope, mode, log_path, correlation_data }`
  для `uninstall`.
- `MutationScope::{Any, User, Machine}` → `PackageInstallScope::{Any, User, System}` /
  `PackageUninstallScope::{Any, User, System}`; `MutationMode::{Default, Silent,
  Interactive}` → `PackageInstallMode`/`PackageUninstallMode`.
- `MutationContext { cancel: CancelToken, progress: Arc<dyn Fn(MutationProgress) + Send +
  Sync> }` — совместим с будущим `OpCtx` (cancel + progress sink), без зависимости от
  `wingui-core`. `CancelToken::cancel()` можно вызывать из любого потока.
- `MutationProgress { phase: MutationPhase, raw_state: i32, bytes_downloaded,
  bytes_required, download_fraction, install_fraction }`; `MutationPhase` покрывает
  `Queued/Downloading/Installing/PostInstall/Finished/Uninstalling/PostUninstall/Unknown`.
- `MutationOutcome { status: MutationStatus, installed_version, reboot_required,
  extended_error_code, installer_error_code, message, log_path, correlation_data }`.
- `MutationStatus`: `Success`, `BlockedByPolicy`, `CatalogError`, `InternalError`,
  `InvalidOptions`, `DownloadError`, `InstallError`, `UninstallError`, `ManifestError`,
  `NoApplicableInstallers`, `NoApplicableUpgrade`, `PackageAgreementsNotAccepted`,
  `Cancelled`, `Unknown(i32)`. Маппинг — чистые функции
  `MutationStatus::from_install_status(i32)` / `from_uninstall_status(i32)`; unit-тесты
  покрывают все значения, плюс тест сверяет числа со сгенерированными
  `InstallResultStatus`/`UninstallResultStatus`. Не-`Success` статусы winget возвращаются
  как `Ok(MutationOutcome)`; `Err(WingetError)` — только транспорт/COM/валидация/поиск
  пакета (`SourceNotFound`, `PackageNotFound`, `PackageNotInstalled`,
  `VersionNotFound`, `LogPath`, `InvalidArgument`).
- `WingetClient::{install, uninstall, upgrade}(id, source, options, context)`.

**COM-слой** (`src/com/mutate.rs`, `src/com/session.rs`, `src/com/classes.rs`):

- `InstallOptions`/`UninstallOptions` создаются через `CoCreateInstance(CLSID,
  CLSCTX_LOCAL_SERVER)` с prod-CLSID из winget-cli `Factory.cpp`:
  `InstallOptions = 1095F097-EB96-453B-B4E6-1613637F3B14`,
  `UninstallOptions = E1D9A11E-9F85-4D87-9C17-2B93143ADB8D` (аналогично §3.1).
- Резолв пакета: `install` — точное совпадение `CatalogPackage.Id` в каталоге явного
  источника (id/name без учёта регистра; `SourceNotFound` если источника нет) или в
  composite удалённых источников; `--version` — поиск `PackageVersionId` в
  `CatalogPackage.AvailableVersions` (точное совпадение `Version()`) и
  `InstallOptions.SetPackageVersionId`. `uninstall`/`upgrade` — установленный пакет из
  composite `LocalCatalogs` (или из composite `LocalCatalogs` только с указанным
  источником), с проверкой наличия `InstalledVersion`; для `upgrade --version` версия
  берётся из `AvailableVersions` установленного пакета, fallback — из удалённого пакета.
- Заполняются: `PackageVersionId`, `PreferredInstallLocation`, `PackageInstallScope`,
  `PackageInstallMode`, `LogOutputPath`, `CorrelationData`; `AcceptPackageAgreements`
  (`IInstallOptions5`) и `SkipDependencies` (`IInstallOptions6`) — только когда
  соответствующий флаг `true` (совместимость со старыми winget); у uninstall —
  `PackageUninstallMode`, `LogOutputPath`, `CorrelationData` и `PackageUninstallScope`
  (`IUninstallOptions2`) при scope != Any.
- `LogOutputPath`: по умолчанию `%TEMP%\win-package-hub-poc-logs\<id>-<unix_ms>-<seq>.log`
  (каталог создаётся, путь абсолютный; `--log PATH` задаёт свой путь).
- `CorrelationData`: по умолчанию `{"job_id":"poc-<uuid v7>"}`; переданный JSON
  проверяется `serde_json` (должен быть JSON-объект).
- Прогресс: `IAsyncOperationWithProgress::SetProgress(AsyncOperationProgressHandler)`;
  колбэк вызывается из COM/RPC-потока, паника внутри пользовательского колбэка
  перехватывается (`catch_unwind`), чтобы не разворачиваться через COM-границу.
- Завершение: `SetCompleted(AsyncOperationWithProgressCompletedHandler)` → mpsc-канал;
  рабочий поток мутаций ждёт события с `recv_timeout(20 мс)`, проверяя `CancelToken`.
- Отмена: при установленном `CancelToken` вызывается `IAsyncInfo::Cancel()` у
  `IAsyncOperationWithProgress`; результат классифицируется как `Cancelled`, если
  `IAsyncInfo.Status == Canceled` либо `GetResults()` вернул `E_ABORT`/
  `HRESULT_FROM_WIN32(ERROR_CANCELLED)` после запроса отмены. Если токен сброшен до
  старта операции, возвращается `Cancelled` без запуска COM-операции.
- Ошибки после старта операции (например, сбой `SetProgress`/`SetCompleted`) вызывают
  `Cancel()`, чтобы не оставить установку без управления.
- `installed_version` после успешного install/upgrade — best-effort чтение из
  локального composite-каталога (с одним переподключением при неудаче).

**Конкурентность** (`src/client.rs`): `WingetClient` теперь владеет двумя воркерами:

- `winget-com-read` — постоянный read-only MTA-поток со своей `ComSession`; на него идут
  `version/list_sources/search/installed/upgrades`;
- `winget-com-mutate` — создаётся лениво при первой мутации, имеет собственную
  `ComSession` (`PackageManager`, кэши каталогов); мутации выполняются на нём
  последовательно (очередь), поэтому чтения не стоят в очереди за мутацией.

**CLI `apps/winget-poc`** (`src/mutation_cli.rs`): `install`, `uninstall`, `upgrade` с
флагами из задания, `--cancel-after-ms N` (таймер дергает `token.cancel()`), `--log PATH`
и `--probe-reads N` (фоновый поток во время мутации делает `search`/`installed` тем же
клиентом и отдельным `WingetClient`). Прогресс печатается при смене фазы, смене шага 5%
или раз в 400 мс; в итоге выводятся статус, коды, reboot, версия, correlation data, путь
лога (создан ли файл/размер), время, число событий по фазам. Коды выхода: 0 — Success,
3 — Cancelled, 1 — иной статус/ошибка, 2 — ошибка аргументов.

### 10.2. Сценарий A: install → uninstall

Команда установки:

```powershell
.\target\debug\winget-poc.exe install BurntSushi.ripgrep.MSVC --source winget --scope user --silent --accept-agreements
```

Первый прогон (Success, 4242 мс, 7 событий прогресса):

| # | t, с | Фаза | Загрузка | Установка |
|---|---|---|---|---|
| 1 | 0.49 | Downloading | 0.0% (0/0 байт) | 0.0% |
| 2 | 2.33 | Downloading | 41.2% (733 911 / 1 782 487) | 0.0% |
| 3 | 2.54 | Downloading | 100.0% (1 782 487 / 1 782 487) | 0.0% |
| 4 | 2.60 | Installing | 100% | 0.0% |
| 5 | 2.61 | Installing | 100% | 100.0% |
| 6 | 3.09 | Installing | 100% | 100.0% |
| 7 | 3.15 | PostInstall | 100% | 100.0% |

Итог: `Success`, `installed_version = 16.0.0`, `reboot_required = false`,
`installer_error_code = 0`, `extended_error_code = None`, correlation data вернулся от
winget: `{"job_id":"poc-01a2cc54-acf1-740a-90a6-6d58e4914468"}`. События `Queued` и
`Finished` сервер не присылал (маппинг для них есть в `MutationPhase`). Повторные прогоны
— 2760–2813 мс; события Installing/PostInstall могут приходить чаще и подавляться в
выводе CLI (в сводке считаются все).

Проверка после установки:

- `winget list --id BurntSushi.ripgrep.MSVC --exact` → `RipGrep MSVC  BurntSushi.ripgrep.MSVC  16.0.0  winget`;
- `winget-poc installed --limit 0` → строка `RipGrep MSVC … BurntSushi.ripgrep.MSVC 16.0.0 … winget`.

Установка с явной версией (`--version 16.0.0`) — `Success`, 2760 мс, 7 событий
(`Downloading=3`, `Installing=3`, `PostInstall=1`), `installed_version = 16.0.0`:
подтверждает работу `PackageVersionId` из `AvailableVersions` (`winget show --versions`
показывает 16.0.0, 15.2.0, 15.1.0, …).

Деинсталляция:

```powershell
.\target\debug\winget-poc.exe uninstall BurntSushi.ripgrep.MSVC --source winget --scope user --silent
```

`Success`, 286 мс (повтор 295 мс), 3 события: `Uninstalling=2` (0.0% → 100.0%,
`install_fraction` несёт `UninstallationProgress`), `PostUninstall=1`, correlation data
вернулся. Вариант без `--source` (composite `LocalCatalogs` с `msstore` + `winget`) —
`Success`, 387 мс. После каждого удаления `winget list --id … --exact` → «Не найдены
установленные пакеты…», `winget-poc installed --limit 0` — совпадений нет.

Безопасная проверка `upgrade` на только что установленном последнем 16.0.0:
`upgrade BurntSushi.ripgrep.MSVC --source winget --scope user --silent
--accept-agreements` → `Ok(MutationOutcome)` со статусом `NoApplicableUpgrade`
(`extended_error_code = 0x8A15004F`, `installer_error_code = 0`), 516 мс, событий
прогресса нет, пакет не изменён. Это подтверждает и путь `UpgradePackageAsync`, и
маппинг `NoApplicableUpgrade`.

Проверенные ошибки валидации/резолва (до запуска установки): несуществующий источник →
`SourceNotFound`; несуществующий id → `PackageNotFound`; несуществующая версия →
`VersionNotFound`; `uninstall` неустановленного пакета → `PackageNotInstalled`
(все — `Err(WingetError)`, код выхода 1).

**`LogOutputPath`**: опция принимается COM-сервером без ошибки, путь передаётся
абсолютным (`%TEMP%\win-package-hub-poc-logs\BurntSushi.ripgrep.MSVC-<unix_ms>-<seq>.log`), но для
portable zip-пакета winget **не создаёт файл лога**: каталог `%TEMP%\win-package-hub-poc-logs`
существует (создан клиентом) и остался пустым после install и uninstall. Для portable
пакетов установщик не запускается, поэтому лог winget не пишет; фактическое содержимое
лога нужно проверить на installer-based пакете в VM (T3.1). `LogOutputPath` также не
входит в `InstallResult`, поэтому в `MutationOutcome.log_path` возвращается
запрошенный/подготовленный путь, а не подтверждение создания файла.

### 10.3. Сценарий B: отмена

1. Отмена на фазе загрузки, `--cancel-after-ms 1000`:

```powershell
.\target\debug\winget-poc.exe install BurntSushi.ripgrep.MSVC --source winget --scope user --silent --accept-agreements --cancel-after-ms 1000
```

- прогресс: 1 событие — `Downloading 0.0%` на t=0.21 с;
- отмена запрошена на t=1.00 с, итог `Cancelled` на t=1.017 с (1017 мс), код выхода 3;
- события прогресса: 1 (`Downloading=1`), установленная версия отсутствует;
- после отмены: `winget list --id … --exact` → пакет не найден, `winget-poc installed`
  — совпадений нет. Установщик не запускался (фаза Installing не наступала).

2. Отмена в середине загрузки, `--cancel-after-ms 1500`: прогресс `Downloading 0.0%`
   (0.19 с) → `Downloading 41.2%` (733 911 / 1 782 487, 1.46 с) → отмена на 1.50 с →
   `Cancelled` на 1.510 с, 2 события, пакет отсутствует.

3. Отмена до старта операции, `--cancel-after-ms 0`: `Cancelled`, 5 мс, 0 событий
   прогресса, COM-операция не запускалась, пакет отсутствует.

Во всех случаях WinRT-операция завершилась в состоянии `Canceled` (классифицировано по
`IAsyncInfo.Status`), задержка между `Cancel()` и завершением — 10–17 мс. Отмена в фазе
`Installing` намеренно не тестировалась (риск частично установленного portable-пакета);
поведение установщика после `Cancel()` в installer-фазе зависит от типа установщика и
должно проверяться в VM в T3.1.

### 10.4. Сценарий C: конкурентность чтения во время мутации

```powershell
.\target\debug\winget-poc.exe install BurntSushi.ripgrep.MSVC --source winget --scope user --silent --accept-agreements --probe-reads 2
```

Во время установки (прогресс `Downloading` с 0.18 с, `Installing` с 1.77 с, итог
`Success` в 2.81 с) фоновый поток (`--probe-reads 2`) выполнил:

| t начала, с | Клиент / вызов | Результат | Время |
|---|---|---|---|
| 0.00 | тот же `WingetClient`, `search("git", 3)` | 3 результата | 517 мс |
| 0.68 | тот же `WingetClient`, `installed(3)` | 3 записи | 156 мс |
| 1.65 | отдельный `WingetClient`, `search("git", 2)` | 2 результата | 975 мс |
| 1.65 | тот же `WingetClient`, `search("git", 3)` | 3 результата | 394 мс |
| 2.11 | тот же `WingetClient`, `installed(3)` | 3 записи | 66 мс |
| 2.47 | отдельный `WingetClient`, `search("git", 2)` | 2 результата | 356 мс |

Вывод: `FindPackages` (синхронный и `FindPackagesAsync`) из другого потока/другой
`ComSession`/другого `WingetClient` **выполняется во время незавершённого
`InstallPackageAsync`** — и на том же экземпляре `WingetClient` (read-воркер), и на
отдельном клиенте. Блокировок и ошибок COM не наблюдалось; замер единичный (2 раунда на
машине, сеть нестабильна — 356–975 мс на search из-за `msstore`/сети), но факт
параллельного ответа во время фаз `Downloading`/`Installing` зафиксирован. После
установки пакет проверен и удалён (`uninstall` → `Success`), см. §10.5.

Архитектурный вывод: держать чтение и мутации на **разных воркерах с разными
`ComSession`** (как сделано в `WingetClient`), не отправлять чтения в очередь
мутационного воркера. Мутации при этом сериализуются на mutation-воркере (эквивалент
семафора 1). Для T2.1/T3.1 отдельный read-only COM-воркер нужен (или пул), а не одна
общая очередь команд.

### 10.5. Очистка и итоговое состояние машины

После всех сценариев (включая отмены и конкурентный прогон):

- `winget list --id BurntSushi.ripgrep.MSVC --exact` → «Не найдены установленные
  пакеты, соответствующие введенным условиям»;
- `winget-poc installed --limit 0 | Select-String 'BurntSushi|ripgrep'` → 0 совпадений;
- в `%LOCALAPPDATA%\Microsoft\WinGet\Packages` и `…\WinGet\Links` записей
  `ripgrep`/`rg` не осталось; процессов `winget` не осталось;
- пустой каталог `%TEMP%\win-package-hub-poc-logs`, созданный клиентом, удалён;
- пакеты `sharkdp.fd`, `jqlang.jq`, `sharkdp.bat`, `mikefarah.yq` не устанавливались
  (проверено `winget list --id … --exact` — не найдены); существующие пакеты
  пользователя не обновлялись и не удалялись; machine-scope не использовался.

### 10.6. Выводы для T2.1 / T3.1

- **Переиспользовать** `MutationOptions`/`UninstallOptions`/`MutationContext`/
  `CancelToken`/`MutationOutcome` как основу запросов провайдера и `OpCtx`; прогресс
  колбэка приходит из COM/RPC-потока, поэтому в runtime его нужно быстро перекладывать
  в канал/события и коалесцировать (UI не должен получать спам).
- **Отмена** работает штатно через `IAsyncInfo::Cancel()` на `IAsyncOperationWithProgress`;
  опрос `CancelToken` раз в 20 мс в воркере достаточен (задержка отмены 10–17 мс).
  Отменённая операция — это `Ok(MutationOutcome)` со статусом `Cancelled`, а не
  `Err`; UI должен показывать «отменено», а не ошибку. Отмена в installer-фазе требует
  отдельной проверки в VM (T3.1).
- **Отдельный read-воркер обязателен**: одна очередь команд заблокировала бы поиск на
  время установки. Две `ComSession` в одном процессе (и разные `WingetClient`) работают
  с out-of-proc сервером одновременно.
- **Коды winget `0x8A15xxxx`** не форматируются `FormatMessage` (текст пустой) —
  `message` содержит имя статуса и hex-код; для UI нужен собственный словарь
  объяснений/рекомендаций по `MutationStatus` + кодам.
- **`LogOutputPath`** для portable-пакетов файл не создаёт (проверено); для
  installer-based пакетов и фактического содержимого лога нужна проверка в VM. В
  `MutationOutcome.log_path` возвращается запрошенный путь; наличие файла проверяет
  вызывающая сторона.
- **Ограничения**: `installed_version` после install/upgrade — best-effort чтение
  локального composite-каталога (может вернуть `None`); `upgrade --version` и
  `--location`/`--skip-dependencies` не проверялись на реальном обновлении (только
  `NoApplicableUpgrade` на последней версии и установка с `--version`); machine-scope
  не проверялся (нужен elevated helper); чтения по-прежнему синхронные и без таймаута —
  для T2.1 стоит обернуть их в `spawn_blocking`/добавить таймауты; новый статус/код от
  будущих версий winget попадёт в `MutationStatus::Unknown(i32)`/`MutationPhase::Unknown`.
- **Найдено попутно**: `IInstallOptions5`/`IInstallOptions6` и `IUninstallOptions2`
  доступны в 1.30.320, но касты выполняются только при необходимости (true/не Any),
  чтобы не ломать установку на более старых сборках winget.
