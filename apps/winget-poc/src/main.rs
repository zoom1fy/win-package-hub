//! `winget-poc` — thin CLI over the winget COM client in `wingui-winget` (reads + mutations).

mod mutation_cli;
mod render;

use std::env;
use std::fmt;
use std::process::ExitCode;
use wingui_winget::{MutationStatus, WingetClient, WingetError};

const DEFAULT_SEARCH_LIMIT: u32 = 20;
const DEFAULT_INSTALLED_LIMIT: u32 = 50;
const CP_UTF8: u32 = 65001;

#[link(name = "kernel32")]
extern "system" {
    fn SetConsoleOutputCP(code_page: u32) -> i32;
    fn SetConsoleCP(code_page: u32) -> i32;
}

/// Switches the attached console to UTF-8 so Cyrillic and other non-ASCII names render
/// correctly. Redirected output is UTF-8 regardless.
fn enable_utf8_console() {
    unsafe {
        SetConsoleOutputCP(CP_UTF8);
        SetConsoleCP(CP_UTF8);
    }
}

pub(crate) enum CliError {
    Usage(String),
    Winget(WingetError),
    Outcome(MutationStatus),
}

impl From<WingetError> for CliError {
    fn from(error: WingetError) -> Self {
        Self::Winget(error)
    }
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Usage(message) => f.write_str(message),
            Self::Winget(error) => write!(f, "{error}"),
            Self::Outcome(status) => write!(f, "{status}"),
        }
    }
}

fn main() -> ExitCode {
    enable_utf8_console();
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(CliError::Usage(message)) => {
            eprintln!("ошибка: {message}");
            eprintln!();
            eprint!("{USAGE}");
            ExitCode::from(2)
        }
        Err(CliError::Winget(error)) => {
            eprintln!("ошибка: {error}");
            ExitCode::FAILURE
        }
        Err(CliError::Outcome(status)) => {
            if status.is_cancelled() {
                eprintln!("операция отменена");
                ExitCode::from(3)
            } else {
                eprintln!("операция завершилась со статусом {status}");
                ExitCode::FAILURE
            }
        }
    }
}

const USAGE: &str = "\
winget-poc — проверка COM API winget (чтение и мутации)

Использование:
  winget-poc version
  winget-poc sources
  winget-poc search <запрос> [--limit N]
  winget-poc installed [--limit N]
  winget-poc upgrades
  winget-poc install <id> [--source S] [--version V] [--scope user|machine|any]
                     [--interactive|--silent|--default] [--accept-agreements]
                     [--location PATH] [--skip-dependencies]
                     [--cancel-after-ms N] [--log PATH] [--probe-reads N]
  winget-poc uninstall <id> [--source S] [--scope user|machine|any]
                       [--interactive|--silent|--default]
                       [--cancel-after-ms N] [--log PATH] [--probe-reads N]
  winget-poc upgrade <id> [--source S] [--version V] [--scope user|machine|any]
                     [--interactive|--silent|--default] [--accept-agreements]
                     [--location PATH] [--skip-dependencies]
                     [--cancel-after-ms N] [--log PATH] [--probe-reads N]

Параметры:
  --limit N   максимум результатов; 0 — без ограничения
              (по умолчанию: search — 20, installed — 50)
  -h, --help  показать эту справку

Коды выхода для мутаций: 0 — Success, 3 — Cancelled, 1 — иной статус/ошибка, 2 — ошибка аргументов.
";

fn print_usage() {
    print!("{USAGE}");
}

fn run() -> Result<(), CliError> {
    let args: Vec<String> = env::args().skip(1).collect();
    let Some(command) = args.first() else {
        return Err(CliError::Usage("не указана подкоманда".to_owned()));
    };
    let rest = &args[1..];

    match command.as_str() {
        "-h" | "--help" | "help" => {
            print_usage();
            Ok(())
        }
        "version" => {
            reject_extra_args(rest, "version")?;
            let client = WingetClient::new()?;
            let version = client.version()?;
            println!("Версия winget (COM): {}", render::clean(&version));
            Ok(())
        }
        "sources" => {
            reject_extra_args(rest, "sources")?;
            cmd_sources()
        }
        "search" => {
            let (positional, limit) = parse_args(rest, DEFAULT_SEARCH_LIMIT)?;
            if positional.len() != 1 {
                return Err(CliError::Usage(
                    "search требует ровно один запрос: winget-poc search <запрос> [--limit N]"
                        .to_owned(),
                ));
            }
            cmd_search(&positional[0], limit)
        }
        "installed" => {
            let (positional, limit) = parse_args(rest, DEFAULT_INSTALLED_LIMIT)?;
            if !positional.is_empty() {
                return Err(CliError::Usage(
                    "installed не принимает позиционных аргументов: winget-poc installed [--limit N]"
                        .to_owned(),
                ));
            }
            cmd_installed(limit)
        }
        "upgrades" => {
            reject_extra_args(rest, "upgrades")?;
            cmd_upgrades()
        }
        "install" => mutation_cli::run(mutation_cli::Kind::Install, rest),
        "uninstall" => mutation_cli::run(mutation_cli::Kind::Uninstall, rest),
        "upgrade" => mutation_cli::run(mutation_cli::Kind::Upgrade, rest),
        other => Err(CliError::Usage(format!("неизвестная подкоманда «{other}»"))),
    }
}

fn reject_extra_args(args: &[String], command: &str) -> Result<(), CliError> {
    if args.is_empty() {
        Ok(())
    } else {
        Err(CliError::Usage(format!(
            "подкоманда {command} не принимает аргументов"
        )))
    }
}

fn parse_args(args: &[String], default_limit: u32) -> Result<(Vec<String>, u32), CliError> {
    let mut positional = Vec::new();
    let mut limit = default_limit;
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        if arg == "--limit" {
            let value = args.get(index + 1).ok_or_else(|| {
                CliError::Usage("после --limit нужно указать неотрицательное число".to_owned())
            })?;
            limit = parse_limit(value)?;
            index += 2;
        } else if let Some(value) = arg.strip_prefix("--limit=") {
            limit = parse_limit(value)?;
            index += 1;
        } else if arg.starts_with("--") {
            return Err(CliError::Usage(format!("неизвестный параметр «{arg}»")));
        } else {
            positional.push(arg.clone());
            index += 1;
        }
    }
    Ok((positional, limit))
}

fn parse_limit(value: &str) -> Result<u32, CliError> {
    value.parse::<u32>().map_err(|_| {
        CliError::Usage(format!(
            "некорректное значение --limit «{value}»: ожидается целое число 0..=4294967295"
        ))
    })
}

fn cmd_sources() -> Result<(), CliError> {
    let client = WingetClient::new()?;
    let sources = client.list_sources()?;
    println!("Источники winget: {}", sources.len());
    if sources.is_empty() {
        return Ok(());
    }

    let rows: Vec<Vec<String>> = sources
        .iter()
        .map(|source| {
            let agreements = if source.agreements.is_empty() {
                "0".to_owned()
            } else if source.agreements_accepted {
                format!("{} (принято)", source.agreements.len())
            } else {
                format!("{} (не принято)", source.agreements.len())
            };
            vec![
                render::clean(&source.name),
                render::clean(&source.id),
                render::clean(&source.kind),
                source.origin.to_string(),
                yes_no(source.trusted),
                yes_no(source.explicit),
                source.priority.to_string(),
                agreements,
                render::clean(&source.argument),
            ]
        })
        .collect();

    println!();
    render::print_table(
        &[
            "Имя",
            "Идентификатор",
            "Тип",
            "Origin",
            "Доверие",
            "Явный",
            "Приоритет",
            "Соглашения",
            "Аргумент",
        ],
        &rows,
    );
    Ok(())
}

fn cmd_search(query: &str, limit: u32) -> Result<(), CliError> {
    let client = WingetClient::new()?;
    let result = client.search(query, limit)?;
    println!(
        "Поиск «{}»: найдено {}",
        render::clean(query),
        result.items.len()
    );
    if result.limit_exceeded {
        println!(
            "Лимит превышен: показаны не все совпадения. Уточните запрос или увеличьте --limit (0 — без ограничения)."
        );
    }
    if result.items.is_empty() {
        return Ok(());
    }

    let rows: Vec<Vec<String>> = result
        .items
        .iter()
        .map(|hit| {
            vec![
                render::clean(&hit.name),
                render::clean(&hit.id),
                render::optional(hit.version.as_deref()),
                render::clean(&hit.source_name),
                render::optional(hit.installed_version.as_deref()),
            ]
        })
        .collect();
    println!();
    render::print_table(
        &["Имя", "Идентификатор", "Версия", "Источник", "Установлена"],
        &rows,
    );
    Ok(())
}

fn cmd_installed(limit: u32) -> Result<(), CliError> {
    let client = WingetClient::new()?;
    let result = client.installed(limit)?;
    if result.items.is_empty() {
        println!("Установленные пакеты не найдены.");
        return Ok(());
    }

    let mut header = format!("Установленные пакеты: показано {}", result.items.len());
    if result.limit_exceeded {
        header.push_str(" (лимит превышен, показаны не все)");
    }
    println!("{header}");

    let rows: Vec<Vec<String>> = result
        .items
        .iter()
        .map(|hit| {
            vec![
                render::clean(&hit.name),
                render::clean(&hit.id),
                render::optional(hit.installed_version.as_deref()),
                render::optional(hit.available_version.as_deref()),
                hit.source_name
                    .as_deref()
                    .map(render::clean)
                    .unwrap_or_else(|| "-".to_owned()),
                yes_no(hit.update_available),
            ]
        })
        .collect();
    println!();
    render::print_table(
        &[
            "Имя",
            "Идентификатор",
            "Установлена",
            "Доступно",
            "Источник",
            "Обновление",
        ],
        &rows,
    );
    Ok(())
}

fn cmd_upgrades() -> Result<(), CliError> {
    let client = WingetClient::new()?;
    let result = client.upgrades()?;
    if result.items.is_empty() {
        println!("Доступных обновлений нет.");
        return Ok(());
    }

    let mut header = format!("Доступные обновления: {}", result.items.len());
    if result.limit_exceeded {
        header.push_str(" (лимит превышен)");
    }
    println!("{header}");

    let rows: Vec<Vec<String>> = result
        .items
        .iter()
        .map(|hit| {
            vec![
                render::clean(&hit.name),
                render::clean(&hit.id),
                render::optional(hit.installed_version.as_deref()),
                render::optional(hit.available_version.as_deref()),
                render::clean(&hit.source_name),
            ]
        })
        .collect();
    println!();
    render::print_table(
        &[
            "Имя",
            "Идентификатор",
            "Установлена",
            "Доступно",
            "Источник",
        ],
        &rows,
    );
    Ok(())
}

fn yes_no(value: bool) -> String {
    if value { "да" } else { "нет" }.to_owned()
}
