# Дизайн-код SIGNAL 1.1 — win-package-hub

> **«Тихие поверхности — громкий сигнал».**
> SIGNAL 1.1 («quieter») — спокойная, «нативная» версия SIGNAL: тёплая бумага (light) или
> глубокий графит (dark), тонкие hairline-разделители, ясная типографика и один акцент —
> лайм `#C8F05A`, который появляется только там, где он действительно сигнал (плитка бренда,
> primary-кнопка в тёмной теме, прогресс, `::selection`, фокус).
> Никакой декоративной точечной сетки, радиального свечения, «кикеров» капсом, лаймовых
> полосок у активных пунктов, тяжёлых теней и стекломорфизма.

Две темы — две стороны одного характера:

- **Paper & Signal (light)** — тёплая бумага, чернила как основной акцент; лайм — только
  плитка фирменного знака, прогресс, выделение и минимальные акценты. Primary-кнопки —
  чернильные, светлый текст на них.
- **Ink & Signal (dark)** — глубокий графит, тёплый белый текст; лайм — primary-кнопки,
  фокус, прогресс, выделение и плитка бренда.

Тема применяется через `<html data-theme="light|dark">` (`lib/theme.ts`); все цвета живут в
`apps/desktop/src/styles/tokens.css`.

---

## 1. Принципы

1. **Плоская поверхность молчит.** Фон окна — ровный `--bg-app` (paper/ink), без сетки и
   свечения. Карточки и панели — плоские `--bg-surface` с hairline `--border`; в light
   допускается едва заметная тень, в dark карточки без тени.
2. **Один акцент на состояние.** Лайм — только плитка бренда (иконка приложения и
   `.brand-mark`), primary-кнопка в dark, прогресс-бар, `::selection` и фокус. В light
   primary-кнопки чернильные. Активный пункт навигации и выбранная строка — спокойная
   подложка + hairline, без цветных полос слева.
3. **Ясная типографика без декора.** Заголовок страницы — чистая строка display-шрифта без
   квадратика-маркера. Заголовки секций и подписи полей — обычный UI-шрифт, normal case,
   11–15px, вес 500–600. Никаких mono-uppercase «кикеров».
4. **Mono — только для технических значений.** Идентификаторы пакетов, версии, размеры,
   время/даты, хэши, пути, код в технических подробностях, логи. Человеческие имена, статусы,
   бейджи, подписи колонок и кнопки — sans.
5. **Человеческий интерфейс.** Пользователь видит понятный заголовок, пояснение и действие.
   Сырые коды ошибок, PID, версии helper/winget, диагностика, JSON-details, env-переменные и
   «отладочные» разделы живут только в backend/логах или в свёрнутом блоке
   «Технические подробности» (mono) у failed-задачи.
6. **Цвет — из токенов.** Компоненты не хардкодят HEX/rgba вне `tokens.css` (исключение —
   фиксированные цвета фирменной плитки/куба в `.brand-mark` и `scripts/gen-icons.ps1`,
   потому что знак одинаков в обеих темах).
7. **Движение короткое и собранное.** 140–220 ms, `cubic-bezier(.2,.8,.2,1)`, только
   hover/active/focus/появление; `prefers-reduced-motion` уважается.
8. **Доступность — часть стиля.** Контраст мелкого текста ≥ 4.5:1, явный `:focus-visible`
   с offset, нативные `button/select/input` с сохранённой семантикой и клавиатурой.

---

## 2. Палитра

### 2.1. Light — «Paper»

| Токен | HEX / значение | Назначение |
|---|---|---|
| `--bg-app` | `#F2EEE5` | Ровный фон окна (тёплая бумага) |
| `--bg-sidebar` | `#EAE5DA` | Фон сайдбара |
| `--bg-surface` | `#FCFAF5` | Карточки, панели, модальные поверхности |
| `--bg-surface-2` | `#F5F1E8` | Вложенные панели, поля, hover-строки, monogram-плитки |
| `--bg-surface-hover` | `#EEE9DE` | Hover пунктов навигации, ghost-кнопок |
| `--bg-elevated` | `#FFFDF8` | Модалки, приподнятые слои |
| `--border` | `#DED7CA` | Hairline-разделители, рамки карточек |
| `--border-strong` | `#C7BFB0` | Рамки полей/кнопок, hover-границы, выбранная строка |
| `--text` | `#141517` | Основной текст (чернила) |
| `--text-secondary` | `#4F4D47` | Вторичный текст, подзаголовки, подписи полей |
| `--text-muted` | `#665F55` | Подписи, метаданные, placeholder¹ |
| `--text-inverse` | `#FBF9F4` | Текст на тёмном |
| `--accent` | `#141517` | Primary-кнопки, ссылки, фокус |
| `--accent-hover` | `#2B2C30` | Hover primary |
| `--accent-active` | `#000000` | Active primary |
| `--accent-contrast` | `#F8F5EE` | Текст/иконки на primary |
| `--accent-soft` | `#E7E2D6` | Мягкие акцентные подложки (бейдж `accent`, active-job) |
| `--accent-soft-border` | `#D6CFBF` | Hairline акцентных чипов |
| `--signal` / `--highlight` | `#C8F05A` | Лайм-сигнал: `::selection`, минимальные акценты |
| `--signal-ink` | `#141517` | Текст на лайме |
| `--focus-ring` | `#141517` | `outline` при `:focus-visible` |
| `--focus-soft` | `rgba(20,21,23,.16)` | Кольцо фокуса полей |
| `--success` / `-bg` / `-border` | `#2D7A3E` / `#E6F2E2` / `#BFD9B8` | Успех, «Установлено» |
| `--info` / `-bg` / `-border` | `#2B5FBF` / `#E6EDF8` / `#C2D2EC` | Информация, msstore |
| `--warning` / `-bg` / `-border` | `#8F5E00` / `#F8EED6` / `#E6D2A4` | Предупреждения, обновления, ожидание UAC |
| `--danger` / `-bg` / `-border` | `#B3261E` / `#F9E5E1` / `#EBC0BA` | Ошибки, мягкие danger-кнопки |
| `--danger-solid` / hover / `--on-danger` | `#D33A2C` / `#B3261E` / `#FFFFFF` | Подтверждающие danger-кнопки |
| `--neutral` / `-bg` / `-border` | `#4F4D47` / `#EAE5DA` / `#D8D1C4` | Нейтральные бейджи |
| `--switch-off` / `--switch-knob` / `--switch-knob-checked` | `#CFC8BA` / `#FFFFFF` / `#F8F5EE` | Переключатель |
| `--progress-track` | `#E2DDD2` | Трек прогресса |
| `--skeleton-a` / `--skeleton-b` | `#E9E4DA` / `#F5F1E8` | Shimmer-скелетон |
| `--overlay` | `rgba(20,18,12,.42)` | Подложка модалки (+ blur 6px) |
| `--shadow-sm` / `-md` / `-lg` | см. `tokens.css` | Мягкие минимальные тени; `--card-shadow = --shadow-sm` |
| `--log-bg` / `--log-text` / `--log-border` / `--log-muted` | `#141517` / `#E7E3D8` / `#2A2C30` / `#A7A296` | Лог-панель (всегда тёмная) |
| `--sidebar-active-bg` / `-text` / `-border` | `#FCFAF5` / `#141517` / `rgba(20,21,23,.12)` | Активный пункт навигации (светлая карточка + hairline) |
| `--brand-shadow` | `0 0 0 1px rgba(11,12,14,.10), 0 1px 2px rgba(20,18,12,.16)` | Тень/тонкий контур лаймовой плитки бренда |
| `--toast-bg` / `-text` / `-muted` / `-border` / `-hover` | `#141517` / `#F7F4ED` / `#BDB8AC` / `#2C2D31` / `rgba(255,255,255,.10)` | «Чернильный» тост |
| `--dock-bg` | `rgba(255,253,248,.92)` | Командная полоса JobDock (лёгкий blur) |

¹ `--text-muted` затемнён до `#665F55`, потому что на `--bg-sidebar` исходный `#6F695E` давал
4.33:1. Итог: ≥ 4.7:1 на всех светлых поверхностях, включая сайдбар и `--accent-soft`.

### 2.2. Dark — «Ink»

| Токен | HEX / значение | Назначение |
|---|---|---|
| `--bg-app` | `#0B0C0E` | Ровный фон окна |
| `--bg-sidebar` | `#0E1012` | Фон сайдбара |
| `--bg-surface` | `#131518` | Карточки, панели |
| `--bg-surface-2` | `#191B1F` | Вложенные панели, поля, hover-строки, плитки |
| `--bg-surface-hover` | `#1F2227` | Hover навигации, ghost-кнопок |
| `--bg-elevated` | `#17191D` | Модалки, приподнятые слои |
| `--border` | `#25282E` | Hairline-разделители |
| `--border-strong` | `#383C45` | Рамки, hover-границы, выбранная строка |
| `--text` | `#F2F0E9` | Основной тёплый белый текст |
| `--text-secondary` | `#AEABA2` | Вторичный текст |
| `--text-muted` | `#8C8980` | Подписи, метаданные (≥ 4.56:1 на всех поверхностях) |
| `--text-inverse` | `#0B0C0E` | Текст на светлом |
| `--accent` | `#C8F05A` | Primary-кнопки, фокус, прогресс, ссылки |
| `--accent-hover` / `-active` | `#D6FA72` / `#B2DA45` | Hover / active primary |
| `--accent-contrast` | `#0B0C0E` | Текст/иконки на лайме |
| `--accent-soft` | `#1D2414` | Мягкие акцентные подложки (бейдж `accent`, active-job) |
| `--accent-soft-border` | `rgba(200,240,90,.20)` | Hairline акцентных чипов |
| `--signal` / `--highlight` | `#C8F05A` | Лайм-сигнал |
| `--signal-ink` | `#0B0C0E` | Текст на лайме |
| `--focus-ring` / `--focus-soft` | `#C8F05A` / `rgba(200,240,90,.20)` | Фокус |
| `--success` / `-bg` / `-border` | `#9BE37A` / `#142116` / `#28432A` | Успех |
| `--info` / `-bg` / `-border` | `#83B8FF` / `#111D2E` / `#223A5C` | Информация |
| `--warning` / `-bg` / `-border` | `#F3BC55` / `#251D0E` / `#4A3A1A` | Предупреждения |
| `--danger` / `-bg` / `-border` | `#FF7C6E` / `#2A1513` / `#56251F` | Ошибки |
| `--danger-solid` / hover / `--on-danger` | `#FF7C6E` / `#FF9388` / `#1A0908` | Danger-кнопки |
| `--neutral` / `-bg` / `-border` | `#AEABA2` / `#1D1F23` / `#30343B` | Нейтральные бейджи |
| `--switch-off` / `--switch-knob` / `--switch-knob-checked` | `#33373E` / `#F2F0E9` / `#0B0C0E` | Переключатель |
| `--progress-track` | `#24272D` | Трек прогресса |
| `--skeleton-a` / `--skeleton-b` | `#1B1E22` / `#23262C` | Скелетон |
| `--overlay` | `rgba(2,3,5,.66)` | Подложка модалки (+ blur 6px) |
| `--shadow-sm` / `-md` / `-lg` | см. `tokens.css` | Тени; `--card-shadow: none` (карточки держатся на hairline) |
| `--log-bg` / `--log-text` / `--log-border` / `--log-muted` | `#07080A` / `#D8D5CC` / `#1C1F23` / `#908D84` | Лог-панель |
| `--sidebar-active-bg` / `-text` / `-border` | `#1B1E23` / `#F2F0E9` / `rgba(255,255,255,.08)` | Активный пункт (чуть светлее фон + hairline) |
| `--brand-shadow` | `0 0 0 1px rgba(11,12,14,.40), 0 1px 2px rgba(0,0,0,.40)` | Тень лаймовой плитки бренда |
| `--toast-bg` / `-text` / `-muted` / `-border` / `-hover` | `#1A1D21` / `#F2F0E9` / `#B4B1A8` / `#33373F` / `rgba(255,255,255,.08)` | Тост-карточка |
| `--dock-bg` | `rgba(23,25,29,.92)` | JobDock |

Общие для тем (не переопределяются): `--ease`, `--transition-fast/base`, радиусы,
`--toast-success #9BE37A`, `--toast-warning #F3BC55`, `--toast-danger #FF8A7D`,
`--toast-info #83B8FF` — тосты всегда тёмные, поэтому их тональные цвета рассчитаны на
чернильный фон. Токены `--dot`, `--glow`, `--sidebar-active-bar`, `--sidebar-active-bar-edge`
и `--brand-signal` удалены вместе с декоративным фоном и лаймовой полоской навигации.

### 2.3. Правила акцента и лайма

- **Light:** `--accent = --text = #141517`. Лайм запрещён как цвет текста на светлом фоне;
  допустим как заливка плитки бренда, прогресс-бара, `::selection`, фокус внутри тёмной
  лог-панели.
- **Dark:** `--accent = --signal = #C8F05A`, `--accent-contrast = #0B0C0E`. Лайм используется
  для primary-кнопок, фокуса, прогресса, `::selection` и плитки бренда; лаймовый текст
  допустим на тёмных поверхностях (контраст > 12:1).
- **Активный пункт навигации** — спокойная подложка `--sidebar-active-bg` + hairline
  `--sidebar-active-border` + primary-текст; иконка наследует цвет текста (`currentColor`).
  Никаких лаймовых полос/свечения.
- **Выбранная строка списка** — мягкая подложка `--bg-surface-2` + hairline
  `--border-strong` (у раскрытой строки истории — `--bg-surface-2`). Без inset-полос и
  ярких акцентов.
- **Danger:** «мягкая» danger-кнопка (`--danger-bg` / `--danger-border` / `--danger`) для
  удаления в таблицах/деталях; `--danger-solid` — только для финального подтверждения в
  модалке.
- **Статусные бейджи** всегда используют пару «текст + мягкая подложка + hairline» из одной
  статусной группы.

---

## 3. Типографика

Системные семейства (никаких внешних шрифтов/CDN — CSP):

- `--font-display`: `"Segoe UI Variable Display", "Segoe UI Variable", "Segoe UI", system-ui, …`
- `--font-sans`: `"Segoe UI Variable Text", "Segoe UI Variable", "Segoe UI", system-ui, …`
- `--font-mono`: `"Cascadia Mono", "Cascadia Code", Consolas, "SFMono-Regular", Menlo, monospace`

| Роль | Размер | Вес | Трекинг / line-height | Шрифт | Где |
|---|---|---|---|---|---|
| H1 страницы | 26px (≤1080px — 24px) | 640 | `-0.02em` / 1.15 | display | `.page-header__title` — чистая строка, без маркера |
| H1 крупных центровых карточек | 22px | 640 | `-0.02em` / 1.2 | display | `.provider-gate__title`, `.crash-screen__title` |
| H2 — имя пакета в деталях | 24px (≤1080px — 22px) | 640 | `-0.022em` / 1.18 | display | `.details-header__name` |
| H2 — заголовки карточек | 16–18px | 630–640 | `-0.012…-0.018em` / 1.25 | display | `.settings-card__title` (16), `.provider-card-lg__name` (18), `.modal__title` (18) |
| Section title | 15px | 600 | `-0.01em` / 1.35 | sans | `.section-title` (заголовки секций/панелей) |
| H3 — компактные заголовки | 13.5–15px | 600–640 | `-0.01em` / 1.35 | sans/display | `.batch-card__title`, `.job-card__title`, `.empty-state__title`, `.source-row__name` |
| Body | 13–13.5px | 400–550 | обычный / 1.45–1.65 | sans | описания, формы, кнопки, строки |
| Subtitle / meta | 13px / 12px | 400 | 1.45–1.55 | sans | `.page-header__subtitle` (без отступа слева), подписи, метаданные |
| Подписи секций/полей/колонок | 11–12.5px | 500–600 | обычный, normal case | sans | `.details-section__title` (12/600, secondary), `.details-meta dt`, `.pkg-list__head` (11.5/600), `.field__label`, `.history__filter .field__label`, `.discover-source-filter .field__label`, `.toolbar__count`, `.discover-status__count`, `.history__count`, `.sources-panel__provider`, `.updates-toolbar__selected`, `.log-panel__title`, `.boot-screen__hint` |
| Button label | 13px (sm — 12.5px) | 600 | `-0.005em` | sans | `.btn` |
| Badge | 11px (md — 11.5px) | 550 | normal case | sans | `.badge` |
| Technical / mono | 10.5–11.5px | 400–600 | обычный / 1.45–1.65 | mono | ID пакетов, версии, байты, время/даты, хэши, пути, коды ошибок в «Технических подробностях», `.code-chip`, логи, чипы версий |
| Log | 11.5px | 400 | 1.65 | mono | `.log-panel__pre` |

Правила:

- Заголовок страницы — единственный 26px акцент на экране; не дублируйте его вес в карточках.
- **Никакого `text-transform: uppercase` и разрядки** у бейджей, подписей, колонок, вкладок,
  статусов, мета-строк и tagline. Всё это — обычный UI-шрифт, normal case. Mono-uppercase
  «кикеры» запрещены.
- Подписи полей/колонок — `--text-secondary` / `--text-muted`, вес 500–600, 11–12.5px.
- Технические данные (ID, версии, время, байты, коды) — `--font-mono`; человеческие имена
  (пакеты, издатели, источники, статусы, описания) — sans/display.
- Длинные имена пакетов переносятся (`overflow-wrap: anywhere`), а не обрезаются.

---

## 4. Пространство, форма, тени, движение

### 4.1. Сетка и ритм

- Базовый шаг — 4px; типовые отступы: 6 / 8 / 10 / 12 / 14 / 16 / 18 / 20 / 22 / 24 / 28 / 32px.
- `.page`: padding `28px 32px 36px`, gap 18px, max-width 1480px. На ≤1080px — `22px 22px 30px`, gap 16px.
- Сайдбар: 236px (≤1080px — 224px), padding `18px 12px 12px`; brand-блок — `2px 8px 16px`.
- Карточки: padding 20–22px (`.details-pane` 22/24, `.settings-card` 20/22, `.provider-card-lg` 20/22).
- Строки списков: 12–14px по вертикали, 16–20px по горизонтали.

### 4.2. Радиусы

`--radius-sm: 8px` (кнопки, поля, select, sm-кнопки, строки списков, чипы) ·
`--radius-md: 12px` (карточки, панели, вложенные блоки, `.job-details`, `.provider-gate__reason`) ·
`--radius-lg: 12px` (карточки: `.card`, `.job-card`, `.batch-card`, `.provider-card-lg`,
`.discover-results`) · `--radius-xl: 14px` (модалки, центровые карточки онбординга/краша) ·
`--radius-pill: 999px` (трек прогресса, переключатель).
Точечные значения: тосты — 10px, JobDock — 12px, лог-панель — 10px, бейджи/счётчики — 6px,
`.brand-mark` — `22.5%` (пропорционально скруглению иконки), статус-чипы в футере сайдбара —
10px. Пилюльность сведена к минимуму: счётчики навигации и вкладок — небольшие
прямоугольники 6px, а не капсулы.

### 4.3. Тени

- Light: `--shadow-sm: 0 1px 2px rgba(20,18,12,.05)` (карточки, `--card-shadow`);
  `--shadow-md: 0 4px 12px rgba(20,18,12,.07), 0 1px 2px rgba(20,18,12,.04)` (тосты, JobDock,
  экран краша); `--shadow-lg: 0 14px 36px rgba(20,18,12,.16), 0 2px 6px rgba(20,18,12,.06)`
  (модалки).
- Dark: карточки без тени (`--card-shadow: none`) и держатся на hairline и разнице
  поверхностей; `--shadow-md`/`--shadow-lg` — мягкие тёмные, без glow.
- Свечения (`box-shadow` с лаймовым ореолом) не используются нигде; у `.brand-mark` —
  только тонкий контур + лёгкая тень (`--brand-shadow`).

### 4.4. Движение

- `--ease: cubic-bezier(.2,.8,.2,1)`; `--transition-fast: 140ms var(--ease)`;
  `--transition-base: 180ms var(--ease)`.
- Hover/active: фон, рамка, цвет; active кнопок — `translateY(0.5px)`; progress — 220ms;
  модалка — `modal-in` 200ms; overlay — `fade-in` 160ms; тост — `toast-in` 220ms.
- Спиннер — 0.7s linear; skeleton shimmer — 1.6s; indeterminate progress — 1.25s.
- `prefers-reduced-motion: reduce`: анимации и переходы гасятся до 0.001ms, спиннер
  останавливается (opacity .7), indeterminate-полоса фиксируется на всю ширину.

### 4.5. Фон и слои

- `.app-shell`, `.boot-screen`, `.crash-screen`, `html`, `body` — **плоский** `--bg-app`.
  Никакой точечной сетки, радиального свечения, градиентов или «стекла» на фоне.
- Контент-панели непрозрачные (`--bg-surface`); сайдбар непрозрачный (`--bg-sidebar`), с
  hairline справа. Лёгкий `backdrop-filter` остался только у overlay модалки (blur 6px) и
  JobDock (blur 10px).
- Слои: контент → JobDock (absolute, z 45) → модалка (z 100) → тосты (z 200).
  При открытом JobDock тосты поднимаются на 94px, чтобы не перекрывать полосу.

### 4.6. Скроллбары и выделение

- Тонкие 8px, трек прозрачный, thumb `--border-strong` (2px прозрачный бортик, скругление
  pill), hover — `--text-muted`. `.content` резервирует жёлоб (`scrollbar-gutter: stable`).
  Навигация сайдбара скроллится при нехватке высоты со скрытым тонким scrollbar.
- `::selection { background: var(--highlight); color: var(--signal-ink); }` — лайм + чернила
  в обеих темах.

---

## 5. Компоненты

### 5.1. BrandMark

- Inline-SVG-марка (без внешних ассетов) — уменьшенная копия иконки приложения:
  - плитка `#C8F05A` с лёгким градиентом `#D2F46A → #C8F05A → #BBE349` (160deg),
    `border-radius: 22.5%`, тень `var(--brand-shadow)` (тонкий тёмный контур + лёгкая тень,
    без inset-бликов и свечения);
  - изометрический куб-посылка: верхняя грань `#0B0C0E` (`.brand-mark__top`), левая
    `#141619` (`.brand-mark__left`), правая `#08090B` (`.brand-mark__right`), viewBox 32×32;
    грани слегка утоплены к центроидам, поэтому сквозь швы видна лаймовая плитка (швы
    читаются на 16–24px). Без букв и точек.
- В сайдбаре: 32px; на boot-экранах — 46px (радиусы пропорциональны).
- Рядом: `win-package-hub` — display 15px/650, `-0.015em`, `white-space: nowrap`; tagline
  (`app.tagline`) — sans 11.5px/500, `--text-muted`, normal case. RU: «менеджер пакетов»,
  EN: «package manager».

### 5.1.1. Иконка приложения и трея

- `apps/desktop/src-tauri/icons/icon.ico` — мультиразмерная иконка (16, 20, 24, 32, 40, 48,
  64, 128, 256 px; PNG-кадры внутри ICO), генерируется скриптом `scripts/gen-icons.ps1`.
- Мотив SIGNAL: **лаймовая плитка + чёрный куб-посылка**. Плитка — скруглённый квадрат с
  лёгким градиентом `#D2F46A → #BBE349` и тонкой тёмной полупрозрачной рамкой (без свечения).
  Куб — изометрический: верх `#0B0C0E`, левая грань `#141619`, правая `#08090B`; швы между
  гранями — цвет плитки (лайм). Геометрия граней совпадает с `.brand-mark` (viewBox 32×32):
  top `(16,4.9) (26.3,10) (16,15.2) (5.7,10)`,
  left `(5.4,10.47) (15.7,15.67) (15.7,26.73) (5.4,21.63)`,
  right `(16.3,15.67) (26.6,10.47) (26.6,21.63) (16.3,26.73)`.
- Скрипт сохраняет `icons/icon.png` (512), `icons/32x32.png`, `icons/128x128.png` и превью
  `docs/screenshots/10-app-icon.png` (подписи: «parcel cube», «lime #C8F05A / black #0B0C0E»).
  Та же иконка встроена в ресурсы `win-package-hub.exe` (Tauri) и
  `win-package-hub-helper.exe` (`apps/elevated-helper/helper.rc`, `build.rs` следит за
  `icon.ico`).
- Tauri использует `icons/icon.ico` для окна и трея (`default_window_icon()`).

### 5.2. Sidebar и навигация

- Контейнер: `--bg-sidebar`, hairline справа, вертикальная flex-колонка, `overflow: hidden`.
  Секционный лейбл «Рабочее пространство» удалён — сразу после brand-блока идёт навигация.
- **Футер всегда видим.** `.sidebar__nav` (основной список) — `flex: 0 1 auto; min-height: 0;
  overflow-y: auto` (скрытый тонкий scrollbar, `overscroll-behavior: contain`);
  `.sidebar__spacer { flex: 1 1 auto; min-height: 12px }`; `.sidebar__footer { flex: 0 0 auto }`.
  При нехватке высоты (например, 1000×560) скроллится только список навигации; helper-строка,
  карточка провайдера и «Настройки» остаются на месте.
- `.nav-item`: высота 36px, радиус 8px, padding `0 10px 0 12px`, gap 10px, иконка 18px,
  sans 13px/500, `--text-secondary`; hover — `--bg-surface-hover` + `--text`.
- `.nav-item.is-active`: фон `--sidebar-active-bg` (light — светлая карточка, dark — чуть
  светлее фон), hairline `--sidebar-active-border`, primary-текст, вес 600; иконка —
  `currentColor` (не лаймовая). **Лаймовая полоса слева (`::before`) удалена.**
- Бейджи: sans 11px/600, радиус 6px, высота 18px, `min-width: 20px`, normal case.
  «Обновления» — `--accent-soft` + `--accent-soft-border` + `--text`; «Активные задачи» —
  `--warning-bg` / `--warning` / `--warning-border`.
- Footer: `.helper-indicator` и `.provider-card` — компактные статус-чипы: фон
  `--bg-surface-2`, hairline `--border`, радиус 10px, padding 8×10px, без тени; имя
  12.5px/600, мета — sans 11.5px `--text-muted`; hover — `--bg-surface-hover` +
  `--border-strong`. «Настройки» — обычный `.nav-item`, отделён hairline сверху.
- Helper-строка и карточка провайдера показывают только человеческие статусы/подсказки:
  без PID, версий helper/winget, `helper_*`-кодов и диагностических `details`.

### 5.3. PageHeader

- Flex-строка: слева заголовок + подзаголовок, справа `.page-header__actions` (gap 8px,
  перенос). Выравнивание по центру блока заголовка.
- `.page-header__title`: display 26/640/`-0.02em`/1.15; **без декоративного маркера** — чистая
  типографика. На ≤1080px — 24px.
- `.page-header__subtitle`: 13px, `--text-secondary`, `margin-top: 4px`, без отступа слева.
  Никаких подложек и полос под шапкой.

### 5.4. Кнопки

| Вариант | Фон | Текст | Рамка | Hover |
|---|---|---|---|---|
| `primary` | `--accent` | `--accent-contrast` | прозрачная | `--accent-hover` |
| `secondary` | `--bg-surface` | `--text` | `--border-strong` | `--bg-surface-hover` |
| `ghost` | прозрачный | `--text-secondary` | прозрачная | `--bg-surface-hover`, `--text` |
| `danger-ghost` | `--danger-bg` | `--danger` | `--danger-border` | `--danger-solid` + `--on-danger` |
| `danger` | `--danger-solid` | `--on-danger` | прозрачная | `--danger-solid-hover` |

- Размеры: md — высота 36px, padding `0 14px`, радиус 8px, sans 13px/600/`-0.005em`,
  gap 7px; sm — высота 30px, padding `0 10px`, радиус 8px, 12.5px, gap 5px.
- Active: `translateY(0.5px)`. Disabled: `opacity: .5`, `cursor: not-allowed`.
- Focus-visible: `outline: 2px solid var(--focus-ring); outline-offset: 2px` — не убирать.
- Icon-button: `.btn--icon` 34×36px, радиус 8px; `.icon-btn` 32×32px, радиус 8px,
  прозрачный, muted → hover `--bg-surface-hover` / `--text`. В шапке модалки `.icon-btn` —
  квадратная 32px кнопка радиуса 8px с hairline и `--bg-surface-2`.
- Спиннер внутри primary/danger-кнопки перекрашивается в контрастный цвет кнопки
  (через `color-mix`), чтобы кольцо было видно на лайме/чернилах/коре.

### 5.5. Поля, селекты, переключатели, чекбоксы

- `.input`, `.select`: высота 38px, радиус 8px, padding `0 12px`, фон `--bg-surface-2`,
  hairline `--border`, sans 13px; placeholder `--text-muted`.
- Hover (без фокуса): `border-color: --border-strong`. Focus-visible: `outline: none`,
  `border-color: --accent`, `box-shadow: 0 0 0 3px var(--focus-soft)`, фон `--bg-surface`.
- `.select` — `appearance: none`, шеврон 15px справа (`--text-muted`), padding справа 32px.
- Поиск в Discover — «командное поле»: высота 42px, радиус 8px, фон `--bg-surface`,
  рамка `--border-strong` (hover — `--text-muted`), иконка лупы 16px слева (13px), при
  фокусе — `--accent` + кольцо `--focus-soft`. Кнопка «Найти» рядом — высота 42px, радиус 8px.
- Поля с иконкой: `padding-left: 36px`; иконка `--text-muted`, при `:focus-within` —
  `--accent`. Ошибка: рамка `--danger`, кольцо `--danger-bg`.
- `.switch`: 40×24px, pill, трек `--switch-off` / `--border-strong`, бегунок 18px
  (`--switch-knob`), checked — трек `--accent`, бегунок `--switch-knob-checked`,
  `translateX(16px)`. В light checked — чернила + светлый бегунок, в dark — лайм + тёмный.
- `.checkbox`: кастомный нативный input 17×17px, радиус 5px, рамка 1.5px `--border-strong`,
  фон `--bg-surface-2`; checked — `--accent` + галочка `--accent-contrast`; focus-visible —
  outline 2px `--focus-ring`, offset 2px.
- `.field`: gap 6px; label 12.5px/600 `--text-secondary` (normal case); hint 12px
  `--text-muted`; error 12px/500 `--danger`.

### 5.6. Карточки и панели

- `.card`: плоская `--bg-surface`, hairline `--border`, радиус 12px,
  `box-shadow: var(--card-shadow)` (light — едва заметная sm, dark — none). Внутренние
  отступы 20–22px (`.card-pad: 22px`).
- Карточки со списками/таблицами обрезают содержимое по радиусу (`overflow: hidden`), кроме
  скроллящихся `.discover-results` и `.discover-details`.
- Интерактивные строки/карточки: hover — `--bg-surface-2` или `--bg-surface-hover` +
  `--border-strong`; transition 140ms.

### 5.7. Списки, таблицы, строки

- Контейнер — одна `.card`-панель; строки прозрачные, разделены hairline `--border`,
  padding 12–14px × 16–20px; hover — `--bg-surface-2`.
- Заголовки колонок (`.pkg-list__head`) — sans 11.5px/600, normal case, `--text-muted`,
  высота 40px, без фоновой плашки.
- Выбранная строка (`is-selected`): мягкая подложка `--bg-surface-2` + hairline
  `--border-strong` (`.result-row`), без inset-полос и ярких акцентов. Раскрытая строка
  истории — фон `--bg-surface-2`.
- Имя пакета — 13.5px/600, `-0.008em`; вторичная строка — 11–12px `--text-muted`; ID —
  mono 11px; версия — mono 11.5px `--text-secondary`.
- Discover: `.result-row` — радиус 8px, gap 12px, padding 11×12px; `.monogram` — нейтральная
  плитка 36px (md 40, lg 56) с hairline, фон `--bg-surface-2`, display 14–22px/650; в
  выбранной строке — рамка `--border-strong`.
- Installed: сетка `minmax(0,1fr) 104px 104px 204px`, gap 14px, padding 0 20px; ≤1080px —
  `86px 88px 184px`, gap 10px, padding 16px.
- Updates: сетка `minmax(0,1fr) 226px 104px 112px`, gap 14px, padding 14×20px; ≤1080px —
  `190px 88px 96px`, gap 10px, padding 13×16px. Версии — mono 11.5px; доступная версия —
  `--accent`/650; `is-unknown` — sans 12px muted.
- Sources: `.sources-items` — вложенная панель с рамкой и радиусом 12px; `.source-row` —
  прозрачная, flex space-between, padding 12×16px, hover `--bg-surface-2`; имя источника —
  sans 13.5px/600, под ним человеческое описание (`.source-row__desc`, 12.5px muted):
  `msstore` → «Магазин Microsoft Store», `winget` → «Основной каталог winget»,
  `winget-font` → «Каталог шрифтов winget», иначе «Источник пакетов». Сырые поля (id, type,
  argument) не показываются; `explicit` — бейдж «Пользовательский».
- Тулбары (`.toolbar`): поиск `flex: 0 1 360px` (≤1080px — 332px), switch 12.5px, счётчик
  справа — sans 12px `--text-muted` (normal case).

### 5.8. Бейджи, точки, code-chip

- `.badge`: sans 11px/550 (md — 11.5px), normal case, padding `2px 7px` (md `3px 9px`),
  радиус 6px, gap 4px, иконка 12px. Тона: `neutral`, `accent` (`--accent-soft` +
  `--accent-soft-border` + `--accent`), `info`, `success` (в т.ч. «Установлено»), `warning`
  («Есть обновление»), `danger` — каждый на своей мягкой паре. Без капса и разрядки.
- `.status-dot`: 8px круг, цвет статуса; `.status-dot--pulse` — плавная пульсация (в
  reduced-motion отключена).
- `.code-chip`: mono 11px, радиус 6px, фон `--bg-surface-2`, рамка `--border`, текст
  `--text-secondary`, padding 1×6px. Используется только для технических значений.

### 5.9. Модалки

- `.modal-overlay`: `--overlay` + `backdrop-filter: blur(6px)`, fade-in 160ms.
- `.modal`: `--bg-elevated`, hairline `--border`, радиус 14px, `--shadow-lg`, ширина
  `min(600px, 100%)` (sm — `min(460px, 100%)`), `max-height: calc(100vh - 48px)`,
  `modal-in` 200ms. Внутри: header (22/24px), body (24px по бокам), footer.
- Заголовок — display 18px/650/`-0.015em`; крестик — `.icon-btn` 32px, радиус 8px.
- Footer: `--bg-surface-2`, hairline сверху, padding 14×24px, кнопки справа.
- `.modal-package`: `--bg-surface-2`, hairline, радиус 12px, padding 12×14px; имя 14px/650,
  мета — mono 11px muted; monogram 40px.
- `.modal-facts`: панель `--bg-surface-2`, радиус 12px; dt 12px sans muted, dd — mono 11.5px.
- `.form-grid`: 2 колонки, gap 14×16px; `.form-checks`: gap 12px + hairline сверху.
- `.modal__lead` 15px/600; `.modal__hint` 12.5px muted/1.55.

### 5.10. Тосты

- `.toast`: «чернильная» карточка в обеих темах (`--toast-bg`: light `#141517`,
  dark `#1A1D21`), текст `--toast-text`, вторичный `--toast-muted`, hairline `--toast-border`,
  радиус 10px, `--shadow-md`, padding `12px 10px 12px 14px`, gap 10px, `toast-in` 220ms.
- Слева — только иконка цвета типа (`--toast-success/warning/danger/info`); цветная полоса
  `::before` удалена. Крестик 26px, hover `--toast-hover`.
- Заголовок 13px/600; описание 12px/1.5. **Тосты ошибок — только человеческий текст:**
  локализованный заголовок + подсказка, без `Код: <code>` и сырых диагностических сообщений.
- Стек — `right: 20px; bottom: 20px`, ширина `min(392px, calc(100vw - 40px))`; при открытом
  JobDock — `bottom: 94px`.

### 5.11. JobDock

- Плавающая нижняя командная полоса по центру `.main-column`: `position: absolute; left: 50%;
  bottom: 18px; transform: translateX(-50%); width: min(720px, calc(100% - 40px)); z-index: 45`.
- Фон `--dock-bg` + `backdrop-filter: blur(10px)`, рамка `--border`, радиус 12px,
  `--shadow-md`, padding `10px 12px 10px 16px`, gap 14px.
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

- Баннеры (`.provider-banner`, `.helper-lost-banner`, `.resync-bar`, `.job-uac-note`,
  `.error-state`, `.job-error`) — плоские hairline-карточки радиуса 12px на тонированной
  подложке статуса, с цветной иконкой. Цветные полосы 3px слева (`::before`) удалены.
  Текст 12.5–13px, secondary; заголовок 13px/650. Верхние баннеры (`resync`, `helper-lost`,
  `provider-banner`) — плавающие карточки с внешним отступом 14–16px / 22–32px.
- `.error-state`: danger-bg, danger-border, иконка `--danger`, кнопка «Повторить» secondary
  sm. Сырой код и диагностическое сообщение — в свёрнутом `<details class="tech-details">`
  «Технические подробности» (mono); в основном блоке — только человеческий заголовок и
  подсказка.
- `.job-error`: то же для ошибок задач; у failed-задач — свёрнутый блок «Технические
  подробности» с кодом ошибки, диагностическим сообщением и `details` (mono). У
  interrupted-задач блок остаётся человеческим (без кода).
- `.tech-details`: `summary` — sans 12px muted; тело — вложенная панель `--bg-surface-2`
  радиуса 8px, mono 11px; подписи строк — sans 11.5px muted.
- `.empty-state`: по центру, padding 46×24px (compact — 26×16px), иконка-плитка 52px (compact
  42px) радиуса 12px (10px) на `--bg-surface-2`, заголовок display 15/640, описание 12.5px
  muted, действие — кнопка. В `.discover-results` пустое состояние центрируется по высоте.

### 5.14. Табы, лог, история

- `.tabs`: gap 22px, hairline снизу; вкладка — sans 13px/550, padding 10×2px, нижняя
  граница 2px прозрачная; активная — `--text`/600 + граница `--accent`; hover без фона.
  Счётчик — sans 11px/600, радиус 6px, `--bg-surface-2` + hairline; активный — тот же
  нейтральный вид с `--text` (без лаймовой заливки).
- `.log-panel`: всегда тёмная (`--log-bg` / `--log-text`), радиус 10px; шапка с sans
  12px/600 заголовком «Лог задачи»; ghost-кнопки 26px; `<pre>` mono 11.5px/1.65,
  `max-height: 280px`; `:focus-visible` — лаймовый outline внутри; примечание 11px
  `--log-muted`.
- История: фильтры — отдельная `.card`-панель (padding 14×18px), подписи полей — sans 12px
  normal case; строки `.history-row` — прозрачные, summary 13×18px, hover `--bg-surface-2`;
  раскрытая — summary и детали на `--bg-surface-2`, детали с hairline сверху, padding
  `12px 18px 18px 62px`. В раскрытой строке показываются только человеческие поля: статус,
  время начала, длительность (`.job-details`, dd sans для статуса и mono для времени),
  результат/версия/перезагрузка (`.job-outcome`), человеческое описание ошибки
  (`.job-error`). ID задачи, провайдер, источники и ревизия не показываются.
- Кнопка журнала в истории — только у неуспешных задач (failed / cancelled / interrupted),
  нейтральная подпись «Показать журнал» / «Скрыть журнал»; у succeeded журнал скрыт.
  В `JobCard` кнопка «Лог» / «Скрыть» компактная, secondary, и тоже только у неуспешных
  задач (включая активные).
- Активность: `.activity-panel` gap 18px, `.activity-list` gap 12px; `.batch-card` — card
  радиуса 12px, padding 18×20px, иконка 36px в нейтральной плитке; `.job-card` — радиус 12px,
  padding 16×18px, активная — рамка `--border-strong` (без цветной полосы `::before`);
  вложенная — `--bg-surface-2`, радиус 12px, padding 14×16px.

### 5.15. Sources, Settings, ProviderGate

- **Sources.** Без информационного баннера-роадмапа, без сетки «Возможности провайдера» и
  без строки «CLI доступен». `.provider-card-lg` — card-панель радиуса 12px, padding 20×22px,
  имя display 18/640, мета «версия X» sans 12px muted, статус-бейдж md, кнопка «Проверить
  состояние». Для degraded/unavailable — `.provider-status-box` (warning/danger-тон,
  радиус 12px) с человеческим описанием причины (`.provider-status-box__title`) и
  подсказкой (`.provider-status-box__hint`), без сырых кодов и `details`.
- `.helper-card` — та же card-панель: человеческий статус-бейдж («Помощник не запущен»,
  «Запуск помощника…», «Помощник готов», «Помощник недоступен»), пояснение/подсказка
  (`helper.activeHint`, `helper.inactiveHint`, `helper.startingHint`, `describeHelperCode`)
  и кнопки «Остановить» / «Перезапустить» (для active/unavailable; в остальных состояниях
  disabled). PID, версии helper/winget, код `helper_*` и диагностическое сообщение не
  показываются.
- **Settings.** Только две секции + компактный блок «О программе»: «Установка по умолчанию»
  (область, режим, согласия пакетов/источников, пропуск зависимостей) и «Интерфейс» (тема,
  язык, сворачивание в трей, уведомления). Секции «Диагностика», «История и логи»
  (retention/log retention/max entries) и «Дополнительно» (уровень логирования) удалены из
  UI; скрытые поля DTO при сохранении отправляются без изменений из текущего snapshot.
  «О программе» — название `win-package-hub` и версия `0.1.0` (без путей и диагностики).
  `.settings-card` — card-панель padding 20×22px, gap 14px, заголовок display 16/630;
  сетка 2 колонки gap 16×20px; `.settings-switches` — строки с hairline сверху
  (padding 12px 0), label 13/550, desc 12px muted; `.settings-footer` — панель радиуса 12px,
  padding 12×14×12×18px, статус 12px warning, кнопки справа.
- **ProviderGate.** Центровая карточка радиуса 14px, padding 30×32px, иконка 62px в плитке
  радиуса 12px, заголовок display 22/640, hint 13px/1.6 secondary. Для unavailable —
  человеческая причина и подсказка в `.provider-gate__reason` (панель `--bg-surface-2`,
  радиус 12px) + кнопка «Проверить снова»; для degraded — warning-баннер с человеческим
  описанием и подсказкой + «Проверить снова». Сырые `reason`/`details`, id провайдера и
  env-переменные (например, `WPH_FAKE_PROVIDER`) в UI не показываются.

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
- **Плотность.** Подписи не уменьшаются ниже 11px; основной текст — 13–13.5px.
  Интерактивные зоны — не меньше 30–32px по короткой стороне (sm-кнопки/иконки — 30–34px).

---

## 7. Do / Don't

**Do**

- Начинайте новый экран с `.page` → `PageHeader` → `.card`-панели; внутри — строки с
  hairline-разделителями.
- Для секций используйте `.section-title` (sans 15/600) и `.details-section__title`
  (sans 12/600 secondary); подписи полей — sans 12px, normal case.
- Для интерактивного выбора — `--bg-surface-2` + hairline `--border-strong`; для hover —
  `--bg-surface-2` / `--bg-surface-hover`.
- Для статусов — готовые пары `--<tone>`, `--<tone>-bg`, `--<tone>-border` и `<Badge tone>`.
- Для ошибок — человеческий заголовок/подсказка на первом плане; сырой код/диагностика —
  только в свёрнутом `.tech-details` у failed-задачи.
- Новые цвета добавляйте в `tokens.css` в обе темы (или в общий блок, если токен темы не
  зависит), затем используйте через `var(--…)`.
- Для новых состояний загрузки — `Skeleton` / `SkeletonList` / `Spinner`, ошибок — `ErrorState`,
  пустоты — `EmptyState`; не изобретайте собственные заглушки.

**Don't**

- Не возвращать точечную сетку, радиальное свечение, декоративные маркеры заголовков,
  mono-uppercase «кикеры», лаймовые полосы у активных пунктов и свечения/glow-тени.
- Не использовать лайм как текст на светлом фоне и как большой фон под текстом (кроме
  плитки бренда, прогресса, `::selection` и primary-кнопок в dark с `--accent-contrast`).
- Не показывать в основном UI сырые коды ошибок, `reason`/`details`, PID, версии helper,
  диагностику, пути к логам, ревизии, ID задач и env-переменные.
- Не добавлять фиолетовые/синие градиенты, неоновые тени, glassmorphism на контент-панели,
  несколько цветных акцентов одновременно.
- Не оборачивать каждую строку списка в отдельную тяжёлую карточку с тенью — это ломает
  «ledger»-характер.
- Не хардкодить HEX/rgba в компонентах и новых правилах `design-code.css` (исключения —
  фирменная плитка/куб бренда и уже вынесенные в токены производные: overlay, dock, toast,
  тени).
- Не заменять `:focus-visible` на `outline: none`; не уменьшать подписи ниже 11px.
- Не переименовывать классы, используемые тестами и QA-скриптами (`pkg-row`, `result-row`,
  `update-row`, `history-row`, `discover-status`, `discover-results`, `discover-details`,
  `details-meta`, `provider-card`, `content`, `page-header`, `job-card`, `toast`, `log-panel`
  и т.д.).
- Не подключать внешние шрифты, CDN, скрипты и картинки — CSP жёсткий.

---

## 8. Карта реализации

| Слой | Файл | Что содержит |
|---|---|---|
| Токены | `apps/desktop/src/styles/tokens.css` | SIGNAL 1.1: плоские палитры Paper/Ink, статусы, мягкие тени, радиусы 8/12/12/14, шрифты, `--ease`/transition, `--highlight`, `--sidebar-active-*` (без bar), `--brand-shadow`, `--toast-*`, `--dock-bg`, `--log-*`, `--switch-*`. Токены `--dot`/`--glow`/`--sidebar-active-bar`/`--brand-signal` удалены. |
| Базовые стили | `apps/desktop/src/styles/app.css` | Исходная структурная вёрстка и keyframes; не переписывался, служит фундаментом. |
| Дизайн-код | `apps/desktop/src/styles/design-code.css` | Слой SIGNAL 1.1 после `app.css`: плоский фон, сайдбар с закреплённым футером, чистая типографика, кнопки/поля/бейджи, модалки, тосты, JobDock, все страницы, `.tech-details`, адаптив ≤1080px, reduced-motion. Подключён в `src/main.tsx` после `app.css`. |
| Каркас | `src/app/AppLayout.tsx`, `src/app/HelperIndicator.tsx` | Сайдбар без секционного лейбла; helper-индикатор и tooltip провайдера — только человеческие статусы/подсказки. |
| Бренд | `src/app/BrandMark.tsx` | Inline-SVG: лаймовая плитка + чёрный изометрический куб (top/left/right = `#0B0C0E` / `#141619` / `#08090B`). |
| Иконка | `scripts/gen-icons.ps1`, `apps/desktop/src-tauri/icons/icon.ico` | Та же лаймовая плитка (`#D2F46A → #BBE349`) с чёрным кубом и лаймовыми швами; мультиразмерный ICO + PNG-превью `docs/screenshots/10-app-icon.png`. |
| Копирайт | `src/lib/i18n.ts` | `app.tagline`: «менеджер пакетов» / «package manager». Удалены ключи `nav.workspace`, диагностики, истории/логов, уровня логирования, возможностей провайдера и env-подсказок. |
| Страницы | `src/features/**`, `src/app/**`, `src/components/**` | Человеко-ориентированные Sources/Settings/ProviderGate, «Технические подробности» в `ErrorState` и `JobErrorBlock`, человеческая история (`HistoryList`, `JobDetails`, `JobOutcome`), тосты без кодов. |
| Тесты | `src/**/*.test.tsx` | Обновлены ожидания для нового UI (бренд, сайдбар, человеческие подсказки, отсутствие dev-полей, лог только у неуспешных задач). |
| Документ | `docs/design-code.md` | Этот файл. |
| Скриншоты | `docs/screenshots/01-discover.png` … `10-app-icon.png`, `11-sidebar-compact.png` | Актуальные снимки тёмной и светлой тем, превью иконки и доказательство фикса сайдбара на 1000×560. |

### Как продолжать

1. Новый элемент — сначала токены (если нужны) в `tokens.css` в обе темы, затем правило в
   `design-code.css` в соответствующей секции (нумерация секций в шапке файла).
2. Для новой страницы используйте `.page`, `PageHeader`, `.card`, `.toolbar`, `EmptyState`,
   `ErrorState`, `SkeletonList`, `Badge`, `Button` — они уже приведены к SIGNAL 1.1.
3. Проверка после изменений: `npm run typecheck`, `npm run lint`, `npm run test -- --run`,
   `npm run build`; визуально — `npm run tauri -- build --debug --no-bundle`, запуск с
   временным `WPH_DATA_DIR` и CDP-скриншоты в обеих темах на 1280×820, 1000×680 и 1000×560.
4. Не забывайте про `prefers-reduced-motion` и `:focus-visible` для любых новых интерактивных
   элементов.
