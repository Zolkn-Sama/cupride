//! Demandes faites à l'interface par les commandes.
//!
//! Le noyau n'a pas d'interface : une commande comme `ui command-line` dépose une demande, que
//! l'application lit après chaque commande (`Editor::take_ui_requests`) et exécute.

/// Ce que l'interface doit faire.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiRequest {
    /// Ouvrir la ligne de commande, préremplie avec ce texte.
    CommandLine(String),
    /// Ouvrir la palette de commandes.
    Palette,
    /// Ouvrir l'ouverture rapide de fichiers.
    QuickOpen,
    /// Ouvrir le plan du document actif (symboles).
    Outline,
    /// Ouvrir le sélecteur des symboles du projet.
    WorkspaceSymbols,
    /// Ouvrir le sélecteur des actions de code reçues.
    CodeActions,
    /// Ouvrir la barre de recherche, préremplie avec ce motif.
    Find(String),
    /// Ouvrir la barre de recherche avec le champ de remplacement.
    Replace(String),
    /// Lancer la recherche dans le projet en cours (dans un thread), de ce numéro.
    ProjectSearch(u64),
    /// Montrer ce fichier ou ce dossier dans l'explorateur (dossiers parents dépliés).
    Reveal(std::path::PathBuf),
    /// Lancer une tâche dans un terminal.
    RunTask(TaskRun),
    /// Agir sur le terminal du panneau `panel`.
    Terminal {
        /// Panneau du terminal.
        panel: cupride_layout::PanelId,
        /// Action.
        action: TerminalAction,
    },
    /// Placer la fenêtre sur l'écran `monitor` (numéro, à partir de 1).
    PlaceWindow {
        /// Fenêtre à placer.
        window: cupride_layout::WindowId,
        /// Numéro de l'écran.
        monitor: usize,
    },
}

/// Action sur un terminal, faite par l'interface qui tient son processus.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalAction {
    /// Copier la sélection.
    Copy,
    /// Coller le presse-papiers.
    Paste,
    /// Effacer l'écran et l'historique.
    Clear,
    /// Relancer le shell.
    Restart,
    /// Chercher ce texte dans la sortie, en remontant.
    Find(String),
    /// Occurrence suivante (plus bas).
    FindNext,
    /// Occurrence précédente (plus haut).
    FindPrevious,
}

/// Tâche à lancer dans un terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskRun {
    /// Nom de la tâche : le terminal qui l'a déjà lancée est réutilisé.
    pub name: String,
    /// Ligne de commande, pour le shell.
    pub command: String,
    /// Dossier où la lancer.
    pub cwd: std::path::PathBuf,
    /// Variables d'environnement ajoutées.
    pub env: Vec<(String, String)>,
}
