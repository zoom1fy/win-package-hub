# Дизайн-код SIGNAL — win-package-hub

> **«Тихие поверхности — громкий сигнал».**
> 90% интерфейса — нейтральные тёплые «бумажные» поверхности (light) или глубокий графитовый
> «чернильный» фон (dark). 10% — один кислотный акцент **volt lime** (`#C8F05A`) и предельно
> ясная типографика. Настроение: редакционный минимализм + точный инструмент инженера.
> Никаких фиолетовых градиентов, стекломорфизма ради красоты, тяжёлых теней и разноцветных
> «конфетти».

Две темы — две стороны одного характера:

- **Paper & Signal (light)** — тёплая бумага, чернила как основной акцент, лайм лишь как
  маленький маркер/хайлайт. Основные кнопки — чернильные, светлый текст на них.
- **Ink & Signal (dark)** — глубокий графит, тёплый белый текст, лайм как рабочий акцент:
  primary-кнопки, фокус, прогресс, активный пункт навигации.

Тема применяется через `<html data-theme="light|dark">` (`lib/theme.ts`); все цвета живут в
`apps/desktop/src/styles/tokens.css`.

---

## 1. Принципы

1. **Поверхность молчит, сигнал говорит.** Карточки, панели и строки — нейтральные, без
   градиентов и «стекла». Лайм появляется только там, где он означает действие, выбор или
   состояние (primary-кнопка, фокус, прогресс, активный пункт, маркер заголовка).
2. **Редакционная иерархия.** Крупный плотный заголовок страницы, спокойный подзаголовок,
   mono-микролейблы для секций и таблиц, технические данные — monospace. Никаких трёх
   одинаковых по весу заголовков на одном экране.
3. **Тонкие линии вместо коробок.** Списки и таблицы — это одна card-панель и строки,
   разделённые hairline `--border`. Не «каша из одинаковых коробок»: строки прозрачные,
   hover — мягкая подложка, выбранная строка — `--accent-soft` + 2px полоса слева.
4. **Один акцент на состояние.** В светлой теме акцент — чернила, лайм — только маркер
   (полоска активного пункта, точка фирменного знака, `::selection`, лог-фокус). В тёмной
   теме лайм — полноценный акцент, но его доля по-прежнему ограничена.
5. **Цвет — из токенов.** Компоненты не хардкодят HEX вне `tokens.css`; прозрачные
   производные (overlay, glow, focus-soft, dock, toast) — тоже токены.
6. **Движение короткое и собранное.** 140–220 ms, `cubic-bezier(.2,.8,.2,1)`, только
   hover/active/focus/появление. `prefers-reduced-motion` уважается.
7. **Доступность — часть стиля.** Контраст мелкого текста ≥ 4.5:1, явный `:focus-visible`
   с offset, нативные `button/select/input` с сохранённой семантикой и клавиатурой.

---

## 2. Палитра

### 2.1. Light — «Paper»

| Токен | HEX / значение | Назначение |
|---|---|---|
| `--bg-app` | `#F2EEE5` | Фон окна (тёплая бумага) |
| `--bg-sidebar` | `#EAE5DA` | Фон сайдбара |
| `--bg-surface` | `#FCFAF5` | Карточки, панели, модальные окна-поверхности |
| `--bg-surface-2` | `#F5F1E8` | Вложенные панели, поля, hover-строки, monogram-плитки |
| `--bg-surface-hover` | `#EEE9DE` | Hover пунктов навигации, ghost-кнопок |
| `--bg-elevated` | `#FFFDF8` | Модалки, приподнятые слои |
| `--border` | `#DED7CA` | Hairline-разделители, рамки карточек |
| `--border-strong` | `#C7BFB0` | Рамки полей/кнопок, hover-границы |
| `--text` | `#141517` | Основной текст (чернила) |
| `--text-secondary` | `#4F4D47` | Вторичный текст, подзаголовки |
| `--text-muted` | `#665F55` | Микролейблы, метаданные, placeholder¹ |
| `--text-inverse` | `#FBF9F4` | Текст на тёмном |
| `--accent` | `#141517` | Primary-кнопки, ссылки, маркер заголовка, активная иконка |
| `--accent-hover` | `#2B2C30` | Hover primary |
| `--accent-active` | `#000000` | Active primary |
| `--accent-contrast` | `#F8F5EE` | Текст/иконки на primary |
| `--accent-soft` | `#E7E2D6` | Выбранная строка, мягкие акцентные подложки |
| `--accent-soft-border` | `#D6CFBF` | Hairline выбранной строки / акцентных чипов |
| `--signal` / `--highlight` | `#C8F05A` | Лайм-сигнал: `::selection`, полоска активного пункта, декоративные маркеры |
| `--signal-ink` | `#141517` | Текст на лайме |
| `--focus-ring` | `#141517` | `outline` при `:focus-visible` |
| `--focus-soft` | `rgba(20,21,23,.16)` | Кольцо фокуса полей |
| `--success` / `-bg` / `-border` | `#2D7A3E` / `#E6F2E2` / `#BFD9B8` | Успех, «Установлено» |
| `--info` / `-bg` / `-border` | `#2B5FBF` / `#E6EDF8` / `#C2D2EC` | Информация, msstore, баннеры |
| `--warning` / `-bg` / `-border` | `#8F5E00` / `#F8EED6` / `#E6D2A4` | Предупреждения, обновления, ожидание UAC |
| `--danger` / `-bg` / `-border` | `#B3261E` / `#F9E5E1` / `#EBC0BA` | Ошибки, мягкие danger-кнопки |
| `--danger-solid` / hover / `--on-danger` | `#D33A2C` / `#B3261E` / `#FFFFFF` | Подтверждающие danger-кнопки (контраст 4.76:1) |
| `--neutral` / `-bg` / `-border` | `#4F4D47` / `#EAE5DA` / `#D8D1C4` | Нейтральные бейджи, scope, source |
| `--switch-off` / `--switch-knob` / `--switch-knob-checked` | `#CFC8BA` / `#FFFFFF` / `#F8F5EE` | Переключатель |
| `--progress-track` | `#E2DDD2` | Трек прогресса |
| `--skeleton-a` / `--skeleton-b` | `#E9E4DA` / `#F5F1E8` | Shimmer-скелетон |
| `--overlay` | `rgba(20,18,12,.42)` | Подложка модалки (+ blur 8px) |
| `--shadow-sm` / `-md` / `-lg` | см. `tokens.css` | Мягкие тёплые тени; `--card-shadow = --shadow-sm` |
| `--log-bg` / `--log-text` / `--log-border` / `--log-muted` | `#141517` / `#E7E3D8` / `#2A2C30` / `#A7A296` | Лог-панель (всегда тёмная) |
| `--dot` / `--glow` | `rgba(20,21,23,.10)` / `rgba(255,170,110,.20)` | Точечная сетка и тёплое свечение фона |
| `--sidebar-active-bg` / `-text` / `-bar` / `-border` / `-bar-edge` | `#FCFAF5` / `#141517` / `#C8F05A` / `rgba(20,21,23,.10)` / `rgba(20,21,23,.18)` | Активный пункт навигации |
| `--brand-shadow` / `--brand-signal` | `0 1px 2px rgba(20,18,12,.14)` / `#C8F05A` | Фирменная плитка; лайм-точка внутри чернильной плитки |
| `--toast-bg` / `-text` / `-muted` / `-border` / `-hover` | `#141517` / `#F7F4ED` / `#BDB8AC` / `#2C2D31` / `rgba(255,255,255,.10)` | «Чернильный» тост |
| `--dock-bg` | `rgba(255,253,248,.88)` | Стеклянная командная полоса JobDock |

¹ `--text-muted` в брифе был `#6F695E`; затемнён до `#665F55`, потому что на `--bg-sidebar`
этот оттенок давал 4.33:1, а на бумажных подложках — < 4.5:1 для микролейблов. Итог: ≥ 4.7:1
на всех светлых поверхностях, включая сайдбар и `--accent-soft`.

### 2.2. Dark — «Ink»

| Токен | HEX / значение | Назначение |
|---|---|---|
| `--bg-app` | `#0B0C0E` | Фон окна |
| `--bg-sidebar` | `#0E1012` | Фон сайдбара |
| `--bg-surface` | `#131518` | Карточки, панели |
| `--bg-surface-2` | `#191B1F` | Вложенные панели, поля, hover-строки, плитки |
| `--bg-surface-hover` | `#1F2227` | Hover навигации, ghost-кнопок |
| `--bg-elevated` | `#17191D` | Модалки, приподнятые слои |
| `--border` | `#25282E` | Hairline-разделители |
| `--border-strong` | `#383C45` | Рамки, hover-границы |
| `--text` | `#F2F0E9` | Основной тёплый белый текст |
| `--text-secondary` | `#AEABA2` | Вторичный текст |
| `--text-muted` | `#8C8980` | Микролейблы, метаданные (≥ 4.56:1 на всех поверхностях) |
| `--text-inverse` | `#0B0C0E` | Текст на светлом |
| `--accent` | `#C8F05A` | Primary-кнопки, фокус, прогресс, активная иконка, ссылки, маркер |
| `--accent-hover` / `-active` | `#D6FA72` / `#B2DA45` | Hover / active primary |
| `--accent-contrast` | `#0B0C0E` | Текст/иконки на лайме (14.97:1) |
| `--accent-soft` | `#1D2414` | Выбранная строка, мягкие акцентные подложки |
| `--accent-soft-border` | `rgba(200,240,90,.20)` | Hairline выбранной строки |
| `--signal` / `--highlight` | `#C8F05A` | Лайм-сигнал |
| `--signal-ink` | `#0B0C0E` | Текст на лайме |
| `--focus-ring` / `--focus-soft` | `#C8F05A` / `rgba(200,240,90,.20)` | Фокус |
| `--success` / `-bg` / `-border` | `#9BE37A` / `#142116` / `#28432A` | Успех |
| `--info` / `-bg` / `-border` | `#83B8FF` / `#111D2E` / `#223A5C` | Информация |
| `--warning` / `-bg` / `-border` | `#F3BC55` / `#251D0E` / `#4A3A1A` | Предупреждения |
| `--danger` / `-bg` / `-border` | `#FF7C6E` / `#2A1513` / `#56251F` | Ошибки |
| `--danger-solid` / hover / `--on-danger` | `#FF7C6E` / `#FF9388` / `#1A0908` | Danger-кнопки: тёмный текст на коралле (7.69:1) |
| `--neutral` / `-bg` / `-border` | `#AEABA2` / `#1D1F23` / `#30343B` | Нейтральные бейджи |
| `--switch-off` / `--switch-knob` / `--switch-knob-checked` | `#33373E` / `#F2F0E9` / `#0B0C0E` | Переключатель: off — светлый бегунок, on — лайм + тёмный бегунок |
| `--progress-track` | `#24272D` | Трек прогресса |
| `--skeleton-a` / `--skeleton-b` | `#1B1E22` / `#23262C` | Скелетон |
| `--overlay` | `rgba(2,3,5,.66)` | Подложка модалки (+ blur 8px) |
| `--shadow-sm` / `-md` / `-lg` | см. `tokens.css` | Тени; `--card-shadow: none` (карточки держатся на hairline) |
| `--log-bg` / `--log-text` / `--log-border` / `--log-muted` | `#07080A` / `#D8D5CC` / `#1C1F23` / `#908D84` | Лог-панель |
| `--dot` / `--glow` | `rgba(242,240,233,.07)` / `rgba(200,240,90,.10)` | Сетка и лаймовое свечение |
| `--sidebar-active-bg` / `-text` / `-bar` / `-border` / `-bar-edge` | `#171A14` / `#F2F0E9` / `#C8F05A` / `rgba(200,240,90,.16)` / `transparent` | Активный пункт |
| `--brand-shadow` / `--brand-signal` | `0 0 18px rgba(200,240,90,.16)` / `#0B0C0E` | Устаревшие токены (оставлены для совместимости); плитка бренда теперь графитовая и задаётся в `design-code.css`, грани куба — `#C8F05A` / `#F2F0E9` / `#9A978E` |
| `--toast-bg` / `-text` / `-muted` / `-border` / `-hover` | `#1A1D21` / `#F2F0E9` / `#B4B1A8` / `#33373F` / `rgba(255,255,255,.08)` | Тост-карточка |
| `--dock-bg` | `rgba(23,25,29,.88)` | JobDock |

Общие для тем (не переопределяются): `--ease`, `--transition-fast/base`, радиусы,
`--toast-success #9BE37A`, `--toast-warning #F3BC55`, `--toast-danger #FF8A7D`,
`--toast-info #83B8FF` — тосты всегда тёмные, поэтому их тональные цвета рассчитаны на
чернильный фон.

### 2.3. Правила акцента и лайма

- **Light:** `--accent = --text = #141517`. Лайм запрещён как цвет текста на светлом фоне;
  допустим только как заливка/полоска/точка/подсветка выделения (`--sidebar-active-bar`,
  `--brand-signal`, `::selection`, фокус внутри тёмной лог-панели).
- **Dark:** `--accent = --signal = #C8F05A`, `--accent-contrast = #0B0C0E`. Лайм используется
  для primary-кнопок, фокуса, прогресса, активной иконки, полоски активного пункта и
  `::selection`; лаймовый текст допустим на тёмных поверхностях (контраст > 12:1).
- **Danger:** «мягкая» danger-кнопка (`ghost` с `--danger-border` / `--danger-bg`) для
  удаления в таблицах/деталях; `--danger-solid` — только для финального подтверждения в
  модалке. Все три комбинации (light solid, dark solid, soft) проходят 4.5:1.
- **Статусные бейджи** всегда используют пару «текст + мягкая подложка + hairline» из
  одной статусной группы; смешивать `success`-текст с `info`-подложкой нельзя.

---

## 3. Типографика

Семейства только системные (никаких внешних шрифтов/CDN — CSP):

- `--font-display`: `"Segoe UI Variable Display", "Segoe UI Variable", "Segoe UI", system-ui, …`
- `--font-sans`: `"Segoe UI Variable Text", "Segoe UI Variable", "Segoe UI", system-ui, …`
- `--font-mono`: `"Cascadia Mono", "Cascadia Code", Consolas, "SFMono-Regular", Menlo, monospace`

| Роль | Размер | Вес | Трекинг / line-height | Шрифт | Где |
|---|---|---|---|---|---|
| Display / H1 страницы | 31px (≤1080px — 28px) | 640 | `-0.025em` / 1.1 | display | `.page-header__title`, маркер 9×9px `--accent` слева, gap 12px |
| H1 крупных центровых карточек | 22px | 640 | `-0.02em` / 1.2 | display | `.provider-gate__title`, `.crash-screen__title` |
| H2 — имя пакета в деталях | 24px (≤1080px — 22px) | 640 | `-0.022em` / 1.18 | display | `.details-header__name` |
| H2 — заголовки карточек/секций | 17–18px | 630–650 | `-0.015…-0.018em` / 1.25 | display | `.settings-card__title`, `.provider-card-lg__name`, `.modal__title` (18px) |
| H3 — компактные заголовки | 14–15px | 640 | `-0.01em` / 1.35 | display/sans | `.batch-card__title`, `.job-card__title`, `.empty-state__title`, `.source-row__name` |
| Body | 13–13.5px | 400–550 | обычный / 1.45–1.65 | sans | описания, формы, кнопки, строки |
| Subtitle / meta | 13px / 12px | 400 | 1.45–1.55 | sans | `.page-header__subtitle` (с отступом 21px по тексту заголовка), подписи, метаданные |
| Button label | 13px (sm — 12.5px) | 600 | `-0.005em` | sans | `.btn` |
| Micro-label / kicker | 10px (иногда 10.5px) | 600–700 | `0.08–0.14em`, uppercase | mono | `.sidebar__section-label`, `.section-title`, `.details-section__title`, `.details-meta dt`, `.pkg-list__head`, `.settings-diagnostics dt`, `.tabs__count`, `.discover-status__count`, `.toolbar__count`, `.history__filter .field__label` |
| Technical / mono | 10.5–11.5px | 400–600 | обычный / 1.45–1.65 | mono | ID пакетов и задач, версии, байты, даты, пути, коды ошибок, `.code-chip`, логи, чипы версий, диагностика |
| Log | 11.5px | 400 | 1.65 | mono | `.log-panel__pre` |

Правила:

- Заголовок страницы — единственный 31px акцент на экране; не дублируйте его вес в карточках.
- Микролейблы всегда `text-transform: uppercase` и `color: var(--text-muted)`; они не несут
  критический смысл в одиночку — рядом всегда есть значение или подпись.
- Технические данные (ID, версии, пути, даты, время, байты, коды) — `--font-mono`.
  Человеческие имена (пакеты, издатели, описания) — sans/display.
- Заголовки страниц и секций — display; длинные имена пакетов переносятся
  (`overflow-wrap: anywhere`), а не обрезаются.

---

## 4. Пространство, форма, тени, движение

### 4.1. Сетка и ритм

- Базовый шаг — 4px; типовые отступы: 6 / 8 / 10 / 12 / 14 / 16 / 18 / 20 / 22 / 24 / 26 / 32px.
- `.page`: padding `28px 32px 36px`, gap 18px, max-width 1480px. На ≤1080px — `22px 22px 30px`, gap 16px.
- Сайдбар: 236px (≤1080px — 224px), padding `22px 14px 16px`; brand-блок — `4px 8px 26px`.
- Карточки: padding 20–24px (`.details-pane` 22/24, `.settings-card` 22/24, `.provider-card-lg` 22/24).
- Строки списков: 12–14px по вертикали, 16–20px по горизонтали.

### 4.2. Радиусы

`--radius-sm: 8px` (sm-кнопки, чипы, мелкие элементы) · `--radius-md: 12px` (поля, строки,
вложенные панели, тосты, статус-чипы, Source/Dock-поля) · `--radius-lg: 18px` (карточки,
панели) · `--radius-xl: 24px` (центровые карточки онбординга/краша) · `--radius-pill: 999px`
(трек прогресса, счётчики-пилюли, переключатель).
Точечные исключения: маркер заголовка 2.5px, кнопки 10px, иконочные кнопки 9px, модалка
20px, JobDock 16px, brand-плитка 9px (13px на boot-экране).

### 4.3. Тени

- `--shadow-sm: 0 1px 2px rgba(20,18,12,.05)` — карточки в light (`--card-shadow`).
- `--shadow-md: 0 8px 24px rgba(20,18,12,.08), 0 1px 2px rgba(20,18,12,.04)` — центровые карточки онбординга.
- `--shadow-lg: 0 28px 70px rgba(20,18,12,.20), 0 4px 12px rgba(20,18,12,.08)` — модалки, тосты, JobDock.
- В dark карточки без тени (`--card-shadow: none`) и держатся на hairline и разнице
  поверхностей; `--shadow-md`/`--shadow-lg` — глубже и мягче (см. таблицу dark).

### 4.4. Движение

- `--ease: cubic-bezier(.2,.8,.2,1)`; `--transition-fast: 140ms var(--ease)`;
  `--transition-base: 180ms var(--ease)`.
- Hover/active: фон, рамка, цвет; active кнопок — `translateY(0.5px)`; progress — 220ms;
  модалка — `modal-in` 200ms; overlay — `fade-in` 160ms; тост — `toast-in` 220ms.
- Спиннер — 0.7s linear; skeleton shimmer — 1.6s; indeterminate progress — 1.25s.
- `prefers-reduced-motion: reduce`: анимации и переходы гасятся до 0.001ms, спиннер
  останавливается (opacity .7), indeterminate-полоса фиксируется на всю ширину.

### 4.5. Фон и слои

- `.app-shell` (и `.boot-screen` / `.crash-screen`):
  1. мягкое радиальное свечение `--glow` в правом верхнем углу (fixed);
  2. точечная сетка `radial-gradient(var(--dot) 1px, transparent 1.2px)` с шагом 24px.
- Контент-панели всегда непрозрачные (`--bg-surface`); сетка и свечение видны только в
  полях и зазорах. Сайдбар непрозрачный, с hairline справа.
- Слои: контент → JobDock (absolute, z 45) → модалка (z 100) → тосты (z 200).
  При открытом JobDock тосты поднимаются на 94px, чтобы не перекрывать полосу.

### 4.6. Скроллбары и выделение

- Тонкие 8px, трек прозрачный, thumb `--border-strong` (2px прозрачный бортик, скругление
  pill), hover — `--text-muted`. `.content` резервирует жёлоб (`scrollbar-gutter: stable`).
- `::selection { background: var(--highlight); color: var(--signal-ink); }` — лайм + чернила
  в обеих темах.

---

## 5. Компоненты

### 5.1. BrandMark

- Собственная inline-SVG-марка (без внешних ассетов): графитовая плитка `border-radius: 9px`
  (градиент `#1A1E24 → #08090B`, тонкий внутренний блик-рамка) с изометрическим кубом-посылкой:
  верхняя грань — лайм `#C8F05A`, левая — тёплая бумага `#F2F0E9`, правая — тёплый камень
  `#9A978E` (классы `.brand-mark__top/left/right`, viewBox 32×32; грани слегка утоплены к
  центроидам, чтобы тёмные швы читались на 16–24px). Без букв и точек — знак совпадает с
  иконкой приложения/трея.
- В сайдбаре: 32px; на boot-экранах — 46px (радиус 13px).
- Рядом: `win-package-hub` — display 15px/650, `-0.03em`, `white-space: nowrap` (длинное
  имя должно помещаться в 236px сайдбар целиком); tagline (`app.tagline`) — mono 10px,
  uppercase, `0.12em`, `--text-muted`. RU-текст: «консоль пакетов», EN: «package console».

### 5.1.1. Иконка приложения и трея

- Файл `apps/desktop/src-tauri/icons/icon.ico` — мультиразмерная иконка (16, 20, 24, 32, 40,
  48, 64, 128, 256 px; PNG-кадры внутри ICO), генерируется скриптом `scripts/gen-icons.ps1`.
- Мотив SIGNAL: графитовая плитка со скруглёнными углами (`#171A1F` → `#090A0C`, тонкая
  рамка-блик), внутри — изометрический куб-посылка: верхняя грань лайм `#C8F05A`, левая —
  тёплая бумага `#F2F0E9`, правая — тёплый камень `#9A978E`; грани слегка утоплены к
  центроидам, образуя тонкие графитовые швы. Крупные чистые плоскости читаются на 16–24px.
- Альтернативные концепты, рассмотренные при выборе: «Stack» (три изометрических слоя) и
  «Aperture hub» (лаймовое кольцо с бумажным ромбом) — см.
  `docs/screenshots/10-app-icon-options.png`; выбран вариант «Parcel cube».
- Скрипт также сохраняет `icons/icon.png` (512), `icons/32x32.png`, `icons/128x128.png` и
  превью `docs/screenshots/10-app-icon.png`. Та же иконка встроена в ресурсы
  `win-package-hub-helper.exe` (`apps/elevated-helper/helper.rc`).
- Tauri использует `icons/icon.ico` для окна и трея (`default_window_icon()`).

### 5.2. Sidebar и навигация

- Контейнер: `--bg-sidebar`, hairline справа, вертикальная flex-колонка.
- Brand-блок, затем микро-лейбл «Рабочее пространство» (`.sidebar__section-label`, i18n
  `nav.workspace`) с отступом `0 12px 8px`.
- `.nav-item`: высота 38px, радиус 10px, padding `0 10px 0 14px`, gap 10px, иконка 18px,
  sans 13px/550, `--text-secondary`; hover — `--bg-surface-hover` + `--text`.
- `.nav-item.is-active`: фон `--sidebar-active-bg`, текст `--sidebar-active-text`, hairline
  `--sidebar-active-border`, иконка `--accent`, вес 600; **слева вертикальная полоска 3px**
  (`top/bottom: 9px`) цвета `--sidebar-active-bar` (лайм) с тонкой окантовкой
  `--sidebar-active-bar-edge` в light для чёткости на белой подложке.
- Бейджи: mono 10px/700, pill, высота 19px, `min-width: 21px`. «Обновления» —
  `--accent` / `--accent-contrast` (light: чернила/светлый, dark: лайм/тёмный);
  «Активные задачи» — `--warning-bg` / `--warning` / `--warning-border`.
- Footer: `.helper-indicator` и `.provider-card` — компактные статус-чипы: фон
  `--bg-surface-2`, hairline `--border`, радиус 12px, padding 10×12px, без тени; имя
  12.5px/600, мета — mono 10.5px `--text-muted`; hover — `--bg-surface-hover` +
  `--border-strong`. «Настройки» — обычный `.nav-item`, отделён hairline сверху.

### 5.3. PageHeader

- Flex-строка: слева заголовок + подзаголовок, справа `.page-header__actions` (gap 8px,
  перенос). Выравнивание по центру блока заголовка.
- `.page-header__title`: display 31/640/`-0.025em`/1.1, flex; `::before` — квадрат 9×9px,
  радиус 2.5px, фон `--accent` (light — чернила, dark — лайм), gap 12px. Это единственный
  декоративный маркер заголовка.
- `.page-header__subtitle`: 13px, `--text-secondary`, `padding-left: 21px` — выровнен по
  тексту заголовка. Никаких подложек и полос под шапкой.

### 5.4. Кнопки

| Вариант | Фон | Текст | Рамка | Hover |
|---|---|---|---|---|
| `primary` | `--accent` | `--accent-contrast` | прозрачная | `--accent-hover` |
| `secondary` | `--bg-surface` | `--text` | `--border-strong` | `--bg-surface-hover` |
| `ghost` | прозрачный | `--text-secondary` | прозрачная | `--bg-surface-hover`, `--text` |
| `danger-ghost` | `--danger-bg` | `--danger` | `--danger-border` | `--danger-solid` + `--on-danger` |
| `danger` | `--danger-solid` | `--on-danger` | прозрачная | `--danger-solid-hover` |

- Размеры: md — высота 36px, padding `0 14px`, радиус 10px, sans 13px/600/`-0.005em`,
  gap 7px; sm — высота 30px, padding `0 10px`, радиус 8px, 12.5px, gap 5px.
- Active: `translateY(0.5px)`. Disabled: `opacity: .5`, `cursor: not-allowed`.
- Focus-visible: `outline: 2px solid var(--focus-ring); outline-offset: 2px` — не убирать.
- Icon-button: `.btn--icon` 34×36px, радиус 9px; `.icon-btn` 32×32px, радиус 9px, прозрачный,
  muted → hover `--bg-surface-hover` / `--text`. В шапке модалки `.icon-btn` — круглая
  34px кнопка с hairline и `--bg-surface-2`.
- Спиннер внутри primary/danger-кнопки перекрашивается в контрастный цвет кнопки
  (через `color-mix`), чтобы кольцо было видно на лайме/чернилах/коре.

### 5.5. Поля, селекты, переключатели, чекбоксы

- `.input`, `.select`: высота 38px, радиус 10px, padding `0 12px`, фон `--bg-surface-2`,
  hairline `--border`, sans 13px; placeholder `--text-muted`.
- Hover (без фокуса): `border-color: --border-strong`. Focus-visible: `outline: none`,
  `border-color: --accent`, `box-shadow: 0 0 0 3px var(--focus-soft)`, фон `--bg-surface`.
- `.select` — `appearance: none`, шеврон 15px справа (`--text-muted`), padding справа 32px.
- Поиск в Discover — «командное поле»: высота 42px, радиус 12px, фон `--bg-surface`,
  рамка `--border-strong` (hover — `--text-muted`), иконка лупы 16px слева (13px), при
  фокусе — `--accent` + кольцо `--focus-soft` (dark — лаймовое, light — чернильное).
  Кнопка «Найти» рядом — высота 42px, радиус 12px.
- Поля с иконкой: `padding-left: 36px`; иконка `--text-muted`, при `:focus-within` —
  `--accent`. Ошибка: рамка `--danger`, кольцо `--danger-bg`.
- `.input--number`: mono 12.5px, tabular-nums, `max-width: 200px` (в 3-колоночной сетке —
  на всю колонку).
- `.switch`: 40×24px, pill, трек `--switch-off` / `--border-strong`, бегунок 18px
  (`--switch-knob`), checked — трек `--accent`, бегунок `--switch-knob-checked`,
  `translateX(16px)`. В light checked — чернила + светлый бегунок, в dark — лайм + тёмный.
- `.checkbox`: кастомный нативный input 17×17px, радиус 5px, рамка 1.5px `--border-strong`,
  фон `--bg-surface-2`; checked — `--accent` + галочка `--accent-contrast`; focus-visible —
  outline 2px `--focus-ring`, offset 2px.
- `.field`: gap 6px; label 12.5px/600 `--text-secondary`; hint 12px `--text-muted`;
  error 12px/500 `--danger`.

### 5.6. Карточки и панели

- `.card`: `--bg-surface`, hairline `--border`, радиус 18px, `box-shadow: var(--card-shadow)`
  (light — sm, dark — none). Внутренние отступы 20–24px (`.card-pad: 22px`).
- Карточки со списками/таблицами обрезают содержимое по радиусу (`overflow: hidden`), кроме
  скроллящихся `.discover-results` и `.discover-details`.
- Интерактивные строки/карточки: hover — `--bg-surface-2` или `--bg-surface-hover` +
  `--border-strong`; transition 140ms.

### 5.7. Списки, таблицы, строки

- Контейнер — одна `.card`-панель; строки прозрачные, разделены hairline `--border`,
  padding 13–14px × 18–20px; hover — `--bg-surface-2`.
- Заголовки колонок (`.pkg-list__head`) — mono 10px/600, uppercase, `0.12em`,
  `--text-muted`, высота 42px, без фоновой плашки.
- Выбранная строка (`is-selected` / `is-expanded`): фон `--accent-soft`, inset-полоса 2px
  слева `--accent` (у `.result-row` — `box-shadow: inset 2px 0 0 var(--accent)` + рамка
  `--accent-soft-border`; у раскрытой строки истории — фон `--bg-surface-2`).
- Имя пакета — 13.5px/600, `-0.008em`; вторичная строка — 11–12px `--text-muted`; ID —
  mono 11px; версия — mono 11.5px `--text-secondary`.
- Discover: `.result-row` — радиус 12px, gap 12px, padding 11×12px; `.monogram` — нейтральная
  плитка 36px (md 40, lg 56) с hairline, фон `--bg-surface-2`, display 14–22px/650; в
  выбранной строке — рамка `--accent-soft-border`, текст `--text`.
- Installed: сетка `minmax(0,1fr) 104px 104px 204px`, gap 14px, padding 0 20px; ≤1080px —
  `86px 88px 184px`, gap 10px, padding 16px.
- Updates: сетка `minmax(0,1fr) 226px 104px 112px`, gap 14px, padding 14×20px; ≤1080px —
  `190px 88px 96px`, gap 10px, padding 13×16px. Версии — mono 11.5px; доступная версия —
  `--accent`/650; `is-unknown` — sans 12px muted.
- Sources: `.sources-items` — вложенная панель с рамкой и радиусом 12px; `.source-row` —
  прозрачная, padding 14×16px, hover `--bg-surface-2`; имя 15px/620, факты — dt mono
  10px uppercase muted, dd mono 11px secondary.
- Тулбары (`.toolbar`): поиск `flex: 0 1 360px` (≤1080px — 332px), switch 12.5px, счётчик
  справа — mono 10.5px uppercase `0.08em` muted.

### 5.8. Бейджи, точки, code-chip

- `.badge`: высота 20px (md — 24px), padding `0 7px` (md `0 9px`), радиус 6px (md 7px),
  mono 10px (md 10.5px)/600, uppercase, `letter-spacing: .05em`, gap 4px, иконка 12px.
  Тона: `neutral`, `accent` (`--accent-soft` + `--accent-soft-border` + `--accent`),
  `info`, `success` (в т.ч. «Установлено»), `warning` («Есть обновление»), `danger` — каждый
  на своей мягкой паре.
- `.status-dot`: 8px круг, цвет статуса; `.status-dot--pulse` — плавная пульсация (в
  reduced-motion отключена).
- `.code-chip`: mono 11px, радиус 6px, фон `--bg-surface-2`, рамка `--border`, текст
  `--text-secondary`, padding 1×6px.

### 5.9. Модалки

- `.modal-overlay`: `--overlay` + `backdrop-filter: blur(8px) saturate(.85)`
  (`-webkit-` для WebView2), fade-in 160ms.
- `.modal`: `--bg-elevated`, hairline `--border`, радиус 20px, `--shadow-lg`, ширина
  `min(600px, 100%)` (sm — `min(460px, 100%)`), `max-height: calc(100vh - 48px)`,
  `modal-in` 200ms. Внутри: header (22/24px), body (24px по бокам), footer.
- Заголовок — display 18px/650/`-0.015em`; крестик — круглая `.icon-btn` 34px.
- Footer: `--bg-surface-2`, hairline сверху, padding 14×24px, кнопки справа.
- `.modal-package`: `--bg-surface-2`, hairline, радиус 12px, padding 12×14px; имя 14px/650,
  мета — mono 11px muted; monogram 40px.
- `.modal-facts`: панель `--bg-surface-2`, радиус 12px; dt 12px muted, dd — mono 11.5px.
- `.form-grid`: 2 колонки, gap 14×16px; `.form-checks`: gap 12px + hairline сверху.
- `.modal__lead` 15px/600; `.modal__hint` 12.5px muted/1.55.

### 5.10. Тосты

- `.toast`: «чернильная» карточка в обеих темах (`--toast-bg`: light `#141517`,
  dark `#1A1D21`), текст `--toast-text`, вторичный `--toast-muted`, hairline `--toast-border`,
  радиус 12px, `--shadow-lg`, padding `12px 10px 12px 18px`, gap 10px, `toast-in` 220ms.
- Слева — полоса 3px `::before` и иконка цвета типа (`--toast-success/warning/danger/info`);
  крестик 26px, hover `--toast-hover`.
- Заголовок 13px/600; описание 12px/1.5. Стек — `right: 20px; bottom: 20px`, ширина
  `min(392px, calc(100vw - 40px))`; при открытом JobDock — `bottom: 94px`.

### 5.11. JobDock

- Плавающая нижняя командная полоса по центру `.main-column`: `position: absolute; left: 50%;
  bottom: 18px; transform: translateX(-50%); width: min(720px, calc(100% - 40px)); z-index: 45`.
- Фон `--dock-bg` (полупрозрачный `--bg-elevated`) + `backdrop-filter: blur(16px)
  saturate(1.15)`, рамка `--border-strong`, радиус 16px, `--shadow-lg`, padding `10px 12px
  10px 16px`, gap 14px.
- Состав: спиннер 14px → счётчик (12.5px/650) → разделитель → статус (warning, 600) →
  название с прогрессом (ellipsis) → прогресс-бар 6px шириной 168px (≤1080px — 124px) →
  sm-кнопка «Открыть». Высота бара ~52px.
- При открытом доке `.content .page` получает `padding-bottom: 108px` (Discover — 96px), а
  `.toasts` поднимаются на 94px. Используется `:has(.job-dock)`.

### 5.12. Прогресс, спиннеры, скелетоны

- `.progress`: высота 6px (md — 8px), pill, трек `--progress-track`, заливка `--accent`
  (success / warning / danger — соответствующие токены), transition 220ms.
  Indeterminate — полоса 35% с `progress-slide 1.25s`.
- `.spinner`: кольцо 2px, `--border-strong` + верх `--accent`; в кнопках — контрастный цвет
  кнопки; в лог-панели — лаймовый верх на тёмном.
- `.skeleton`: `--skeleton-a/b`, shimmer 1.6s, радиус 6px; `.skeleton-list` — gap 10px.

### 5.13. Баннеры, ошибки, пустые состояния

- Баннеры (`.info-banner`, `.provider-banner`, `.helper-lost-banner`, `.resync-bar`,
  `.job-uac-note`, `.error-state`, `.job-error`) — hairline-карточки радиуса 14px (компактные
  — 12px) на тонированной подложке статуса, с цветной полосой 3px слева (`::before`,
  `--banner-accent`) и цветной иконкой. Текст 12.5–13px, secondary; заголовок 13px/650.
  Верхние баннеры (`resync`, `helper-lost`, `provider-banner`) — плавающие карточки с
  внешним отступом 14–16px / 24–32px, а не «кислотная полоса на всю ширину».
- `.error-state`: danger-bg, danger-border, полоса/иконка `--danger`, код в `.code-chip`,
  диагностика mono 11px muted, кнопка «Повторить» secondary sm.
- `.empty-state`: по центру, padding 46×24px (compact — 26×16px), иконка-плитка 56px (compact
  44px) радиуса 16px на `--bg-surface-2`, заголовок display 15/640, описание 12.5px muted,
  действие — кнопка. В `.discover-results` пустое состояние центрируется по высоте панели.

### 5.14. Табы, лог, история

- `.tabs`: gap 22px, hairline снизу; вкладка — sans 13px/550, padding 10×2px, нижняя
  граница 2px прозрачная; активная — `--text`/600 + граница `--accent`; hover без фона.
  Счётчик — mono 10px pill; активный — `--accent` / `--accent-contrast`.
- `.log-panel`: всегда тёмная (`--log-bg` / `--log-text`), радиус 12px; шапка с mono
  10px/600 uppercase `0.1em` заголовком «Лог задачи»; ghost-кнопки 26px; `<pre>` mono 11.5px/1.65,
  `max-height: 280px`; `:focus-visible` — лаймовый outline внутри; примечание 11px
  `--log-muted`.
- История: фильтры — отдельная `.card`-панель (padding 14×18px), подписи полей — mono
  10px uppercase muted; строки `.history-row` — прозрачные, summary 13×18px, hover
  `--bg-surface-2`; раскрытая — summary и детали на `--bg-surface-2`, детали с hairline
  сверху, padding `12px 18px 18px 62px`; `.job-details` — вложенная панель `--bg-surface-2`
  радиуса 12px, dd mono 11px; футер — mono 10.5px uppercase muted.
- Активность: `.activity-panel` gap 18px, `.activity-list` gap 12px; `.batch-card` — card
  радиуса 18px, padding 18×20px, иконка 36px в `--accent-soft`; `.job-card` — радиус 16px,
  padding 16×18px, активная — рамка `--accent-soft-border` + полоса 3px `--accent` слева
  (`::before`); вложенная — `--bg-surface-2`, радиус 12px, padding 14×16px.

### 5.15. Sources, Settings, ProviderGate

- `.info-banner` — info-тон, полоса `--info`; `.provider-card-lg` — card-панель радиуса 18px,
  padding 22×24px, имя display 18/640, id mono 10.5px, статус-бейдж md, факты — вложенная
  панель `--bg-surface-2`; `.capabilities` — сетка auto-fill 255px, элементы 12.5px,
  иконка-чип 20px (on — success-тон), состояние — mono 10px uppercase muted.
- `.helper-card` — та же card-панель; в неактивном состоянии кнопки disabled.
- Settings: `.settings-card` — card-панель padding 22×24px, gap 16px, заголовок display
  17/630; сетки 2/3 колонки gap 16×20px; `.settings-switches` — строки с hairline сверху
  (padding 12px 0), label 13/550, desc 12px muted; `.settings-footer` — панель радиуса 14px,
  padding 12×14×12×20px, статус 12px warning, кнопки справа.
- Диагностика: `.settings-diagnostics__grid` — вложенная панель `--bg-surface-2` радиуса
  12px, padding 14×16px, 2 колонки; dt — mono 10px uppercase `0.1em` muted; dd — mono
  11.5px `--text`; широкие строки (пути) — на всю ширину. Предупреждения — warning-тон,
  ошибки — danger-тон, радиус 12px.
- ProviderGate: центровая карточка радиуса 24px, padding 34×36px, иконка 62px в плитке
  радиуса 18px, заголовок display 22/640, hint 13px/1.6 secondary; факты — панель
  `--bg-surface-2`; degraded-баннер — warning-карточка с полосой.

---

## 6. Доступность

- **Контраст.** Проверены ключевые пары (WCAG 2.x):
  - light: text/surface 17.5:1, secondary/surface 8.1:1, muted/surface 6.0:1,
    muted/sidebar 5.0:1, muted/accent-soft 4.9:1, accent-contrast/accent 16.8:1,
    white/danger-solid 4.76:1, статусы на своих soft-фонах 4.58–5.39:1;
  - dark: text/surface 16.0:1, secondary/surface 8.0:1, muted/surface 5.2:1,
    muted/surface-2 4.93:1, muted/hover 4.56:1, accent-contrast/accent 14.97:1,
    ink/danger-solid 7.69:1, статусы на своих soft-фонах 6.88–10.85:1;
  - тосты: 16.6:1 (light) / 14.8:1 (dark) основной текст; 9.2 / 7.9 muted; статусные иконки
    7.4–11.9:1; лог: 14.3 / 13.7 основной, 7.2 / 6.0 примечания.
- **Focus-visible.** Глобально `outline: 2px solid var(--focus-ring); outline-offset: 2px`.
  Поля/селекты используют рамку `--accent` + кольцо `--focus-soft` (это тоже видимый фокус).
  Не ставьте `outline: none` без замены. В модалке фокус-трап и возврат фокуса — в `Modal.tsx`.
- **Семантика.** Навигация — `<nav>` + `NavLink`; вкладки — `role="tablist"` с roving focus;
  прогресс — `role="progressbar"` с `aria-valuetext`; тосты — `role="status|alert"`;
  модалка — `role="dialog" aria-modal="true"`; ошибки — `role="alert"`; иконки декоративные —
  `aria-hidden`.
- **Reduced motion.** В `app.css` и `design-code.css` блок `prefers-reduced-motion` глушит
  анимации; спиннер и indeterminate-прогресс переходят в статичное состояние.
- **Плотность.** Микролейблы не уменьшаются ниже 10px; основной текст — 13–13.5px.
  Интерактивные зоны — не меньше 30–32px по короткой стороне (sm-кнопки/иконки — 30–34px).

---

## 7. Do / Don't

**Do**

- Начинайте новый экран с `.page` → `PageHeader` → `.card`-панели; внутри — строки с
  hairline-разделителями.
- Для секций и таблиц используйте mono-микролейбл (`section-title` / `details-section__title`
  / `dt`), для значений — обычный или mono-текст по правилам выше.
- Для интерактивного выбора — `--accent-soft` + полоса/рамка `--accent`; для hover —
  `--bg-surface-2` / `--bg-surface-hover`.
- Для статусов — готовые пары `--<tone>`, `--<tone>-bg`, `--<tone>-border` и `<Badge tone>`.
- Новые цвета добавляйте в `tokens.css` в обе темы (или в общий блок, если токен темы не
  зависит), затем используйте через `var(--…)`.
- Для новых состояний загрузки — `Skeleton` / `SkeletonList` / `Spinner`, ошибок — `ErrorState`,
  пустоты — `EmptyState`; не изобретайте собственные заглушки.

**Don't**

- Не использовать лайм как текст на светлом фоне и как большой фон под текстом (кроме
  primary-кнопок/бейджей с `--accent-contrast`).
- Не добавлять фиолетовые/синие градиенты, неоновые тени, glassmorphism на контент-панели,
  несколько цветных акцентов одновременно.
- Не оборачивать каждую строку списка в отдельную тяжёлую карточку с тенью — это ломает
  «ledger»-характер.
- Не хардкодить HEX/rgba в компонентах и новых правилах `design-code.css` (исключения —
  только производные, уже вынесенные в токены: overlay, glow, dock, toast, тени).
- Не заменять `:focus-visible` на `outline: none`; не уменьшать микролейблы ниже 10px.
- Не переименовывать классы, используемые тестами и QA-скриптами (`pkg-row`, `result-row`,
  `update-row`, `history-row`, `discover-status`, `discover-results`, `discover-details`,
  `details-meta`, `provider-card`, `content`, `page-header`, `job-card`, `toast`, `log-panel`
  и т.д.).
- Не подключать внешние шрифты, CDN, скрипты и картинки — CSP жёсткий.

---

## 8. Карта реализации

| Слой | Файл | Что содержит |
|---|---|---|
| Токены | `apps/desktop/src/styles/tokens.css` | Полная палитра Paper/Ink, статусы, тени, радиусы, шрифты, `--ease`/transition, `--dot`, `--glow`, `--highlight`, sidebar-active-*, brand-*, toast-*, dock-*, log-muted, switch-knob-*. Все старые имена переменных сохранены; добавлены новые. |
| Базовые стили | `apps/desktop/src/styles/app.css` | Исходная структурная вёрстка и keyframes; не переписывался, служит фундаментом. |
| Дизайн-код | `apps/desktop/src/styles/design-code.css` | Слой SIGNAL после `app.css`: фон/сетка, сайдбар, заголовки, кнопки, поля, бейджи, модалки, тосты, JobDock, все страницы, адаптив ≤1080px, reduced-motion. Подключён в `src/main.tsx` после `app.css`. |
| Каркас | `src/app/AppLayout.tsx` | Добавлен `.sidebar__section-label` с `nav.workspace` перед основной навигацией. |
| Бренд | `src/app/BrandMark.tsx` | Собственная SVG-марка: графитовая плитка + изометрический куб-посылка (лайм/бумага/камень) без букв и внешних ассетов. |
| Копирайт | `src/lib/i18n.ts` | `app.tagline`: «консоль пакетов» / «package console»; `nav.workspace`: «Рабочее пространство» / «Workspace». |
| Страницы | `src/features/**`, `src/app/**`, `src/components/**` | Логика и DOM-классы сохранены; в `InstalledPage` поиск обёрнут через `wrapperClassName="toolbar__search"` вместо класса на `<input>`, чтобы тулбар управлял шириной поля. Остальные изменения — на уровне CSS-слоя. |
| HTML | `apps/desktop/index.html` | `<title>win-package-hub — package console</title>`, `meta name="theme-color"` для light/dark, `meta name="description"`. Без внешних ресурсов. |
| Тесты | `src/app/AppLayout.test.tsx` | Добавлена проверка бренд-марки, tagline и метки «Рабочее пространство»; существующие проверки не удалены. |
| Документ | `docs/design-code.md` | Этот файл. |
| Иконка | `scripts/gen-icons.ps1`, `apps/desktop/src-tauri/icons/icon.ico` | Графитовая плитка с изометрическим кубом-посылкой (лаймовая верхняя грань, бумажная левая, каменная правая); мультиразмерный ICO + PNG-превью; варианты — `10-app-icon-options.png`. |
| Скриншоты | `docs/screenshots/01-discover.png` … `10-app-icon.png`, `10-app-icon-options.png` | Актуальные снимки тёмной и светлой тем (1280×820), превью иконки и лист рассмотренных вариантов иконки. |

### Как продолжать

1. Новый элемент — сначала токены (если нужны) в `tokens.css` в обе темы, затем правило в
   `design-code.css` в соответствующей секции (нумерация секций в шапке файла).
2. Для новой страницы используйте `.page`, `PageHeader`, `.card`, `.toolbar`, `EmptyState`,
   `ErrorState`, `SkeletonList`, `Badge`, `Button` — они уже приведены к SIGNAL.
3. Проверка после изменений: `npm run typecheck`, `npm run lint`, `npm run test -- --run`,
   `npm run build`; визуально — `npm run tauri -- build --debug --no-bundle`, запуск с
   временным `WPH_DATA_DIR` и CDP-скриншоты в обеих темах на 1280×820 и 1000×680.
4. Не забывайте про `prefers-reduced-motion` и `:focus-visible` для любых новых интерактивных
   элементов.
