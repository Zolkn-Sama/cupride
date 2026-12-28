//! `cupride-perf` : mesure les performances de CuprIDE, les compare aux seuils, et les
//! historise.
//!
//! ```sh
//! cargo run --release -p cupride-perf                         # mesures du noyau
//! cargo run --release -p cupride-perf -- --app target/release/cupride
//! cargo run --release -p cupride-perf -- --check --json perf.json
//! cargo run --release -p cupride-perf -- --record docs/perf.md --machine "Apple M3 Pro"
//! ```

use std::path::PathBuf;

use anyhow::{Context, bail};
use cupride_perf::{Measures, Thresholds, append_history, history_row, measure_app, measure_core};

const USAGE: &str = "cupride-perf [--app <binaire>] [--check] [--tolerance <facteur>] [--thresholds <fichier>] [--json <fichier>] [--record <docs/perf.md>] [--machine <description>]";

fn main() -> anyhow::Result<()> {
    let mut app = None;
    let mut check = false;
    let mut tolerance = None;
    let mut thresholds = None;
    let mut json = None;
    let mut record = None;
    let mut machine = format!("{} {}", std::env::consts::OS, std::env::consts::ARCH);
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || {
            args.next()
                .with_context(|| format!("{arg} : valeur attendue\n{USAGE}"))
        };
        match arg.as_str() {
            "--app" => app = Some(PathBuf::from(value()?)),
            "--check" => check = true,
            "--tolerance" => tolerance = Some(value()?.parse::<f64>().context("--tolerance")?),
            "--thresholds" => thresholds = Some(PathBuf::from(value()?)),
            "--json" => json = Some(PathBuf::from(value()?)),
            "--record" => record = Some(PathBuf::from(value()?)),
            "--machine" => machine = value()?,
            "--help" | "-h" => {
                println!("{USAGE}");
                return Ok(());
            }
            _ => bail!("option inconnue : {arg}\n{USAGE}"),
        }
    }
    if cfg!(debug_assertions) {
        eprintln!("attention : binaire de développement ; mesurer avec --release");
    }
    let dir = std::env::temp_dir().join(format!("cupride-perf-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let core = measure_core(&dir);
    let app = app.map(|binary| measure_app(&binary, &dir)).transpose();
    let _ = std::fs::remove_dir_all(&dir);
    let measures = Measures {
        core: core?,
        app: app?,
    };

    let c = &measures.core;
    println!("Noyau, sans interface (fichier de 10 000 lignes) :");
    println!(
        "  démarrage           {:8.1} ms (premier : {:.1} ms)",
        c.startup_ms, c.first_startup_ms
    );
    println!("  mémoire au repos    {:8.1} Mo", c.memory_mb);
    println!("  CPU au repos        {:8.2} %", c.idle_cpu_percent);
    println!(
        "  frappe              {:8.3} ms (99e centile : {:.3} ms)",
        c.typing_p50_ms, c.typing_p99_ms
    );
    if let Some(a) = &measures.app {
        println!("Application :");
        println!(
            "  démarrage           {:8.1} ms (jusqu'à la première image)",
            a.startup_ms
        );
        println!("  mémoire             {:8.1} Mo", a.memory_mb);
        println!("  CPU au repos        {:8.2} %", a.idle_cpu_percent);
    }

    if let Some(path) = json {
        std::fs::write(&path, serde_json::to_string_pretty(&measures)?)?;
    }
    if let Some(path) = record {
        let commit = std::process::Command::new("git")
            .args(["rev-parse", "--short=7", "HEAD"])
            .output()
            .ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .map(|s| s.trim().to_owned())
            .unwrap_or_default();
        let row = history_row(&measures, &today(), &commit, &machine);
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        std::fs::write(&path, append_history(&text, &row))?;
        println!("historique : {}", path.display());
    }
    if check {
        let text = match &thresholds {
            Some(path) => std::fs::read_to_string(path)?,
            None => include_str!("../thresholds.toml").to_owned(),
        };
        let exceeded = Thresholds::parse(&text)?.exceeded(&measures, tolerance);
        for line in &exceeded {
            eprintln!("seuil dépassé : {line}");
        }
        if !exceeded.is_empty() {
            std::process::exit(1);
        }
        println!("seuils respectés");
    }
    Ok(())
}

/// Date du jour (AAAA-MM-JJ, UTC).
fn today() -> String {
    let days = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() / 86_400) as i64;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}
