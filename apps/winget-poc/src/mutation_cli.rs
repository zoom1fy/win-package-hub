//! `install` / `uninstall` / `upgrade` subcommands of the `winget-poc` CLI.
//!
//! Thin layer over `wingui_winget::WingetClient` mutations: parses flags, prints throttled
//! progress, supports `--cancel-after-ms` and `--probe-reads N` (concurrency probe).

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use wingui_winget::{
    MutationContext, MutationMode, MutationOptions, MutationOutcome, MutationPhase,
    MutationProgress, MutationScope, UninstallOptions, WingetClient, WingetError,
};

use crate::{render, CliError};

/// Subcommand kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Install,
    Uninstall,
    Upgrade,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Self::Install => "install",
            Self::Uninstall => "uninstall",
            Self::Upgrade => "upgrade",
        }
    }

    /// Whether install-only flags (`--version`, `--accept-agreements`, ...) are accepted.
    fn is_install_like(self) -> bool {
        !matches!(self, Self::Uninstall)
    }
}

struct ParsedArgs {
    id: String,
    source: Option<String>,
    version: Option<String>,
    scope: MutationScope,
    mode: MutationMode,
    accept_agreements: bool,
    location: Option<String>,
    skip_dependencies: bool,
    cancel_after_ms: Option<u64>,
    log_path: Option<PathBuf>,
    probe_reads: Option<u32>,
}

fn usage_error(kind: Kind, message: impl Into<String>) -> CliError {
    CliError::Usage(format!("{}: {}", kind.name(), message.into()))
}

fn parse_u64(kind: Kind, flag: &str, value: &str) -> Result<u64, CliError> {
    value.parse::<u64>().map_err(|_| {
        usage_error(
            kind,
            format!("некорректное значение {flag} «{value}»: ожидается целое число >= 0"),
        )
    })
}

fn parse_scope(kind: Kind, value: &str) -> Result<MutationScope, CliError> {
    match value.to_ascii_lowercase().as_str() {
        "any" => Ok(MutationScope::Any),
        "user" => Ok(MutationScope::User),
        "machine" => Ok(MutationScope::Machine),
        _ => Err(usage_error(
            kind,
            format!("некорректное значение --scope «{value}»: ожидается user|machine|any"),
        )),
    }
}

fn take_value(
    kind: Kind,
    args: &[String],
    index: &mut usize,
    flag: &str,
    inline_value: Option<String>,
) -> Result<String, CliError> {
    if let Some(value) = inline_value {
        *index += 1;
        if value.is_empty() {
            return Err(usage_error(
                kind,
                format!("после {flag} нужно указать значение"),
            ));
        }
        Ok(value)
    } else {
        let value = args
            .get(*index + 1)
            .cloned()
            .ok_or_else(|| usage_error(kind, format!("после {flag} нужно указать значение")))?;
        *index += 2;
        Ok(value)
    }
}

fn ensure_bare(
    kind: Kind,
    index: &mut usize,
    flag: &str,
    inline_value: Option<String>,
) -> Result<(), CliError> {
    if inline_value.is_some() {
        return Err(usage_error(
            kind,
            format!("флаг {flag} не принимает значение"),
        ));
    }
    *index += 1;
    Ok(())
}

fn parse_args(kind: Kind, args: &[String]) -> Result<ParsedArgs, CliError> {
    let mut positional = Vec::new();
    let mut source = None;
    let mut version = None;
    let mut scope = MutationScope::Any;
    let mut mode = MutationMode::Default;
    let mut accept_agreements = false;
    let mut location = None;
    let mut skip_dependencies = false;
    let mut cancel_after_ms = None;
    let mut log_path = None;
    let mut probe_reads = None;

    let mut index = 0;
    while index < args.len() {
        let arg = args[index].clone();
        let (flag, inline_value) = match arg.split_once('=') {
            Some((flag, value)) => (flag.to_owned(), Some(value.to_owned())),
            None => (arg.clone(), None),
        };
        match flag.as_str() {
            "--source" => {
                source = Some(take_value(
                    kind,
                    args,
                    &mut index,
                    "--source",
                    inline_value,
                )?);
            }
            "--version" if kind.is_install_like() => {
                version = Some(take_value(
                    kind,
                    args,
                    &mut index,
                    "--version",
                    inline_value,
                )?);
            }
            "--scope" => {
                let value = take_value(kind, args, &mut index, "--scope", inline_value)?;
                scope = parse_scope(kind, &value)?;
            }
            "--interactive" => {
                ensure_bare(kind, &mut index, "--interactive", inline_value)?;
                mode = MutationMode::Interactive;
            }
            "--silent" => {
                ensure_bare(kind, &mut index, "--silent", inline_value)?;
                mode = MutationMode::Silent;
            }
            "--default" => {
                ensure_bare(kind, &mut index, "--default", inline_value)?;
                mode = MutationMode::Default;
            }
            "--accept-agreements" if kind.is_install_like() => {
                ensure_bare(kind, &mut index, "--accept-agreements", inline_value)?;
                accept_agreements = true;
            }
            "--location" if kind.is_install_like() => {
                location = Some(take_value(
                    kind,
                    args,
                    &mut index,
                    "--location",
                    inline_value,
                )?);
            }
            "--skip-dependencies" if kind.is_install_like() => {
                ensure_bare(kind, &mut index, "--skip-dependencies", inline_value)?;
                skip_dependencies = true;
            }
            "--log" => {
                let value = take_value(kind, args, &mut index, "--log", inline_value)?;
                log_path = Some(PathBuf::from(value));
            }
            "--cancel-after-ms" => {
                let raw = take_value(kind, args, &mut index, "--cancel-after-ms", inline_value)?;
                cancel_after_ms = Some(parse_u64(kind, "--cancel-after-ms", &raw)?);
            }
            "--probe-reads" => {
                let raw = take_value(kind, args, &mut index, "--probe-reads", inline_value)?;
                let parsed = raw.parse::<u32>().map_err(|_| {
                    usage_error(
                        kind,
                        format!(
                            "некорректное значение --probe-reads «{raw}»: ожидается целое число >= 0"
                        ),
                    )
                })?;
                probe_reads = Some(parsed);
            }
            other if other.starts_with("--") => {
                return Err(usage_error(kind, format!("неизвестный параметр «{other}»")));
            }
            _ => {
                positional.push(arg);
                index += 1;
            }
        }
    }

    if positional.len() != 1 {
        return Err(usage_error(
            kind,
            format!(
                "требуется ровно один идентификатор пакета (получено {})",
                positional.len()
            ),
        ));
    }

    Ok(ParsedArgs {
        id: positional.remove(0),
        source,
        version,
        scope,
        mode,
        accept_agreements,
        location,
        skip_dependencies,
        cancel_after_ms,
        log_path,
        probe_reads,
    })
}

struct ProgressDisplay {
    events: usize,
    phases: Vec<(MutationPhase, usize)>,
    last_phase: Option<MutationPhase>,
    last_download_bucket: i32,
    last_install_bucket: i32,
    last_print: Instant,
}

impl ProgressDisplay {
    fn new() -> Self {
        Self {
            events: 0,
            phases: Vec::new(),
            last_phase: None,
            last_download_bucket: -1,
            last_install_bucket: -1,
            last_print: Instant::now(),
        }
    }

    fn on_progress(&mut self, progress: MutationProgress, elapsed: Duration) {
        self.events += 1;
        match self
            .phases
            .iter_mut()
            .find(|(phase, _)| *phase == progress.phase)
        {
            Some((_, count)) => *count += 1,
            None => self.phases.push((progress.phase, 1)),
        }

        let phase_changed = self.last_phase != Some(progress.phase);
        let download_bucket = (progress.download_fraction * 20.0).floor() as i32;
        let install_bucket = (progress.install_fraction * 20.0).floor() as i32;
        let due = self.last_print.elapsed() >= Duration::from_millis(400);
        if phase_changed
            || download_bucket != self.last_download_bucket
            || install_bucket != self.last_install_bucket
            || due
        {
            self.last_phase = Some(progress.phase);
            self.last_download_bucket = download_bucket;
            self.last_install_bucket = install_bucket;
            self.last_print = Instant::now();
            println!(
                "[прогресс {:.2}с #{event}] фаза={phase} загрузка={download:.1}% ({downloaded}/{required} байт) установка={install:.1}%",
                elapsed.as_secs_f64(),
                event = self.events,
                phase = progress.phase,
                download = progress.download_fraction * 100.0,
                downloaded = progress.bytes_downloaded,
                required = progress.bytes_required,
                install = progress.install_fraction * 100.0,
            );
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

fn probe_reads(client: &WingetClient, iterations: u32, done: &AtomicBool, started: &Instant) {
    let separate = match WingetClient::new() {
        Ok(client) => Some(client),
        Err(err) => {
            println!("[проба] отдельный WingetClient не создан: {err}");
            None
        }
    };
    for round in 0..iterations {
        if done.load(Ordering::SeqCst) {
            break;
        }
        let began = Instant::now();
        let elapsed = started.elapsed();
        match client.search("git", 3) {
            Ok(result) => println!(
                "[проба #{round}] тот же клиент search: {} результатов за {:.0} мс (t={:.2}с)",
                result.items.len(),
                began.elapsed().as_secs_f64() * 1000.0,
                elapsed.as_secs_f64()
            ),
            Err(err) => println!(
                "[проба #{round}] тот же клиент search: ошибка за {:.0} мс: {err}",
                began.elapsed().as_secs_f64() * 1000.0
            ),
        }
        if done.load(Ordering::SeqCst) {
            break;
        }
        let began = Instant::now();
        match client.installed(3) {
            Ok(result) => println!(
                "[проба #{round}] тот же клиент installed: {} записей за {:.0} мс (t={:.2}с)",
                result.items.len(),
                began.elapsed().as_secs_f64() * 1000.0,
                started.elapsed().as_secs_f64()
            ),
            Err(err) => println!(
                "[проба #{round}] тот же клиент installed: ошибка за {:.0} мс: {err}",
                began.elapsed().as_secs_f64() * 1000.0
            ),
        }
        if let Some(separate) = &separate {
            if done.load(Ordering::SeqCst) {
                break;
            }
            let began = Instant::now();
            match separate.search("git", 2) {
                Ok(result) => println!(
                    "[проба #{round}] отдельный клиент search: {} результатов за {:.0} мс (t={:.2}с)",
                    result.items.len(),
                    began.elapsed().as_secs_f64() * 1000.0,
                    started.elapsed().as_secs_f64()
                ),
                Err(err) => println!(
                    "[проба #{round}] отдельный клиент search: ошибка за {:.0} мс: {err}",
                    began.elapsed().as_secs_f64() * 1000.0
                ),
            }
        }
    }
}

fn describe_log(path: Option<&str>) -> String {
    match path {
        Some(path) => match fs::metadata(path) {
            Ok(metadata) if metadata.is_file() => {
                format!("{path} (файл создан, {} байт)", metadata.len())
            }
            Ok(_) => format!("{path} (путь существует, но это не файл)"),
            Err(_) => format!("{path} (файл не создан)"),
        },
        None => "-".to_owned(),
    }
}

fn print_summary(
    kind: Kind,
    outcome: &MutationOutcome,
    elapsed: Duration,
    progress_events: usize,
    phases: &[(MutationPhase, usize)],
    cancel_requested_at: Option<Duration>,
) {
    println!();
    println!("Итог {}:", kind.name());
    println!("  статус: {}", outcome.status);
    if let Some(message) = &outcome.message {
        println!("  сообщение: {}", render::clean(message));
    }
    println!("  время: {:.0} мс", elapsed.as_secs_f64() * 1000.0);
    match cancel_requested_at {
        Some(at) => println!("  отмена запрошена: да, на t={:.2}с", at.as_secs_f64()),
        None => println!("  отмена запрошена: нет"),
    }
    if progress_events == 0 {
        println!("  события прогресса: не поступали");
    } else {
        let breakdown = phases
            .iter()
            .map(|(phase, count)| format!("{phase}={count}"))
            .collect::<Vec<_>>()
            .join(", ");
        println!("  события прогресса: {progress_events} ({breakdown})");
    }
    println!(
        "  установленная версия: {}",
        render::optional(outcome.installed_version.as_deref())
    );
    println!(
        "  перезагрузка: {}",
        if outcome.reboot_required {
            "да"
        } else {
            "нет"
        }
    );
    match outcome.extended_error_code {
        Some(code) => println!("  extended error: 0x{:08X}", code as u32),
        None => println!("  extended error: -"),
    }
    match outcome.installer_error_code {
        Some(code) => println!("  installer error: {code} (0x{code:08X})"),
        None => println!("  installer error: -"),
    }
    println!(
        "  correlation data: {}",
        render::optional(outcome.correlation_data.as_deref())
    );
    println!(
        "  лог: {}",
        render::clean(&describe_log(outcome.log_path.as_deref()))
    );
}

pub(crate) fn run(kind: Kind, args: &[String]) -> Result<(), CliError> {
    let parsed = parse_args(kind, args)?;
    let client = WingetClient::new()?;

    let started = Arc::new(Instant::now());
    let display = Arc::new(Mutex::new(ProgressDisplay::new()));
    let cancel_requested_at: Arc<Mutex<Option<Duration>>> = Arc::new(Mutex::new(None));
    let done = Arc::new(AtomicBool::new(false));

    let started_callback = started.clone();
    let display_callback = display.clone();
    let context = MutationContext::new(move |progress: MutationProgress| {
        lock(&display_callback).on_progress(progress, started_callback.elapsed());
    });
    let cancel_token = context.cancel_token();

    if let Some(ms) = parsed.cancel_after_ms {
        let token = cancel_token;
        let done = done.clone();
        let started_timer = started.clone();
        let cancel_mark = cancel_requested_at.clone();
        thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_millis(ms);
            loop {
                if done.load(Ordering::SeqCst) {
                    return;
                }
                let now = Instant::now();
                if now >= deadline {
                    let elapsed = started_timer.elapsed();
                    *lock(&cancel_mark) = Some(elapsed);
                    println!(
                        "[отмена] запрошена через {ms} мс (t={:.2}с)",
                        elapsed.as_secs_f64()
                    );
                    token.cancel();
                    return;
                }
                let remaining = deadline.saturating_duration_since(now);
                thread::sleep(remaining.min(Duration::from_millis(10)));
            }
        });
    }

    let install_options = MutationOptions {
        version: parsed.version.clone(),
        scope: parsed.scope,
        mode: parsed.mode,
        install_location: parsed.location.clone(),
        accept_package_agreements: parsed.accept_agreements,
        skip_dependencies: parsed.skip_dependencies,
        log_path: parsed.log_path.clone(),
        correlation_data: None,
    };
    let uninstall_options = UninstallOptions {
        scope: parsed.scope,
        mode: parsed.mode,
        log_path: parsed.log_path.clone(),
        correlation_data: None,
    };

    println!(
        "Операция: {} {} (источник: {}, scope: {:?}, mode: {:?})",
        kind.name(),
        render::clean(&parsed.id),
        parsed.source.as_deref().unwrap_or("по умолчанию"),
        parsed.scope,
        parsed.mode
    );

    let result = thread::scope(|scope| {
        if let Some(iterations) = parsed.probe_reads {
            let client_ref = &client;
            let done_probe = done.clone();
            let started_probe = started.clone();
            scope.spawn(move || {
                probe_reads(client_ref, iterations, &done_probe, &started_probe);
            });
        }
        let result: Result<MutationOutcome, WingetError> = match kind {
            Kind::Install => client.install(
                &parsed.id,
                parsed.source.as_deref(),
                &install_options,
                &context,
            ),
            Kind::Uninstall => client.uninstall(
                &parsed.id,
                parsed.source.as_deref(),
                &uninstall_options,
                &context,
            ),
            Kind::Upgrade => client.upgrade(
                &parsed.id,
                parsed.source.as_deref(),
                &install_options,
                &context,
            ),
        };
        done.store(true, Ordering::SeqCst);
        result
    });

    let elapsed = started.elapsed();
    let (progress_events, phases) = {
        let guard = lock(&display);
        (guard.events, guard.phases.clone())
    };
    let cancel_at = *lock(&cancel_requested_at);

    match result {
        Ok(outcome) => {
            print_summary(kind, &outcome, elapsed, progress_events, &phases, cancel_at);
            if outcome.status.is_success() {
                Ok(())
            } else {
                Err(CliError::Outcome(outcome.status))
            }
        }
        Err(error) => {
            println!();
            println!("Итог {}: ошибка вызова winget", kind.name());
            println!("  время: {:.0} мс", elapsed.as_secs_f64() * 1000.0);
            match cancel_at {
                Some(at) => println!("  отмена запрошена: да, на t={:.2}с", at.as_secs_f64()),
                None => println!("  отмена запрошена: нет"),
            }
            if progress_events == 0 {
                println!("  события прогресса: не поступали");
            } else {
                let breakdown = phases
                    .iter()
                    .map(|(phase, count)| format!("{phase}={count}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                println!("  события прогресса: {progress_events} ({breakdown})");
            }
            Err(CliError::Winget(error))
        }
    }
}
