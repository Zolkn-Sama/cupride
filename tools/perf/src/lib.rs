//! Suivi des performances de CuprIDE : les mesures des objectifs (démarrage, mémoire et CPU au
//! repos, frappe), leurs seuils, et leur historique dans `docs/perf.md`.
//!
//! Deux séries de mesures :
//!
//! - **le noyau, sans interface** ([`measure_core`]) : création de l'éditeur, ouverture et
//!   analyse d'un fichier de code, mémoire et CPU au repos, traitement d'une frappe. Elles
//!   tournent partout, en CI comprise ;
//! - **l'application** ([`measure_app`]) : le vrai binaire, lancé avec `CUPRIDE_PERF=1`, mesure
//!   lui-même son démarrage jusqu'à la première image présentée, sa mémoire, puis son CPU au
//!   repos, et l'écrit sur sa sortie. Il faut un écran et un GPU.

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};

/// Variable d'environnement qui met l'application en mode mesure.
pub const PERF_ENV: &str = "CUPRIDE_PERF";

/// Lignes du fichier de code ouvert pour les mesures.
const SAMPLE_LINES: usize = 10_000;

/// Démarrages mesurés (le premier compte à part : caches froids).
const STARTUPS: usize = 7;

/// Frappes mesurées.
const KEYSTROKES: usize = 400;

/// Durée de la mesure du CPU au repos.
const IDLE: Duration = Duration::from_secs(2);

/// Mesures du noyau, sans interface.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CoreMeasures {
    /// Démarrage (éditeur, fichier ouvert et analysé), médiane, en ms.
    pub startup_ms: f64,
    /// Premier démarrage (caches froids), en ms.
    pub first_startup_ms: f64,
    /// Mémoire résidente au repos, fichier ouvert, en Mo.
    pub memory_mb: f64,
    /// CPU au repos, en % d'un cœur.
    pub idle_cpu_percent: f64,
    /// Traitement d'une frappe (commande, document, analyse), médiane, en ms.
    pub typing_p50_ms: f64,
    /// Traitement d'une frappe, 99e centile, en ms.
    pub typing_p99_ms: f64,
}

/// Mesures de l'application, données par elle-même.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AppMeasures {
    /// Du lancement à la première image présentée, en ms.
    pub startup_ms: f64,
    /// Mémoire résidente après la première image, en Mo.
    pub memory_mb: f64,
    /// CPU au repos (fenêtre ouverte, sans saisie), en % d'un cœur.
    pub idle_cpu_percent: f64,
}

/// Toutes les mesures d'une série.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Measures {
    /// Noyau.
    pub core: CoreMeasures,
    /// Application, si elle a été mesurée.
    pub app: Option<AppMeasures>,
}

/// Fichier de code réaliste de `lines` lignes (ASCII, accents, emojis).
pub fn sample_source(lines: usize) -> String {
    let mut text = String::new();
    let mut i = 0;
    while text.lines().count() < lines {
        text.push_str(&format!(
            "/// Calcule la valeur n° {i} — « é » 😀\npub fn valeur_{i}(x: u64) -> u64 {{\n    let y = x * {i} + 1;\n    if y % 2 == 0 {{ y / 2 }} else {{ 3 * y + 1 }}\n}}\n\n"
        ));
        i += 1;
    }
    text
}

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1_000.0
}

fn percentile(sorted: &[Duration], q: f64) -> Duration {
    let Some(last) = sorted.len().checked_sub(1) else {
        return Duration::ZERO;
    };
    sorted[((last as f64) * q).round() as usize]
}

/// Mémoire résidente du processus, en Mo.
pub fn resident_mb() -> f64 {
    memory_stats::memory_stats().map_or(0.0, |m| m.physical_mem as f64 / 1_048_576.0)
}

/// CPU du processus pendant `duration` d'attente, en % d'un cœur.
pub fn idle_cpu_percent(duration: Duration) -> f64 {
    let cpu = cpu_time::ProcessTime::try_now().ok();
    let wall = Instant::now();
    std::thread::sleep(duration);
    match cpu.and_then(|start| start.try_elapsed().ok()) {
        Some(used) => used.as_secs_f64() / wall.elapsed().as_secs_f64() * 100.0,
        None => 0.0,
    }
}

/// Crée un éditeur, ouvre `file` et attend la fin de son analyse syntaxique.
fn start_editor(file: &Path) -> anyhow::Result<cupride_core::Editor> {
    let mut editor = cupride_core::Editor::new();
    // Ni la configuration ni la session de l'utilisateur : des mesures reproductibles.
    editor.set_config_path(None);
    editor.set_data_dir(None);
    let id = editor.open(file).context("fichier de mesure")?;
    let deadline = Instant::now() + Duration::from_secs(10);
    while editor
        .document(id)
        .is_some_and(|d| d.language().is_some() && d.syntax().is_none())
    {
        if Instant::now() > deadline {
            bail!("analyse syntaxique trop longue");
        }
        std::thread::sleep(Duration::from_micros(200));
    }
    Ok(editor)
}

/// Mesure le noyau, sans interface (dans `dir`, où le fichier de code est écrit).
pub fn measure_core(dir: &Path) -> anyhow::Result<CoreMeasures> {
    let file = dir.join("mesure.rs");
    std::fs::write(&file, sample_source(SAMPLE_LINES))?;

    let mut startups = Vec::new();
    for _ in 0..STARTUPS {
        let start = Instant::now();
        let editor = start_editor(&file)?;
        startups.push(start.elapsed());
        drop(editor);
    }
    let first = startups[0];
    let mut sorted = startups.clone();
    sorted.sort_unstable();

    // Au repos, le fichier ouvert : mémoire, puis CPU.
    let mut editor = start_editor(&file)?;
    std::thread::sleep(Duration::from_millis(200));
    let memory = resident_mb();
    let idle = idle_cpu_percent(IDLE);

    // Frappes au milieu du fichier : un caractère, puis retour arrière.
    editor
        .execute(&format!("edit goto {}", SAMPLE_LINES / 2))
        .ok();
    let mut keystrokes = Vec::with_capacity(KEYSTROKES);
    for i in 0..KEYSTROKES {
        let command = if i % 2 == 0 {
            "edit insert x"
        } else {
            "edit delete-backward"
        };
        let start = Instant::now();
        editor.execute(command).context(command)?;
        editor.flush_events();
        keystrokes.push(start.elapsed());
    }
    keystrokes.sort_unstable();
    Ok(CoreMeasures {
        startup_ms: ms(percentile(&sorted, 0.5)),
        first_startup_ms: ms(first),
        memory_mb: memory,
        idle_cpu_percent: idle,
        typing_p50_ms: ms(percentile(&keystrokes, 0.5)),
        typing_p99_ms: ms(percentile(&keystrokes, 0.99)),
    })
}

/// Lance l'application `binary` en mode mesure, sur un fichier de code de `dir`, et lit ses
/// mesures (au plus 60 s).
pub fn measure_app(binary: &Path, dir: &Path) -> anyhow::Result<AppMeasures> {
    let file = dir.join("application.rs");
    std::fs::write(&file, sample_source(SAMPLE_LINES))?;
    let mut child = std::process::Command::new(binary)
        .arg("--new-instance")
        .arg(&file)
        .env(PERF_ENV, "1")
        .stdout(std::process::Stdio::piped())
        .spawn()
        .with_context(|| format!("lancement de {}", binary.display()))?;
    let stdout = child.stdout.take().context("sortie de l'application")?;
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Some(json) = line.strip_prefix("cupride-perf ") {
                let _ = sender.send(json.to_owned());
            }
        }
    });
    let result = receiver.recv_timeout(Duration::from_secs(60));
    let _ = child.kill();
    let _ = child.wait();
    let json = result.context("l'application n'a pas donné ses mesures (écran ou GPU absent ?)")?;
    serde_json::from_str(&json).context("mesures de l'application illisibles")
}

/// Seuils des mesures, avec une tolérance pour le bruit des machines de CI.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Thresholds {
    /// Facteur appliqué aux seuils (1 : les objectifs tels quels).
    pub tolerance: f64,
    /// Démarrage du noyau, en ms.
    pub core_startup_ms: f64,
    /// Mémoire du noyau au repos, en Mo.
    pub core_memory_mb: f64,
    /// CPU du noyau au repos, en %.
    pub core_idle_cpu_percent: f64,
    /// Frappe, médiane, en ms.
    pub typing_p50_ms: f64,
    /// Frappe, 99e centile, en ms.
    pub typing_p99_ms: f64,
    /// Démarrage de l'application, en ms.
    pub app_startup_ms: f64,
    /// Mémoire de l'application, en Mo.
    pub app_memory_mb: f64,
    /// CPU de l'application au repos, en %.
    pub app_idle_cpu_percent: f64,
}

impl Thresholds {
    /// Lit des seuils.
    pub fn parse(text: &str) -> anyhow::Result<Self> {
        toml::from_str(text).context("seuils de performance")
    }

    /// Mesures au-delà des seuils (multipliés par la tolérance, ou par `tolerance` si elle est
    /// donnée) : une ligne par dépassement.
    pub fn exceeded(&self, measures: &Measures, tolerance: Option<f64>) -> Vec<String> {
        let factor = tolerance.unwrap_or(self.tolerance);
        let core = &measures.core;
        let mut checks = vec![
            (
                "démarrage du noyau (ms)",
                core.startup_ms,
                self.core_startup_ms,
            ),
            (
                "mémoire du noyau au repos (Mo)",
                core.memory_mb,
                self.core_memory_mb,
            ),
            (
                "CPU du noyau au repos (%)",
                core.idle_cpu_percent,
                self.core_idle_cpu_percent,
            ),
            (
                "frappe, médiane (ms)",
                core.typing_p50_ms,
                self.typing_p50_ms,
            ),
            (
                "frappe, 99e centile (ms)",
                core.typing_p99_ms,
                self.typing_p99_ms,
            ),
        ];
        if let Some(app) = &measures.app {
            checks.extend([
                (
                    "démarrage de l'application (ms)",
                    app.startup_ms,
                    self.app_startup_ms,
                ),
                (
                    "mémoire de l'application (Mo)",
                    app.memory_mb,
                    self.app_memory_mb,
                ),
                (
                    "CPU de l'application au repos (%)",
                    app.idle_cpu_percent,
                    self.app_idle_cpu_percent,
                ),
            ]);
        }
        checks
            .into_iter()
            .filter(|(_, value, limit)| *value > limit * factor)
            .map(|(name, value, limit)| {
                format!(
                    "{name} : {value:.2} > {:.2} (seuil {limit} × {factor})",
                    limit * factor
                )
            })
            .collect()
    }
}

/// Titre de la section de l'historique dans `docs/perf.md`.
pub const HISTORY_SECTION: &str = "## Suivi continu";

/// En-tête du tableau de l'historique.
const HISTORY_HEADER: &str = "| Date | Commit | Machine | Démarrage noyau | Mémoire noyau | CPU repos noyau | Frappe p50 / p99 | Démarrage appli | Mémoire appli | CPU repos appli |\n|---|---|---|---|---|---|---|---|---|---|\n";

fn decimal(value: f64, digits: usize) -> String {
    format!("{value:.digits$}").replace('.', ",")
}

/// Ligne de l'historique pour `measures`.
pub fn history_row(measures: &Measures, date: &str, commit: &str, machine: &str) -> String {
    let core = &measures.core;
    let app = measures.app.as_ref();
    let or_dash = |value: Option<String>| value.unwrap_or_else(|| "—".to_owned());
    format!(
        "| {date} | `{commit}` | {machine} | {} ms | {} Mo | {} % | {} / {} ms | {} | {} | {} |\n",
        decimal(core.startup_ms, 1),
        decimal(core.memory_mb, 1),
        decimal(core.idle_cpu_percent, 2),
        decimal(core.typing_p50_ms, 3),
        decimal(core.typing_p99_ms, 3),
        or_dash(app.map(|a| format!("{} ms", decimal(a.startup_ms, 0)))),
        or_dash(app.map(|a| format!("{} Mo", decimal(a.memory_mb, 0)))),
        or_dash(app.map(|a| format!("{} %", decimal(a.idle_cpu_percent, 2)))),
    )
}

/// Ajoute `row` à l'historique du document `text` (section [`HISTORY_SECTION`], créée à la fin
/// si elle manque) ; renvoie le nouveau texte.
pub fn append_history(text: &str, row: &str) -> String {
    let Some(start) = text.find(HISTORY_SECTION) else {
        let mut out = text.trim_end().to_owned();
        out.push_str(&format!(
            "\n\n{HISTORY_SECTION}\n\nUne ligne par série de `cupride-perf --record docs/perf.md`.\n\n{HISTORY_HEADER}{row}"
        ));
        return out;
    };
    let after = start + HISTORY_SECTION.len();
    // Fin de la section : prochain titre de même niveau, sinon fin du texte.
    let end = text[after..]
        .find("\n## ")
        .map_or(text.len(), |i| after + i + 1);
    let section = &text[start..end];
    let mut new_section = if section.contains("| Date |") {
        section.trim_end().to_owned() + "\n"
    } else {
        section.trim_end().to_owned() + "\n\n" + HISTORY_HEADER
    };
    new_section.push_str(row);
    if end < text.len() {
        new_section.push('\n');
    }
    format!("{}{new_section}{}", &text[..start], &text[end..])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn measures() -> Measures {
        Measures {
            core: CoreMeasures {
                startup_ms: 12.34,
                first_startup_ms: 20.0,
                memory_mb: 30.0,
                idle_cpu_percent: 0.0,
                typing_p50_ms: 0.1,
                typing_p99_ms: 0.4,
            },
            app: None,
        }
    }

    #[test]
    fn seuils() {
        let thresholds = Thresholds::parse(include_str!("../thresholds.toml")).unwrap();
        assert!(thresholds.exceeded(&measures(), Some(1.0)).is_empty());
        let mut slow = measures();
        slow.core.startup_ms = 500.0;
        slow.app = Some(AppMeasures {
            startup_ms: 80.0,
            memory_mb: 900.0,
            idle_cpu_percent: 0.0,
        });
        let exceeded = thresholds.exceeded(&slow, Some(1.0));
        assert_eq!(exceeded.len(), 2, "{exceeded:?}");
        assert!(exceeded[0].starts_with("démarrage du noyau"));
        assert!(
            thresholds.exceeded(&slow, Some(100.0)).is_empty(),
            "tolérance"
        );
    }

    #[test]
    fn historique() {
        let row = history_row(&measures(), "2026-12-28", "abc1234", "M3 Pro");
        assert!(row.contains("12,3 ms") && row.contains("| — |"), "{row}");
        let created = append_history("# Mesures\n\nTexte.\n", &row);
        assert!(created.contains("## Suivi continu") && created.ends_with(&row));
        // Section existante, suivie d'une autre : la ligne s'ajoute à la fin du tableau.
        let twice = append_history(&format!("{created}\n## Autre\n\nx\n"), &row);
        assert_eq!(twice.matches("| 2026-12-28 |").count(), 2);
        assert!(twice.find("| 2026-12-28 |").unwrap() < twice.find("## Autre").unwrap());
        assert!(twice.rfind("| 2026-12-28 |").unwrap() < twice.find("## Autre").unwrap());
    }

    #[test]
    fn fichier_de_mesure() {
        let text = sample_source(100);
        assert!(text.lines().count() >= 100 && text.contains('😀'));
    }
}
