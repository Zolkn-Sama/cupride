//! Mode mesure (`CUPRIDE_PERF=1`, utilisé par `cupride-perf --app`) : l'application mesure son
//! démarrage jusqu'à la première image présentée et sa mémoire, puis son CPU au repos une fois
//! le curseur arrêté de clignoter, écrit ses mesures sur sa sortie et se termine.

use std::io::Write;
use std::time::{Duration, Instant};

/// Variable d'environnement du mode mesure.
const PERF_ENV: &str = "CUPRIDE_PERF";

/// Attente avant la mesure du CPU au repos : le curseur clignote 10 s après la dernière saisie.
const SETTLE: Duration = Duration::from_secs(11);

/// Durée de la mesure du CPU au repos.
const IDLE: Duration = Duration::from_secs(3);

/// Mesure en cours : l'instant du lancement.
#[derive(Debug)]
pub(crate) struct Probe {
    started: Instant,
}

impl Probe {
    /// Mode mesure demandé : la mesure part de maintenant (début de `main`).
    pub(crate) fn from_env() -> Option<Self> {
        std::env::var_os(PERF_ENV).map(|_| Self {
            started: Instant::now(),
        })
    }

    /// Première image présentée : démarrage et mémoire relevés ; le CPU au repos est mesuré
    /// dans un thread, qui écrit les mesures et termine le processus.
    pub(crate) fn first_frame(self) {
        let startup = self.started.elapsed();
        let memory =
            memory_stats::memory_stats().map_or(0.0, |m| m.physical_mem as f64 / 1_048_576.0);
        let _ = std::thread::Builder::new()
            .name("mesure".to_owned())
            .spawn(move || {
                std::thread::sleep(SETTLE);
                let cpu = cpu_time::ProcessTime::try_now().ok();
                let wall = Instant::now();
                std::thread::sleep(IDLE);
                let idle = cpu
                    .and_then(|c| c.try_elapsed().ok())
                    .map_or(0.0, |used| used.as_secs_f64() / wall.elapsed().as_secs_f64() * 100.0);
                let mut out = std::io::stdout().lock();
                let _ = writeln!(
                    out,
                    "cupride-perf {{\"startup_ms\":{:.3},\"memory_mb\":{memory:.3},\"idle_cpu_percent\":{idle:.4}}}",
                    startup.as_secs_f64() * 1_000.0
                );
                let _ = out.flush();
                std::process::exit(0);
            });
    }
}
